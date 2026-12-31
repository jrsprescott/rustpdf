//! Traducción que conserva el diseño: cada párrafo se escribe donde estaba el original, sobre las mismas imágenes,
//! líneas y colores.

use std::collections::HashMap;

use crate::batch::{Held, Tools, load};
use crate::pdfium::{Document, Family, Library, PdfError, Purpose, Rgb, TextSpan, TextStyle, Written};
use crate::tables;
use crate::text::Rect;
use crate::translate::Translator;
use crate::{fonts, sfnt};

/// Texto que se coloca junto, normalmente un párrafo o una celda.
#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    pub rect: Rect,
    /// Hasta dónde llega la última línea reunida.
    last_right: f32,
    lines: usize,
    /// Altura de un renglón.
    line: f32,
    pub text: String,
    pub style: TextStyle,
    /// Hasta dónde puede crecer sin tapar a sus vecinos.
    pub room: Rect,
    /// Está centrado en su espacio.
    is_centered: bool,
}

fn height(r: &Rect) -> f32 {
    r.y1 - r.y0
}

/// Tramos seguidos de una línea; un hueco ancho separa columnas o celdas.
fn segments(spans: Vec<TextSpan>, ratio: f32) -> Vec<Vec<TextSpan>> {
    /// En alturas de línea, medido a lo ancho de una hoja vertical.
    const GAP: f32 = 1.6;
    let mut out: Vec<Vec<TextSpan>> = Vec::new();
    for span in spans {
        let near = |l: &TextSpan| {
            // Un texto girado es muy alto: manda el más bajo de los dos.
            let tall = height(&l.rect).min(height(&span.rect)).max(0.008) * ratio;
            span.rect.x0 - l.rect.x1 < tall * GAP
        };
        match out.last_mut() {
            Some(list) if list.last().is_some_and(near) => list.push(span),
            _ => out.push(vec![span]),
        }
    }
    out
}

fn joined(spans: &[TextSpan], height: f32) -> String {
    let mut text = String::new();
    let mut end = f32::MIN;
    for s in spans {
        if s.rect.x0 - end > height * 0.12 && !text.is_empty() && !text.ends_with(' ') && !s.text.starts_with(' ') {
            text.push(' ');
        }
        text.push_str(&s.text);
        end = s.rect.x1;
    }
    text.trim().to_owned()
}

/// Una viñeta o un guion son tan bajos que parecerían otra línea: toman la altura del texto que tienen al lado.
fn level_marks(spans: &mut [TextSpan]) {
    const NEAR: f32 = 0.06;
    for i in 0..spans.len() {
        if spans[i].text.contains(char::is_alphanumeric) {
            continue;
        }
        let mark = spans[i].rect;
        let middle = (mark.y0 + mark.y1) / 2.0;
        let gap = |r: &Rect| (r.x0 - mark.x1).max(mark.x0 - r.x1).max(0.0);
        let beside = spans
            .iter()
            .filter(|s| s.text.contains(char::is_alphanumeric))
            .map(|s| s.rect)
            .filter(|r| r.y0 < middle && middle < r.y1 && gap(r) < NEAR)
            .min_by(|a, b| gap(a).total_cmp(&gap(b)));
        if let Some(r) = beside {
            spans[i].rect = Rect { y0: r.y0, y1: r.y1, ..mark };
        }
    }
}

/// Un texto más alto que ancho está girado.
fn is_turned(span: &TextSpan, size: (f64, f64)) -> bool {
    let r = span.rect;
    span.text.trim().chars().count() > 2 && f64::from(height(&r)) * size.1 > f64::from(r.x1 - r.x0) * size.0 * 1.5
}

/// Reúne el texto de una página en párrafos y celdas. `size` es el tamaño de la página en puntos; en un escaneo el
/// aspecto del texto reconocido no significa nada y se deduce de su altura.
fn units(mut spans: Vec<TextSpan>, size: (f64, f64), is_scan: bool) -> Vec<Unit> {
    // Un sello girado en el margen abarca varios renglones y los juntaría.
    spans.retain(|s| !is_turned(s, size));
    // Muchos programas escriben espacios que no se parten: aquí separan palabras como los demás.
    spans.iter_mut().filter(|s| s.text.contains('\u{A0}')).for_each(|s| s.text = s.text.replace('\u{A0}', " "));
    level_marks(&mut spans);
    /// Parte del tamaño de una letra que ocupan sus trazos, de lo más alto a lo más bajo.
    const INK: f64 = 1.1;
    let mut out: Vec<Unit> = Vec::new();
    for row in tables::rows(spans) {
        // Los huecos se comparan a lo ancho: así se pasa una altura a esa escala.
        let ratio = (size.1 / size.0.max(1.0)) as f32;
        let wide_tall = height(&row.rect).max(0.005) * ratio;
        for spans in segments(row.spans, ratio) {
            let Some(rect) = spans.iter().map(|s| s.rect).reduce(Rect::union) else { continue };
            let text = joined(&spans, wide_tall);
            let Some(main) = spans.into_iter().max_by_key(|s| s.text.len()) else { continue };
            let mut style = main.style;
            if is_scan {
                let size = (f64::from(height(&rect)) * size.1 / INK) as f32;
                style = TextStyle { family: Family::Sans, bold: false, italic: false, size, color: Rgb(0, 0, 0) };
            }
            let letters = |t: &str| t.chars().count() as f32;
            let first_word =
                text.split(' ').next().map_or(0.0, letters) / letters(&text).max(1.0) * (rect.x1 - rect.x0);
            let goes_on = |u: &Unit| {
                let right = u.rect.x1.max(rect.x1);
                let likeness = (u.style.size - style.size).abs() < style.size * if is_scan { 0.35 } else { 0.06 };
                // Las celdas cortas de una tabla no son renglones de una frase.
                let is_sentence = u.text.split(' ').count() >= 4 * u.lines;
                // La palabra siguiente no cabía en el renglón: el salto lo puso el margen, no quien escribió.
                let is_full = u.last_right + first_word > right - 0.005;
                let gap = rect.y0 - u.rect.y1;
                let starts = (rect.x0 - u.rect.x0).abs() < 0.02
                    || (u.lines == 1 && rect.x0 < u.rect.x0 && u.rect.x0 - rect.x0 < 0.1);
                likeness
                    && is_sentence
                    && is_full
                    && starts
                    && !u.text.ends_with(':')
                    && u.style.bold == style.bold
                    && gap < height(&rect) * 0.9
                    && gap > -height(&rect) * 0.5
            };
            if let Some(u) = out.iter_mut().rev().find(|u| goes_on(u)) {
                match u.text.strip_suffix('-').filter(|t| t.ends_with(char::is_alphabetic)) {
                    Some(cut) if text.starts_with(char::is_lowercase) => u.text = format!("{cut}{text}"),
                    _ => {
                        u.text.push(' ');
                        u.text.push_str(&text);
                    }
                }
                u.rect = u.rect.union(rect);
                u.last_right = rect.x1;
                u.lines += 1;
                continue;
            }
            let last_right = rect.x1;
            out.push(Unit {
                rect,
                last_right,
                lines: 1,
                line: height(&rect),
                text,
                style,
                room: rect,
                is_centered: false,
            });
        }
    }
    if is_scan {
        // Una línea sin letras altas parece más pequeña: se iguala con el resto de la hoja.
        let mut sizes: Vec<f32> = out.iter().flat_map(|u| vec![u.style.size; u.lines]).collect();
        sizes.sort_by(f32::total_cmp);
        let usual = sizes.get(sizes.len() / 2).copied().unwrap_or_default();
        for u in out.iter_mut().filter(|u| (0.55..1.3).contains(&(u.style.size / usual))) {
            u.style.size = usual;
        }
    }
    give_room(&mut out);
    out
}

/// Calcula cuánto puede crecer cada texto hacia la derecha y hacia abajo.
fn give_room(units: &mut [Unit]) {
    let rects: Vec<Rect> = units.iter().map(|u| u.rect).collect();
    let left = rects.iter().map(|r| r.x0).fold(1.0, f32::min);
    let right = rects.iter().map(|r| r.x1).fold(0.0, f32::max).max(1.0 - left).min(0.98);
    for (i, u) in units.iter_mut().enumerate() {
        let r = u.rect;
        let others = || rects.iter().enumerate().filter(move |(j, _)| *j != i).map(|(_, o)| o);
        let beside = |o: &&Rect| o.y0 < r.y1 && o.y1 > r.y0;
        let next = others().filter(beside).filter(|o| o.x0 >= r.x1).map(|o| o.x0 - 0.01).fold(right, f32::min);
        let previous = others().filter(beside).filter(|o| o.x1 <= r.x0).map(|o| o.x1 + 0.01).fold(left, f32::max);
        // Centrado entre los márgenes y sin llegar a ellos, como un título.
        let middle = ((r.x0 + r.x1) - (left + right)).abs() / 2.0;
        u.is_centered = u.lines == 1 && middle < 0.012 && r.x0 - left > 0.04 && previous <= left && next >= right;
        u.room.x0 = if u.is_centered { previous } else { r.x0 };
        // Un párrafo de varios renglones ya dice cuál es su ancho.
        u.room.x1 = if u.lines > 1 { r.x1 } else { next.max(r.x1) };
        let (x0, x1) = (u.room.x0, u.room.x1);
        let below = others().filter(|o| o.y0 >= r.y1 - height(&r) * 0.1 && o.x0 < x1 && o.x1 > x0);
        u.room.y1 = below.map(|o| o.y0).fold(0.97, f32::min).max(r.y1);
    }
}

/// Anchos de las letras de cada estilo, en milésimas. Windows trae las fuentes con las medidas de las que usa un PDF.
#[derive(Default)]
pub struct Widths(HashMap<(u8, bool, bool), Vec<i64>>);

impl Widths {
    /// Ancho de un texto, en puntos.
    pub fn measure(&mut self, style: &TextStyle, text: &str) -> f64 {
        /// Ancho corriente, por si falta la fuente.
        const USUAL: i64 = 556;
        let key = (style.family as u8, style.bold, style.italic);
        let widths = self.0.entry(key).or_insert_with(|| {
            fonts::system_font(style).and_then(|f| sfnt::western(&f)).map(|s| s.widths).unwrap_or_default()
        });
        let one = |c: char| {
            let code = u32::from(c);
            let at = usize::try_from(code).ok().filter(|_| code < 128 || (160..256).contains(&code));
            at.and_then(|c| widths.get(c.checked_sub(32)?)).copied().unwrap_or(USUAL)
        };
        text.chars().map(one).sum::<i64>() as f64 / 1000.0 * f64::from(style.size)
    }
}

/// Parte un texto en renglones que no pasan de `width` puntos.
pub fn wrapped(text: &str, width: f64, style: &TextStyle, widths: &mut Widths) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        if let Some(line) = lines.last_mut() {
            let longer = format!("{line} {word}");
            if widths.measure(style, &longer) <= width {
                *line = longer;
                continue;
            }
        }
        lines.push(word.to_owned());
    }
    lines
}

/// Coloca una traducción en el sitio del original: primero a su tamaño y, si no cabe, un poco más pequeña.
fn fitted(unit: &Unit, text: &str, page: (f64, f64), widths: &mut Widths) -> Written {
    /// Más pequeña que esto ya no se lee bien: se prefiere que sobresalga.
    const SMALLEST: f32 = 0.62;
    const STEP: f32 = 0.95;
    let width = f64::from(unit.room.x1 - unit.room.x0) * page.0;
    let space = f64::from(unit.room.y1 - unit.rect.y0) * page.1;
    let original = f64::from(unit.style.size);
    // Distancia entre renglones del original, si tenía varios.
    let leading = match unit.lines {
        1 => original * 1.17,
        n => {
            let between = f64::from(height(&unit.rect) - unit.line) * page.1 / (n as f64 - 1.0);
            between.clamp(original, original * 2.2)
        }
    };
    let mut style = unit.style.clone();
    loop {
        let scale = f64::from(style.size) / original.max(0.1);
        let lines = wrapped(text, width, &style, widths);
        let widest = lines.iter().map(|l| widths.measure(&style, l)).fold(0.0, f64::max);
        let used = leading * scale * (lines.len() as f64 - 1.0) + f64::from(style.size);
        // Se admite un pelo de más: las medidas de la fuente original no son idénticas.
        let is_fine = widest <= width * 1.01 && used <= space.max(f64::from(height(&unit.rect)) * page.1) * 1.03;
        if is_fine || style.size * STEP < unit.style.size * SMALLEST {
            let start = |line: &str, widths: &mut Widths| {
                let slack = if unit.is_centered { (width - widths.measure(&style, line)) / 2.0 } else { 0.0 };
                unit.room.x0 + (slack / page.0) as f32
            };
            let lines = lines.into_iter().map(|l| (start(&l, widths), l)).collect();
            return Written { area: unit.rect, lines, leading: (leading * scale) as f32, style, face: None };
        }
        style.size *= STEP;
    }
}

/// Párrafo de una página que contiene ese punto.
///
/// # Errors
///
/// Si la página no se puede leer, es un escaneo o ahí no hay ningún párrafo.
pub fn paragraph_at(doc: &Document, page: usize, (x, y): (f32, f32)) -> Result<Unit, String> {
    let error = |e: PdfError| e.to_string();
    if doc.has_hidden_text(page).map_err(error)? {
        return Err("Esta página es un escaneo: su texto es una imagen y no se puede cambiar.".into());
    }
    let size = doc.page_size(page).ok_or("La página no existe.")?;
    let found = units(doc.spans(page).map_err(error)?, size, false).into_iter().find(|u| u.rect.contains(x, y));
    found.ok_or_else(|| "Aquí no hay un párrafo que se pueda cambiar. Prueba con «Editar texto».".into())
}

/// Reparte un texto nuevo en el sitio de un párrafo. Si no cabe, lo reduce un poco.
pub fn rearranged(unit: &Unit, text: &str, page: (f64, f64), face: Option<Vec<u8>>) -> Written {
    let mut widths = Widths::default();
    if let Some(known) = face.as_deref().and_then(sfnt::western) {
        widths.0.insert((unit.style.family as u8, unit.style.bold, unit.style.italic), known.widths);
    }
    Written { face, ..fitted(unit, text, page, &mut widths) }
}

/// Hay algo que traducir: un número o un código se dejan intactos.
fn has_words(text: &str) -> bool {
    text.split(|c: char| !c.is_alphabetic()).any(|w| w.chars().count() > 1)
}

/// Color del papel bajo una zona: el que más se repite en ella.
fn paper(pixels: &[u32], size: (usize, usize), area: &Rect) -> Rgb {
    let at = |v: f32, max: usize| ((v.clamp(0.0, 1.0) * max as f32) as usize).min(max.saturating_sub(1));
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for y in at(area.y0, size.1)..=at(area.y1, size.1) {
        for x in at(area.x0, size.0)..=at(area.x1, size.0) {
            // Tonos parecidos cuentan como uno.
            if let Some(p) = pixels.get(y * size.0 + x) {
                *counts.entry(p & 0x00F8_F8F8).or_default() += 1;
            }
        }
    }
    let common = counts.into_iter().max_by_key(|&(color, n)| (n, color)).map_or(0x00F8_F8F8, |c| c.0);
    let part = |shift: u32| {
        let v = (common >> shift) as u8;
        v | v >> 5
    };
    Rgb(part(16), part(8), part(0))
}

/// Traduce el texto de una página en su sitio. Devuelve cuántas partes se quedaron como estaban por no poder cambiarse.
fn page(
    doc: &mut Held<Document>,
    index: usize,
    translator: &Translator,
    widths: &mut Widths,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<usize, String> {
    const DPI: f64 = 72.0;
    let error = |e: PdfError| e.to_string();
    let (size, spans, is_scan) = doc.with(|d| {
        let size = d.page_size(index).ok_or("La página no existe.")?;
        Ok::<_, String>((size, d.spans(index).map_err(error)?, d.has_hidden_text(index).map_err(error)?))
    })?;
    let turned = spans.iter().filter(|s| is_turned(s, size) && has_words(&s.text)).count();
    let units: Vec<Unit> = units(spans, size, is_scan).into_iter().filter(|u| has_words(&u.text)).collect();
    if units.is_empty() {
        return Ok(turned);
    }
    let texts: Vec<String> = units.iter().map(|u| u.text.clone()).collect();
    let done = translator.translate(&texts, check)?;
    let new: Vec<Written> = units
        .iter()
        .zip(&done)
        .filter(|(u, t)| u.text != **t && !t.trim().is_empty())
        .map(|(u, t)| fitted(u, t, size, widths))
        .collect();
    doc.with(|d| {
        let mut covers = Vec::new();
        if is_scan {
            let region = d.region_at(index, DPI).map_err(error)?;
            let pixels = d.render(region, Purpose::Print).map_err(error)?;
            let size = (region.w as usize, region.h as usize);
            covers = new.iter().map(|w| paper(&pixels, size, &w.area)).collect();
        }
        d.rewrite(index, &new, &covers).map(|kept| kept + turned).map_err(error)
    })
}

/// Traduce un PDF y lo devuelve como otro PDF con el mismo diseño. Con `both`, detrás de cada página va su traducción.
/// Devuelve también si alguna parte no se pudo cambiar.
///
/// # Errors
///
/// Si se cancela, el documento no tiene texto o falta descargar un idioma.
pub fn document(
    tools: &Tools<'_>,
    data: Vec<u8>,
    (from, to): (&str, &str),
    both: bool,
    is_signed: bool,
) -> Result<(Vec<u8>, bool), String> {
    let error = |e: PdfError| e.to_string();
    let translator = Translator::open(from, to)?;
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data.clone(), None).map_err(error))?;
    let total = doc.with(|d| d.page_count());
    let (mut widths, mut kept, mut has_text) = (Widths::default(), 0, false);
    for i in 0..total {
        tools.check()?;
        (tools.report)("Traduciendo", i, total);
        has_text |= doc.with(|d| d.text(i).is_ok_and(|t| !t.chars.is_empty()));
        kept += page(&mut doc, i, &translator, &mut widths, &|| tools.check())?;
    }
    if !has_text {
        return Err("Este documento no tiene texto que traducir. Si es un escaneo, usa antes «Reconocer texto».".into());
    }
    // Una copia traducida no puede llevar la firma del original: se pasan solo las páginas.
    let new = if both || is_signed {
        let mut original = Held::new(|| library.open_bytes(data, None).map_err(error))?;
        doc.with_other(&mut original, |d, o| mixed(&library, both.then_some(&*o), d, total)).map_err(error)?
    } else {
        doc.with(|d| d.to_bytes()).map_err(error)?
    };
    Ok((new, kept > 0))
}

fn mixed(
    library: &Library,
    original: Option<&Document>,
    translated: &Document,
    total: usize,
) -> Result<Vec<u8>, PdfError> {
    let new = library.create()?;
    for i in 0..total {
        if let Some(original) = original {
            new.import(original, Some(&[i]), new.page_count())?;
        }
        new.import(translated, Some(&[i]), new.page_count())?;
    }
    new.to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: (f64, f64) = (595.0, 842.0);

    fn span(text: &str, x0: f32, y0: f32, x1: f32) -> TextSpan {
        let style = TextStyle { family: Family::Sans, bold: false, italic: false, size: 10.0, color: Rgb(0, 0, 0) };
        TextSpan { rect: Rect { x0, y0, x1, y1: y0 + 0.012 }, text: text.into(), style, font: String::new() }
    }

    #[test]
    fn a_paragraph_is_rewritten_in_its_place() {
        use crate::pdfium::{Edit, TEST_LOCK, test_dll};
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let doc = library.create().expect("se crea");
        doc.new_page(0, PAGE).expect("se crea");
        let lines = [
            "El presente informe resume las actividades realizadas durante el año por la",
            "oficina de estadística y las recomendaciones que se hicieron a cada una de",
            "las áreas.",
        ];
        for (n, line) in lines.iter().chain([&"Otro párrafo que no cambia."]).enumerate() {
            let y = 0.1 + n as f32 * 0.016 + if n > 2 { 0.1 } else { 0.0 };
            doc.print_line(0, (0.1, y), 11.0, line).expect("se escribe");
        }
        let doc = library.open_bytes(doc.to_bytes().expect("se guarda"), None).expect("se abre");
        let found = paragraph_at(&doc, 0, (0.3, 0.11)).expect("hay un párrafo");
        assert_eq!(found.text, lines.join(" "));
        let text =
            found.text.replace("cada una de las áreas", "todas las áreas del hospital y de sus centros de salud");
        let new = Box::new(rearranged(&found, &text, PAGE, None));
        assert_eq!(new.lines.len(), 3, "{new:?}");
        doc.apply(&Edit::Rewrite { page: 0, new }).expect("se cambia");
        let doc = library.open_bytes(doc.to_bytes().expect("se guarda"), None).expect("se abre");
        assert_eq!(paragraph_at(&doc, 0, (0.3, 0.11)).expect("sigue ahí").text, text);
        assert!(!doc.text(0).expect("texto").find("Otro párrafo que no cambia.").is_empty());
        assert!(paragraph_at(&doc, 0, (0.5, 0.8)).is_err());
    }

    #[test]
    fn paragraphs_join_and_cells_do_not() {
        let found = units(
            vec![
                span("Un título", 0.4, 0.05, 0.6),
                span("El\u{A0}hospital\u{A0}aprobó\u{A0}el\u{A0}informe de este año y lo en-", 0.1, 0.10, 0.9),
                span("vió a la\u{A0}oficina.", 0.1, 0.115, 0.4),
                span("Lápiz azul", 0.1, 0.30, 0.2),
                span("10.50", 0.5, 0.30, 0.56),
                span("Papel bond", 0.1, 0.315, 0.2),
                span("12.50", 0.5, 0.315, 0.56),
            ],
            PAGE,
            false,
        );
        let texts: Vec<&str> = found.iter().map(|u| u.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Un título",
                "El hospital aprobó el informe de este año y lo envió a la oficina.",
                "Lápiz azul",
                "10.50",
                "Papel bond",
                "12.50"
            ]
        );
        assert!(found[0].is_centered && !found[1].is_centered && !found[2].is_centered);
        assert!(found[2].room.x1 < 0.5, "no puede tapar la celda vecina");
        assert!(found[2].room.y1 <= found[4].rect.y0);
        assert!(!has_words("10.50") && !has_words("N 5") && has_words("Papel 5"));
    }

    #[test]
    fn bullets_stay_with_their_text() {
        let mut bullet = span("·", 0.103, 0.7286, 0.105);
        bullet.rect.y1 = 0.7299;
        let text = TextSpan {
            rect: Rect { x0: 0.107, y0: 0.7246, x1: 0.46, y1: 0.7367 },
            ..span(" Adjuntar copia", 0.0, 0.0, 0.0)
        };
        let found = units(vec![bullet, text], PAGE, false);
        assert_eq!(found.iter().map(|u| u.text.as_str()).collect::<Vec<_>>(), ["· Adjuntar copia"]);
    }

    #[test]
    fn long_translations_shrink_to_fit() {
        let unit = units(vec![span("Pago", 0.1, 0.1, 0.2), span("Total", 0.21, 0.1, 0.3)], PAGE, false).remove(0);
        let narrow = Unit { room: Rect { x1: 0.3, y1: 0.115, ..unit.rect }, ..unit };
        let mut widths = Widths::default();
        let same = fitted(&narrow, "Payment", PAGE, &mut widths);
        assert_eq!((same.style.size, same.lines.len()), (10.0, 1));
        let long = fitted(&narrow, "Zahlungsbestätigung der Verwaltung", PAGE, &mut widths);
        assert!(long.style.size < 10.0 && long.style.size >= 6.0, "{}", long.style.size);
        let all: Vec<&str> = long.lines.iter().map(|l| l.1.as_str()).collect();
        assert_eq!(all.join(" "), "Zahlungsbestätigung der Verwaltung");
    }

    #[test]
    fn the_paper_color_wins_over_the_ink() {
        let mut pixels = vec![0x00FF_FFF0; 100];
        pixels[..30].fill(0);
        assert_eq!(paper(&pixels, (10, 10), &Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 }), Rgb(255, 255, 247));
    }

    /// Con los idiomas instalados: `RUSTPDF_ENTRADA` es la carpeta con los PDF y ahí quedan los traducidos.
    #[test]
    #[ignore = "necesita los modelos descargados"]
    fn real_files_keep_their_design() {
        use std::path::Path;
        use std::sync::atomic::AtomicBool;
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let folder = std::path::PathBuf::from(std::env::var_os("RUSTPDF_ENTRADA").expect("carpeta de los PDF"));
        let (dll, cancel) = (crate::pdfium::test_dll(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        for (name, both) in [("diseño", false), ("escaneo", true)] {
            let mut file = folder.join(format!("{name}.pdf"));
            if name == "escaneo" {
                let ocr = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/vendor/ocr"));
                let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
                let output = folder.join("ocr");
                std::fs::create_dir_all(&output).expect("carpeta");
                let _ = std::fs::remove_file(output.join("escaneo.pdf"));
                crate::batch::one_file(&tools, &file, crate::batch::Task::Ocr, &output).expect("reconoce");
                file = output.join("escaneo.pdf");
            }
            let data = std::fs::read(file).expect("existe");
            let (new, has_rest) = document(&tools, data, ("es", "en"), both, false).expect("traduce");
            println!("{name}: queda algo sin traducir: {has_rest}");
            std::fs::write(folder.join(format!("{name}-en.pdf")), new).expect("guarda");
        }
    }
}
