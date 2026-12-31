//! Páginas de índice, como la tabla de contenido de un procesador de textos: de los títulos, de los marcadores o de
//! las tablas y figuras, con enlaces a cada página.

use lopdf::{Document as Pdf, Object, dictionary};

use crate::batch::{Held, Tools, load};
use crate::dossier::set_outline;
use crate::headings;
use crate::i18n::tr;
use crate::objects::{self, entry};
use crate::pdfium::{Document, Edit, Family, Library, PdfError, Rgb, TextStyle};
use crate::relayout::{Widths, wrapped};

/// Lo que une cada título con su número de página.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Leader {
    #[default]
    Dots,
    Dashes,
    Line,
    None,
}

impl Leader {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Dots, "Puntos ........"),
        (Self::Dashes, "Guiones - - - -"),
        (Self::Line, "Línea ______"),
        (Self::None, "Ninguno"),
    ];

    /// Relleno que cabe en ese ancho y lo que ocupa, en puntos.
    pub fn fill(self, room: f64, style: &TextStyle, widths: &mut Widths) -> (String, f64) {
        let unit = match self {
            Self::Dots => ".",
            Self::Dashes => "- ",
            Self::Line => "_",
            Self::None => return (String::new(), 0.0),
        };
        let one = widths.measure(style, unit);
        let count = (room / one).floor().clamp(0.0, 500.0);
        (unit.repeat(count as usize).trim_end().to_owned(), count * one)
    }
}

/// Aspecto del índice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Design {
    /// El primer nivel en negrita.
    Classic,
    /// El primer nivel en mayúsculas.
    Formal,
    /// Con color.
    Modern,
    Simple,
}

impl Design {
    pub const ALL: [(Self, &'static str); 4] =
        [(Self::Classic, "Clásico"), (Self::Formal, "Formal"), (Self::Modern, "Moderno"), (Self::Simple, "Sencillo")];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Los títulos que se reconocen; también se crean los marcadores.
    Headings,
    /// Los marcadores que ya tiene el documento.
    Bookmarks,
    /// Los rótulos de tablas, cuadros y figuras.
    Captions,
}

/// Página de índice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sheet {
    pub design: Design,
    pub leader: Leader,
    /// Va detrás de la carátula, en vez de al principio.
    pub after_cover: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contents {
    pub source: Source,
    /// Cuántos niveles se incluyen.
    pub levels: usize,
    /// Sin página, solo se crean los marcadores.
    pub sheet: Option<Sheet>,
}

/// Entrada del índice: nivel, texto y página.
pub type Item = (usize, String, usize);

/// Zona de una página que lleva a otra: página del enlace, recuadro de 0 a 1 y destino.
pub type Jump = (usize, [f64; 4], usize);

/// Señala en el PDF las páginas de índice, para sustituirlas al volver a crearlo.
const MARK: &str = "RustPDFIndice";
/// A4, en puntos.
const PAPER: (f64, f64) = (595.28, 841.89);

/// Crea el índice pedido.
///
/// # Errors
///
/// Si se cancela, no hay nada que poner en el índice o el documento está dañado.
pub fn create(tools: &Tools<'_>, data: Vec<u8>, wanted: Contents) -> Result<(Vec<u8>, String), String> {
    let error = |e: PdfError| e.to_string();
    let mut pdf = objects::load(&data)?;
    let is_index = |id| pdf.get_dictionary(id).is_ok_and(|d| d.has(MARK.as_bytes()));
    let old: Vec<usize> =
        objects::pages(&pdf).into_iter().enumerate().filter(|(_, id)| is_index(*id)).map(|(i, _)| i).collect();
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data, None).map_err(error))?;
    if wanted.sheet.is_some() && !old.is_empty() {
        // El índice anterior se sustituye.
        doc.with(|d| d.apply(&Edit::DeletePages(old.clone()))).map_err(error)?;
    }
    let skipped = if wanted.sheet.is_some() { &[][..] } else { &old[..] };
    let mut items: Vec<Item> = match wanted.source {
        Source::Headings => headings::find(tools, &mut doc, skipped)?,
        Source::Captions => headings::captions(tools, &mut doc, skipped)?,
        Source::Bookmarks => {
            let all = doc.with(|d| d.outline());
            all.into_iter().filter_map(|(level, title, page)| Some((level, title, page?))).collect()
        }
    };
    items.retain(|i| i.0 < wanted.levels);
    if items.is_empty() {
        return Err(match wanted.source {
            Source::Headings => "No se reconoció ningún título. Si es un escaneo, usa antes «Reconocer texto».",
            Source::Bookmarks => "El documento no tiene marcadores. Elige «Los títulos» para crearlos.",
            Source::Captions => "No se encontró ningún rótulo como «Tabla 1.» o «Figura 2.».",
        }
        .into());
    }
    let count = items.len();
    let Some(sheet) = wanted.sheet else {
        set_outline(&mut pdf, &items)?;
        return Ok((objects::save(&mut pdf)?, format!("Marcadores creados: {count}")));
    };
    tools.check()?;
    let total = doc.with(|d| d.page_count());
    let at = usize::from(sheet.after_cover && total > 1);
    let title = if wanted.source == Source::Captions { "Índice de tablas y figuras" } else { "Tabla de contenido" };
    let title = tr(title).into_owned();
    let (front, mut jumps) = draw(&library, &title, &items, sheet, at).map_err(error)?;
    let added = front.page_count();
    let data = doc.with(|d| {
        d.import(&front, None, at)?;
        d.to_bytes_unlocked()
    });
    let mut pdf = objects::load(&data.map_err(error)?)?;
    for id in objects::pages(&pdf).into_iter().skip(at).take(added) {
        pdf.get_dictionary_mut(id).map_err(|e| e.to_string())?.set(MARK, true);
    }
    for jump in &mut jumps {
        jump.0 += at;
    }
    link(&mut pdf, &jumps)?;
    if wanted.source == Source::Headings {
        let mut marks = vec![(0, title, at)];
        marks.extend(items.into_iter().map(|(level, text, page)| (level, text, shifted(page, at, added))));
        // Lo que va antes del índice sigue antes.
        marks.sort_by_key(|m| m.2);
        set_outline(&mut pdf, &marks)?;
    }
    Ok((objects::save(&mut pdf)?, format!("Índice creado con {count} entradas")))
}

/// Página que ocupa ahora una página, tras añadir `added` en `at`.
fn shifted(page: usize, at: usize, added: usize) -> usize {
    if page < at { page } else { page + added }
}

/// Renglón ya repartido.
struct Row {
    level: usize,
    text: String,
    /// Página, en el último renglón de cada entrada.
    page: Option<usize>,
    target: usize,
}

/// Dibuja las páginas del índice en un documento aparte.
fn draw(
    library: &Library,
    title: &str,
    items: &[Item],
    sheet: Sheet,
    at: usize,
) -> Result<(Document, Vec<Jump>), PdfError> {
    const LEFT: f64 = 64.0;
    const RIGHT: f64 = PAPER.0 - LEFT;
    const TOP: f64 = 118.0;
    const LOWEST: f64 = PAPER.1 - 64.0;
    const STEP: f64 = 19.0;
    const INDENT: f64 = 18.0;
    /// Sitio para el número.
    const NUMBER: f64 = 40.0;
    const DEEPEST: usize = 6;
    const GAP: f64 = 4.0;
    let accent = Rgb(29, 78, 216);
    let style = |level: usize| {
        let is_strong = level == 0 && sheet.design != Design::Simple;
        let color = if is_strong && sheet.design == Design::Modern { accent } else { Rgb(20, 24, 32) };
        TextStyle { family: Family::Sans, bold: is_strong, italic: false, size: 11.0, color }
    };
    let mut widths = Widths::default();
    let mut rows = Vec::new();
    for (level, text, page) in items {
        let level = (*level).min(DEEPEST);
        let text = if level == 0 && sheet.design == Design::Formal { text.to_uppercase() } else { text.clone() };
        let room = RIGHT - LEFT - NUMBER - level as f64 * INDENT;
        let lines = wrapped(&text, room, &style(level), &mut widths);
        let last = lines.len().saturating_sub(1);
        rows.extend(lines.into_iter().enumerate().map(|(i, text)| Row {
            level,
            text,
            page: (i == last).then_some(*page),
            target: *page,
        }));
    }
    let per_page = ((LOWEST - TOP) / STEP) as usize;
    let added = rows.len().div_ceil(per_page);
    let doc = library.create()?;
    let mut jumps = Vec::new();
    let write = |page: usize, x: f64, y: f64, text: String, style: TextStyle| {
        let at = ((x / PAPER.0) as f32, (y / PAPER.1) as f32);
        doc.apply(&Edit::Text { page, at, lines: vec![text], style, frame: None })
    };
    for (sheet_at, rows) in rows.chunks(per_page).enumerate() {
        doc.apply(&Edit::InsertBlank { at: sheet_at })?;
        if sheet_at == 0 {
            let color = if sheet.design == Design::Modern { accent } else { Rgb(20, 24, 32) };
            let style = TextStyle { family: Family::Sans, bold: true, italic: false, size: 20.0, color };
            let x = if sheet.design == Design::Formal { (PAPER.0 - widths.measure(&style, title)) / 2.0 } else { LEFT };
            write(0, x, 70.0, title.to_owned(), style)?;
        }
        for (i, row) in rows.iter().enumerate() {
            let y = TOP + i as f64 * STEP;
            let x = LEFT + row.level as f64 * INDENT;
            let style = style(row.level);
            let end = x + widths.measure(&style, &row.text);
            write(sheet_at, x, y, row.text.clone(), style.clone())?;
            let target = shifted(row.target, at, added);
            jumps.push((sheet_at, [x / PAPER.0, y / PAPER.1, RIGHT / PAPER.0, (y + 15.0) / PAPER.1], target));
            let Some(page) = row.page else { continue };
            let number = (shifted(page, at, added) + 1).to_string();
            let start = RIGHT - widths.measure(&style, &number);
            let plain = TextStyle { bold: false, ..style.clone() };
            // Acaba siempre a la misma altura, sea cual sea el número.
            let stop = RIGHT - 22.0;
            let (fill, width) = sheet.leader.fill(stop - end - GAP, &plain, &mut widths);
            if !fill.is_empty() {
                write(sheet_at, stop - width, y, fill, plain)?;
            }
            write(sheet_at, start, y, number, style)?;
        }
    }
    // Pasa a ser contenido fijo.
    doc.apply(&Edit::Flatten)?;
    Ok((doc, jumps))
}

/// Pone enlaces entre páginas.
///
/// # Errors
///
/// Si el documento está dañado.
pub fn link(pdf: &mut Pdf, jumps: &[Jump]) -> Result<(), String> {
    let pages = objects::pages(pdf);
    for (page, zone, target) in jumps {
        let (Some(&page), Some(&target)) = (pages.get(*page), pages.get(*target)) else { continue };
        let Some(area) = objects::from_view(pdf, page, *zone) else { continue };
        let link = pdf.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Link",
            "Rect" => area.map(Object::from).to_vec(),
            "Border" => vec![0.into(), 0.into(), 0.into()],
            "F" => 4,
            "P" => page,
            "Dest" => vec![target.into(), "Fit".into()],
        });
        let dict = pdf.get_dictionary(page).map_err(|e| e.to_string())?;
        let mut annots = entry(pdf, dict, b"Annots").and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
        annots.push(link.into());
        pdf.get_dictionary_mut(page).map_err(|e| e.to_string())?.set("Annots", annots);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::pdfium::{LinkTarget, TEST_LOCK, test_dll};

    /// Documento de seis páginas con títulos, subtítulos y rótulos.
    fn fixture(library: &Library) -> Vec<u8> {
        let doc = library.create().expect("se crea");
        let write = |page: usize, text: &str, y: f32, size: f32| {
            let style = TextStyle { family: Family::Sans, bold: false, italic: false, size, color: Rgb(0, 0, 0) };
            let lines = vec![text.to_owned()];
            doc.apply(&Edit::Text { page, at: (0.1, y), lines, style, frame: None }).expect("escribe");
        };
        for page in 0..6 {
            doc.apply(&Edit::InsertBlank { at: page }).expect("se añade");
            write(
                page,
                &format!("{}. Tema del capítulo", ["Uno", "Dos", "Tres", "Cuatro", "Cinco", "Seis"][page]),
                0.2,
                20.0,
            );
            write(page, &format!("{}.1 Detalle del tema", page + 1), 0.3, 14.0);
            write(page, &format!("Tabla {}. Datos del año", page + 1), 0.35, 10.0);
            for i in 0..5 {
                let body = "Texto normal de la página, bastante más largo que cualquier título de este documento.";
                write(page, body, 0.4 + 0.03 * i as f32, 10.0);
            }
        }
        doc.apply(&Edit::Flatten).expect("fija");
        doc.to_bytes().expect("guarda")
    }

    #[test]
    fn makes_an_index_that_leads_to_each_page() {
        let _guard = TEST_LOCK.lock();
        let dll = test_dll();
        let library = Library::load(&dll).expect("carga");
        let cancel = AtomicBool::new(false);
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let mut data = fixture(&library);
        for (source, design, leader, after_cover, count, label) in [
            (Source::Headings, Design::Classic, Leader::Dots, false, 12, "Cinco. Tema del capítulo"),
            (Source::Headings, Design::Formal, Leader::Line, true, 12, "CINCO. TEMA DEL CAPÍTULO"),
            (Source::Bookmarks, Design::Modern, Leader::Dashes, false, 13, "Cinco. Tema del capítulo"),
            (Source::Captions, Design::Simple, Leader::None, false, 6, "Tabla 5. Datos del año"),
        ] {
            let sheet = Some(Sheet { design, leader, after_cover });
            let (made, message) =
                create(&tools, data.clone(), Contents { source, levels: 9, sheet }).expect("crea el índice");
            let doc = library.open_bytes(made.clone(), None).expect("se abre");
            assert_eq!(doc.page_count(), 7, "el índice anterior se sustituye: {source:?}");
            let at = usize::from(after_cover);
            let text = doc.text(at).expect("texto");
            assert_eq!(text.find(label).len(), 1, "{source:?}: {}", text.slice(0, 3000));
            assert!(message.contains(&count.to_string()) || source == Source::Bookmarks, "{message}");
            let links = doc.links(at).expect("enlaces");
            // Cada entrada lleva a la página donde está su texto.
            for wanted in 0..6 {
                let page = shifted(wanted, at, 1);
                assert!(links.iter().any(|l| l.target == LinkTarget::Page(page)), "{source:?} {page}: {links:?}");
            }
            let row = text.rects(text.find(label)[0].0, text.find(label)[0].1)[0];
            let line = links.iter().find(|l| l.rect.contains(row.x0 + 0.01, (row.y0 + row.y1) / 2.0)).expect("enlace");
            assert_eq!(line.target, LinkTarget::Page(5));
            if source == Source::Headings {
                let outline = doc.outline();
                assert!(
                    outline.iter().any(|(l, t, p)| (*l, t.as_str(), *p) == (0, "Cinco. Tema del capítulo", Some(5)))
                );
                assert!(outline.iter().any(|(l, t, p)| (*l, t.as_str(), *p) == (1, "5.1 Detalle del tema", Some(5))));
            }
            data = made;
        }
        let plain = library.create().expect("se crea");
        plain.apply(&Edit::InsertBlank { at: 0 }).expect("se añade");
        let empty = plain.to_bytes().expect("guarda");
        for source in [Source::Headings, Source::Bookmarks, Source::Captions] {
            assert!(create(&tools, empty.clone(), Contents { source, levels: 3, sheet: None }).is_err());
        }
    }

    #[test]
    fn a_long_index_takes_several_pages() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("carga");
        let long = "Un título muy largo que no cabe en un solo renglón y sigue en el siguiente sin pisar el número ";
        let items: Vec<Item> = (0..80).map(|i| (i % 3, format!("{long}{i}"), i)).collect();
        let sheet = Sheet { design: Design::Classic, leader: Leader::Dots, after_cover: false };
        let (doc, jumps) = draw(&library, "Índice", &items, sheet, 0).expect("se dibuja");
        let added = doc.page_count();
        assert!(added > 3);
        assert_eq!(jumps.last().expect("hay enlaces").2, 79 + added, "cuenta las páginas del propio índice");
        for page in 0..added {
            let text = doc.text(page).expect("texto");
            assert!(text.rects(0, text.chars.len() - 1).iter().all(|r| r.x1 < 0.9 && r.y1 < 0.95), "página {page}");
        }
    }
}
