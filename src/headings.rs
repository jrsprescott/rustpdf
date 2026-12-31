//! Reconoce los títulos de un documento por su letra y su numeración.

use std::collections::HashMap;

use crate::batch::{Held, Tools};
use crate::contents::Item;
use crate::pdfium::{Document, TextSpan};
use crate::text::words;

#[derive(Debug, Clone, PartialEq)]
struct Line {
    page: usize,
    text: String,
    /// Tamaño de letra en medios puntos, para poder agrupar.
    size: i32,
    is_bold: bool,
    top: f32,
    bottom: f32,
}

/// Títulos del documento, salvo los de esas páginas.
///
/// # Errors
///
/// Si se cancela o una página no se puede leer.
pub fn find(tools: &Tools<'_>, doc: &mut Held<Document>, skipped: &[usize]) -> Result<Vec<Item>, String> {
    let (all, total) = read(tools, doc, skipped)?;
    Ok(headings(&all, total))
}

/// Rótulos de tablas y figuras, como «Tabla 1. Personal por sede».
///
/// # Errors
///
/// Si se cancela o una página no se puede leer.
pub fn captions(tools: &Tools<'_>, doc: &mut Held<Document>, skipped: &[usize]) -> Result<Vec<Item>, String> {
    let (all, _) = read(tools, doc, skipped)?;
    Ok(all.into_iter().filter(|l| is_caption(&l.text)).map(|l| (0, l.text, l.page)).collect())
}

fn read(tools: &Tools<'_>, doc: &mut Held<Document>, skipped: &[usize]) -> Result<(Vec<Line>, usize), String> {
    let total = doc.with(|d| d.page_count());
    let mut all = Vec::new();
    for page in (0..total).filter(|p| !skipped.contains(p)) {
        tools.check()?;
        (tools.report)("Buscando los títulos", page, total);
        all.extend(lines(page, doc.with(|d| d.spans(page)).map_err(|e| e.to_string())?));
    }
    Ok((all, total))
}

fn is_caption(text: &str) -> bool {
    const KINDS: [&str; 24] = [
        "tabla",
        "cuadro",
        "figura",
        "grafico",
        "grafica",
        "ilustracion",
        "imagen",
        "mapa",
        "foto",
        "table",
        "figure",
        "chart",
        "map",
        "tabela",
        "quadro",
        "tableau",
        "graphique",
        "tabelle",
        "abbildung",
        "diagramm",
        "tabella",
        "immagine",
        "mappa",
        "anexo",
    ];
    const MAX_LETTERS: usize = 160;
    let mut rest = text.split_whitespace();
    let is_kind = rest.next().is_some_and(|w| words(w).first().is_some_and(|w| KINDS.contains(&w.as_str())));
    let mut next = rest.next().unwrap_or_default();
    if matches!(next.to_lowercase().as_str(), "n.°" | "n°" | "nº" | "n.º" | "n." | "no." | "nro.") {
        next = rest.next().unwrap_or_default();
    }
    let digits = next.trim_start_matches(|c: char| !c.is_ascii_digit() && !c.is_whitespace());
    let is_numbered = digits.starts_with(|c: char| c.is_ascii_digit()) && next.len() - digits.len() <= 4;
    // «Tabla 1 muestra…» es una frase; «Tabla 1. Muestra» y «Tabla 1 Muestra», un rótulo.
    let is_closed = next.ends_with(['.', ':', '-', '–', ')']);
    let title = rest.next().unwrap_or_default();
    let is_title = is_closed || !title.starts_with(char::is_lowercase);
    is_kind
        && is_numbered
        && is_title
        && !title.is_empty()
        && !text.contains("....")
        && text.chars().count() <= MAX_LETTERS
}

/// Une los trozos que están a la misma altura.
fn lines(page: usize, spans: Vec<TextSpan>) -> Vec<Line> {
    let mut out: Vec<(Line, usize)> = Vec::new();
    for s in spans {
        let text = s.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let letters = text.chars().count();
        if letters == 0 {
            continue;
        }
        let (size, middle) = ((s.style.size * 2.0).round() as i32, (s.rect.y0 + s.rect.y1) / 2.0);
        match out.last_mut() {
            Some((line, longest)) if line.top < middle && middle < line.bottom => {
                line.text.push(' ');
                line.text.push_str(&text);
                line.is_bold &= s.style.bold;
                line.top = line.top.min(s.rect.y0);
                line.bottom = line.bottom.max(s.rect.y1);
                // Manda la letra del trozo más largo.
                if letters > *longest {
                    (line.size, *longest) = (size, letters);
                }
            }
            _ => {
                out.push((Line { page, text, size, is_bold: s.style.bold, top: s.rect.y0, bottom: s.rect.y1 }, letters))
            }
        }
    }
    out.into_iter().map(|(l, _)| l).collect()
}

/// Cómo empieza un título numerado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Number {
    None,
    /// «CAPÍTULO I» o «Anexo 2».
    Part,
    /// «1.» es 1 y «1.2.3» es 3.
    Depth(usize),
    /// «IV.»
    Roman,
}

fn number(text: &str) -> Number {
    const PARTS: [&str; 16] = [
        "capitulo", "titulo", "seccion", "anexo", "parte", "chapter", "section", "annex", "part", "chapitre", "partie",
        "kapitel", "anhang", "capitolo", "sezione", "allegato",
    ];
    let mut first = text.split_whitespace();
    let (Some(one), two) = (first.next(), first.next()) else { return Number::None };
    let known = words(one);
    if known.first().is_some_and(|w| PARTS.contains(&w.as_str())) && two.is_some() {
        return Number::Part;
    }
    let body = one.trim_end_matches(['-', ')', '.', ':', '°', 'º']);
    let is_closed = body.len() < one.len();
    let groups: Vec<&str> = body.split('.').collect();
    let is_decimal = groups.iter().all(|g| (1..=3).contains(&g.len()) && g.bytes().all(|b| b.is_ascii_digit()));
    if two.is_none() {
        Number::None
    } else if is_decimal && (is_closed || groups.len() > 1) {
        Number::Depth(groups.len())
    } else if is_closed && !body.is_empty() && body.bytes().all(|b| b"IVXLC".contains(&b)) {
        Number::Roman
    } else {
        Number::None
    }
}

fn headings(lines: &[Line], pages: usize) -> Vec<Item> {
    const MAX_LETTERS: usize = 140;
    const MAX_HEADINGS: usize = 3000;
    let letters = |t: &str| t.chars().filter(|c| c.is_alphabetic()).count();
    // La letra con más texto es la del cuerpo.
    let mut weight: HashMap<(i32, bool), usize> = HashMap::new();
    // Lo que se repite en muchas páginas es un encabezado, no un título.
    let mut repeated: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
    let plain = |l: &Line| {
        /// Borde de la hoja, donde un encabezado cambia solo en el número de página.
        const EDGE: f32 = 0.08;
        let is_edge = (l.top < EDGE || l.bottom > 1.0 - EDGE) && number(&l.text) == Number::None;
        let is_number = |w: &String| w.bytes().all(|b| b.is_ascii_digit());
        words(&l.text).into_iter().filter(|w| !(is_edge && is_number(w))).collect::<Vec<_>>()
    };
    for l in lines {
        *weight.entry((l.size, l.is_bold)).or_default() += letters(&l.text);
        let seen = repeated.entry(plain(l)).or_default();
        if seen.last() != Some(&l.page) {
            seen.push(l.page);
        }
    }
    let Some((&(body, body_bold), _)) = weight.iter().max_by_key(|(k, w)| (**w, **k)) else { return Vec::new() };
    let is_heading = |l: &Line| {
        let count = letters(&l.text);
        let is_short = count >= 3 && l.text.chars().count() <= MAX_LETTERS;
        let is_running = repeated.get(&plain(l)).is_some_and(|p| p.len() >= 3.max(pages / 4));
        if !is_short || is_running || l.text.ends_with([',', ';']) || l.text.contains("....") {
            return false;
        }
        let is_big = l.size * 100 >= body * 115;
        let is_strong = l.is_bold && !body_bold && l.size >= body;
        let is_loud = !l.text.chars().any(char::is_lowercase);
        let numbered = number(&l.text);
        let is_full = l.text.ends_with('.') && l.text.chars().count() > 60;
        (is_big && !is_full) || (is_strong && !is_full && (is_loud || numbered != Number::None || !l.text.ends_with(':')))
            // Con la letra del cuerpo solo vale lo que no deja dudas.
            || (is_loud && matches!(numbered, Number::Part | Number::Roman | Number::Depth(_)) && l.size >= body)
    };
    let mut found: Vec<(Line, Number)> = Vec::new();
    let mut was_heading = false;
    for l in lines {
        if !is_heading(l) {
            was_heading = false;
            continue;
        }
        let numbered = number(&l.text);
        // Un título largo sigue en la línea siguiente, con la misma letra.
        if let Some((last, _)) = found.last_mut().filter(|_| was_heading)
            && (last.page, last.size, last.is_bold) == (l.page, l.size, l.is_bold)
            && numbered == Number::None
            && l.top - last.bottom < (l.bottom - l.top) * 0.9
            && last.text.chars().count() + l.text.chars().count() <= MAX_LETTERS * 2
        {
            last.text.push(' ');
            last.text.push_str(&l.text);
            last.bottom = l.bottom;
        } else if found.len() < MAX_HEADINGS {
            found.push((l.clone(), numbered));
        }
        was_heading = true;
    }
    // Cada letra distinta es un nivel, de la más grande a la más pequeña.
    let mut styles: Vec<(i32, bool)> = found.iter().map(|(l, _)| (l.size, l.is_bold)).collect();
    styles.sort_unstable_by(|a, b| b.cmp(a));
    styles.dedup();
    let mut base = 0;
    let mut out = Vec::with_capacity(found.len());
    for (l, numbered) in found {
        let own = styles.iter().position(|s| *s == (l.size, l.is_bold)).unwrap_or(0).min(2);
        let level = match numbered {
            // «1.2» cuelga de «1.», tenga la letra que tenga.
            Number::Depth(depth) if depth > 1 => base + depth - 1,
            _ => {
                base = own;
                own
            }
        };
        out.push((level, l.text, l.page));
    }
    let least = out.iter().map(|h: &Item| h.0).min().unwrap_or(0);
    out.iter_mut().for_each(|h| h.0 -= least);
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::contents::{Contents, Source, create};
    use crate::pdfium::{Edit, Family, Library, Rgb, TEST_LOCK, TextStyle, test_dll};

    fn line(page: usize, text: &str, size: i32, is_bold: bool, at: f32) -> Line {
        Line { page, text: text.into(), size, is_bold, top: at, bottom: at + 0.02 }
    }

    #[test]
    fn recognizes_numbering() {
        assert_eq!(number("CAPÍTULO I Generalidades"), Number::Part);
        assert_eq!(number("1.2 Alcance"), Number::Depth(2));
        assert_eq!(number("3. Objetivo"), Number::Depth(1));
        assert_eq!(number("IV.- Conclusiones"), Number::Roman);
        assert_eq!(number("2026 fue un buen año"), Number::None);
        assert_eq!(number("Civil"), Number::None);
    }

    #[test]
    fn separates_titles_from_body_and_running_headers() {
        let text =
            "Este párrafo explica con detalle lo que se hizo durante el año en cada una de las sedes del hospital.";
        let mut all = Vec::new();
        for page in 0..4 {
            all.push(line(page, "MEMORIA ANUAL", 28, true, 0.02));
            all.push(line(page, &format!("{}. Tema del año", page + 1), 28, true, 0.1));
            all.push(line(
                page,
                &format!("que sigue en {}", ["enero", "abril", "julio", "octubre"][page]),
                28,
                true,
                0.125,
            ));
            all.push(line(page, &format!("{}.1 Detalle", page + 1), 22, true, 0.3));
            all.extend((0..5).map(|i| line(page, text, 22, false, 0.4 + 0.03 * i as f32)));
        }
        let found = headings(&all, 4);
        assert_eq!(found.len(), 8, "{found:?}");
        assert_eq!(found[0], (0, "1. Tema del año que sigue en enero".into(), 0));
        assert_eq!(found[7], (1, "4.1 Detalle".into(), 3));
        assert!(headings(&[], 0).is_empty());
    }

    #[test]
    fn tells_captions_from_sentences() {
        for yes in ["Tabla 1. Personal", "TABLA N° 3 Camas por sede", "Figura 2.1: Mapa", "Gráfico 4 – Atenciones"]
        {
            assert!(is_caption(yes), "{yes}");
        }
        for no in [
            "Tabla 1 muestra el personal",
            "Tabla de precios",
            "La tabla 1. Personal",
            "Figura 1. Mapa ..... 4",
            "Tabla 7",
        ] {
            assert!(!is_caption(no), "{no}");
        }
    }

    #[test]
    fn writes_the_outline() {
        let _guard = TEST_LOCK.lock();
        let dll = test_dll();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let library = Library::load(&dll).expect("carga");
        let doc = library.open(&path, None).expect("se abre");
        let body = "Texto normal de la página, bastante más largo que cualquier título del documento de prueba.";
        for page in 0..2 {
            let write = |text: &str, at, size| {
                let style = TextStyle { family: Family::Sans, bold: false, italic: false, size, color: Rgb(0, 0, 0) };
                let lines = vec![text.to_owned()];
                doc.apply(&Edit::Text { page, at, lines, style, frame: None }).expect("escribe");
            };
            write(&format!("CAPÍTULO {} DE PRUEBA", page + 1), (0.1, 0.5), 24.0);
            for i in 0..6 {
                write(body, (0.05, 0.6 + 0.04 * i as f32), 10.0);
            }
        }
        doc.apply(&Edit::Flatten).expect("fija el texto");
        let data = doc.to_bytes().expect("guarda");
        let cancel = AtomicBool::new(false);
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let wanted = Contents { source: Source::Headings, levels: 3, sheet: None };
        let (marked, _) = create(&tools, data, wanted).expect("marca");
        let outline = library.open_bytes(marked, None).expect("se abre").outline();
        for page in 0..2 {
            let title = format!("CAPÍTULO {} DE PRUEBA", page + 1);
            assert!(outline.iter().any(|(_, t, p)| *t == title && *p == Some(page)), "{outline:?}");
        }
        assert!(!outline.iter().any(|o| o.1.starts_with("Texto normal")), "{outline:?}");
    }
}
