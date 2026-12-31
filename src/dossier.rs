//! Expedientes: varios archivos en un PDF con carátula, índice de folios y marcadores.

use std::path::{Path, PathBuf};

use lopdf::{Dictionary, Document as Pdf, Object, ObjectId, dictionary, text_string};

use crate::batch::{Held, Tools, load};
use crate::contents::{self, Jump, Leader};
use crate::convert::{Finished, IMAGE_EXTENSIONS, Temporary, extension, load_image, write_file};
use crate::i18n::tr;
use crate::objects::{self, entry};
use crate::office::{self, OFFICE_EXTENSIONS};
use crate::pdfium::{Document, Edit, Family, Folio, Library, PdfError, Place, Rgb, TextStyle};
use crate::relayout::Widths;

/// Cambio en los marcadores. Los números siguen el orden en que se ven en el panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bookmark {
    Add {
        title: String,
        page: usize,
    },
    Rename {
        at: usize,
        title: String,
    },
    /// Quita también los que contiene.
    Remove {
        at: usize,
    },
}

/// Marcador con su nivel y sus datos, sin los enlaces con los demás.
type Entry = (usize, Dictionary);

/// Lee los marcadores en el orden en que se ven.
fn read(pdf: &Pdf) -> Vec<Entry> {
    const MAX_ITEMS: usize = 20_000;
    let mut out = Vec::new();
    let first = |dict: &Dictionary, key: &[u8]| dict.get(key).and_then(Object::as_reference).ok();
    let root = pdf.catalog().ok().and_then(|c| objects::dict_entry(pdf, c, b"Outlines"));
    let mut stack: Vec<(usize, ObjectId)> =
        root.and_then(|r| first(r, b"First")).map(|id| (0, id)).into_iter().collect();
    let mut seen = std::collections::HashSet::new();
    while let Some((level, id)) = stack.pop() {
        // Una lista dañada puede volver sobre sí misma.
        if out.len() >= MAX_ITEMS || !seen.insert(id) {
            continue;
        }
        let Ok(dict) = pdf.get_dictionary(id) else { continue };
        stack.extend(first(dict, b"Next").map(|id| (level, id)));
        stack.extend(first(dict, b"First").map(|id| (level + 1, id)));
        let mut own = dict.clone();
        for key in [&b"Parent"[..], b"Prev", b"Next", b"First", b"Last", b"Count"] {
            own.remove(key);
        }
        out.push((level, own));
    }
    out
}

/// Sustituye los marcadores del documento.
fn write(pdf: &mut Pdf, entries: Vec<Entry>) -> Result<(), String> {
    let error = |e: lopdf::Error| format!("No se pudieron guardar los marcadores: {e}");
    if entries.is_empty() {
        pdf.catalog_mut().map_err(error)?.remove(b"Outlines");
        pdf.prune_objects();
        return Ok(());
    }
    let root = pdf.new_object_id();
    let ids: Vec<ObjectId> = entries.iter().map(|_| pdf.new_object_id()).collect();
    let mut levels = Vec::with_capacity(entries.len());
    for (level, _) in &entries {
        // Un nivel solo puede ser uno más profundo que el anterior.
        levels.push(*level.min(&levels.last().map_or(0, |l: &usize| l + 1)));
    }
    let parent = |i: usize| (0..i).rev().find(|&j| levels[j] < levels[i]);
    let mut links = vec![Dictionary::new(); entries.len()];
    let mut top = dictionary! { "Type" => "Outlines" };
    // Último hermano visto en cada nivel.
    let mut last: Vec<usize> = Vec::new();
    for i in 0..entries.len() {
        let level = levels[i];
        let above = parent(i);
        links[i].set("Parent", above.map_or(root, |p| ids[p]));
        let family = above.map_or(&mut top, |p| &mut links[p]);
        if !family.has(b"First") {
            family.set("First", ids[i]);
        }
        family.set("Last", ids[i]);
        last.truncate(level + 1);
        if let Some(previous) = last.get(level).copied() {
            links[previous].set("Next", ids[i]);
            links[i].set("Prev", ids[previous]);
            last[level] = i;
        } else {
            last.push(i);
        }
    }
    let children = |i: usize| {
        (i + 1..levels.len()).take_while(|&j| levels[j] > levels[i]).filter(|&j| levels[j] == levels[i] + 1).count()
    };
    for (i, link) in links.iter_mut().enumerate() {
        let inside = children(i);
        if inside > 0 {
            // Negativo: aparecen plegados.
            link.set("Count", -(inside as i64));
        }
    }
    top.set("Count", levels.iter().filter(|&&l| l == 0).count() as i64);
    for (i, (_, mut dict)) in entries.into_iter().enumerate() {
        dict.extend(&links[i]);
        pdf.objects.insert(ids[i], dict.into());
    }
    pdf.objects.insert(root, top.into());
    pdf.catalog_mut().map_err(error)?.set("Outlines", root);
    pdf.prune_objects();
    Ok(())
}

/// Marcador nuevo que lleva al principio de una página.
fn mark(title: &str, page: ObjectId) -> Dictionary {
    dictionary! {
        "Title" => text_string(title),
        "Dest" => vec![Object::Reference(page), "Fit".into()],
    }
}

/// Pone estos marcadores: nivel, título y página.
pub fn set_outline(pdf: &mut Pdf, marks: &[(usize, String, usize)]) -> Result<(), String> {
    let pages = objects::pages(pdf);
    let entries = marks.iter().filter_map(|(level, title, page)| Some((*level, mark(title, *pages.get(*page)?))));
    let entries = entries.collect();
    write(pdf, entries)
}

/// Aplica un cambio a los marcadores.
///
/// # Errors
///
/// Si el marcador ya no existe o el documento está dañado.
pub fn change(data: &[u8], change: &Bookmark) -> Result<(Vec<u8>, String), String> {
    let gone = || "Ese marcador ya no existe.".to_owned();
    let mut pdf = objects::load(data)?;
    let mut entries = read(&pdf);
    let message = match change {
        Bookmark::Add { title, page } => {
            let pages = objects::pages(&pdf);
            let id = *pages.get(*page).ok_or("La página no existe.")?;
            // Va delante del primer marcador principal que lleve a una página posterior.
            let target = |d: &Dictionary| {
                let dest = entry(&pdf, d, b"Dest").and_then(|o| o.as_array().ok());
                let first = dest.and_then(|l| l.first()?.as_reference().ok())?;
                pages.iter().position(|p| *p == first)
            };
            let at = entries.iter().position(|(l, d)| *l == 0 && target(d).is_some_and(|p| p > *page));
            entries.insert(at.unwrap_or(entries.len()), (0, mark(title, id)));
            "Marcador añadido"
        }
        Bookmark::Rename { at, title } => {
            entries.get_mut(*at).ok_or_else(gone)?.1.set("Title", text_string(title));
            "Marcador renombrado"
        }
        Bookmark::Remove { at } => {
            let level = entries.get(*at).ok_or_else(gone)?.0;
            let inside = entries[*at + 1..].iter().take_while(|(l, _)| *l > level).count();
            entries.drain(*at..=*at + inside);
            "Marcador quitado"
        }
    };
    write(&mut pdf, entries)?;
    Ok((objects::save(&mut pdf)?, message.to_owned()))
}

/// Datos de la carátula y forma del expediente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dossier {
    pub title: String,
    pub number: String,
    pub office: String,
    pub has_index: bool,
    /// Lo que une cada documento con sus folios en el índice.
    pub leader: Leader,
    /// Primer folio, si se folia.
    pub first_folio: Option<String>,
    /// El primer folio va en la última página.
    pub descending: bool,
}

/// Documento del expediente y las páginas que ocupa.
struct Part {
    name: String,
    start: usize,
    count: usize,
    outline: Vec<(usize, String, Option<usize>)>,
}

/// Nombre de un archivo sin su extensión, para mostrarlo.
pub fn display_name(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().replace('_', " ").trim().to_owned()
}

/// Nombre de un archivo unido, su primera página y los marcadores que traía.
pub type JoinedPart = (String, usize, Vec<(usize, String, Option<usize>)>);

/// Marcadores de un documento unido: uno por archivo y, dentro, los que ya traía.
pub fn joined_outline(parts: &[JoinedPart]) -> Vec<(usize, String, usize)> {
    let mut out = Vec::new();
    for (name, start, outline) in parts {
        out.push((0, name.clone(), *start));
        let inner =
            outline.iter().filter_map(|(level, title, page)| Some((level + 1, title.clone(), start + (*page)?)));
        out.extend(inner);
    }
    out
}

/// A4 en puntos.
const PAPER: (f32, f32) = (595.28, 841.89);
const ROWS: usize = 30;

fn style(size: f32, bold: bool) -> TextStyle {
    TextStyle { family: Family::Sans, bold, italic: false, size, color: Rgb(20, 24, 32) }
}

/// Parte un texto en líneas de `max` letras, sin cortar palabras salvo que no quepan.
pub fn wrap(text: &str, max: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let chars: Vec<char> = word.chars().collect();
        for piece in chars.chunks(max) {
            let line = lines.last_mut().expect("siempre hay una línea");
            let used = line.chars().count();
            let gap = usize::from(used > 0);
            if used + gap + piece.len() > max {
                lines.push(piece.iter().collect());
            } else {
                line.push_str(&" "[..gap]);
                line.extend(piece);
            }
        }
    }
    lines
}

/// Recorta un nombre largo.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Recorta un texto de 10 puntos para que no pase de `width` puntos, contando de más.
fn fit(text: &str, width: f32) -> String {
    let wide = |c: char| match c {
        'M' | 'W' | 'm' | 'w' | '@' | '%' | '—' | '…' => 10.0,
        c if c.is_uppercase() => 7.8,
        ' ' | '.' | ',' | 'i' | 'l' | 'j' | 't' | 'f' | 'r' | '-' => 3.4,
        _ => 5.6,
    };
    let mut used = 0.0;
    let fits = text.chars().take_while(|&c| {
        used += wide(c);
        used <= width
    });
    let count = fits.count();
    cut(text, if count < text.chars().count() { count.saturating_sub(1) } else { count })
}

/// Carátula e índice en un documento aparte, con los enlaces a la primera página de cada archivo.
fn front(
    library: &Library,
    dossier: &Dossier,
    parts: &[Part],
    total: usize,
) -> Result<(Document, Vec<Jump>), PdfError> {
    let doc = library.create()?;
    let write = |page: usize, x: f32, y: f32, lines: Vec<String>, style: TextStyle| {
        doc.apply(&Edit::Text { page, at: (x / PAPER.0, y / PAPER.1), lines, style, frame: None })
    };
    doc.apply(&Edit::InsertBlank { at: 0 })?;
    let mut y = 150.0;
    let blocks =
        [(&dossier.office, 14.0, false, 60), (&dossier.title, 26.0, true, 32), (&dossier.number, 16.0, false, 50)];
    for (text, size, bold, max) in blocks {
        if text.trim().is_empty() {
            continue;
        }
        let lines = wrap(text, max);
        let height = lines.len() as f32 * size * 1.2;
        write(0, 70.0, y, lines, style(size, bold))?;
        y += height + 34.0;
    }
    let summary = [format!("Documentos: {}", parts.len()), format!("Páginas: {total}")];
    let summary = summary.iter().map(|s| tr(s).into_owned()).collect();
    write(0, 70.0, 700.0, summary, style(12.0, false))?;
    /// Borde derecho del índice.
    const RIGHT: f32 = PAPER.0 - 60.0;
    let (mut jumps, mut widths) = (Vec::new(), Widths::default());
    if !dossier.has_index {
        doc.apply(&Edit::Flatten)?;
        return Ok((doc, jumps));
    }
    let numbers = dossier.first_folio.as_deref().and_then(Folio::parse);
    // Folio de una página del expediente; sin foliar, su número de orden.
    let folio = |page: usize| match &numbers {
        Some((prefix, first, digits)) => {
            let offset = if dossier.descending { total - 1 - page } else { page };
            format!("{prefix}{:0digits$}", u64::from(*first) + offset as u64)
        }
        None => (page + 1).to_string(),
    };
    for (n, rows) in parts.chunks(ROWS).enumerate() {
        let page = n + 1;
        doc.apply(&Edit::InsertBlank { at: page })?;
        write(page, 60.0, 60.0, vec![tr("Índice de documentos").into_owned()], style(20.0, true))?;
        let label = if numbers.is_some() { "Folios" } else { "Páginas" };
        write(page, 60.0, 100.0, vec!["N.º".into()], style(10.0, true))?;
        write(page, 95.0, 100.0, vec![tr("Documento").into_owned()], style(10.0, true))?;
        let label = tr(label).into_owned();
        let start = RIGHT - widths.measure(&style(10.0, true), &label) as f32;
        write(page, start, 100.0, vec![label], style(10.0, true))?;
        for (i, part) in rows.iter().enumerate() {
            let y = 122.0 + i as f32 * 22.0;
            let last = part.start + part.count.saturating_sub(1);
            let (a, b) = (folio(part.start), folio(last));
            let range = if part.count < 2 { a } else { format!("{a} – {b}") };
            write(page, 60.0, y, vec![(n * ROWS + i + 1).to_string()], style(10.0, false))?;
            let (name, range) = (fit(&part.name, 315.0), fit(&range, 120.0));
            let letter = style(10.0, false);
            let end = 95.0 + widths.measure(&letter, &name);
            let start = f64::from(RIGHT) - widths.measure(&letter, &range);
            let (fill, width) = dossier.leader.fill(start - end - 8.0, &letter, &mut widths);
            write(page, 95.0, y, vec![name], letter.clone())?;
            if !fill.is_empty() {
                write(page, (start - 4.0 - width) as f32, y, vec![fill], letter.clone())?;
            }
            write(page, start as f32, y, vec![range], letter)?;
            let zone = [60.0, y, RIGHT, y + 14.0].map(f64::from);
            let size = (f64::from(PAPER.0), f64::from(PAPER.1));
            jumps.push((page, [zone[0] / size.0, zone[1] / size.1, zone[2] / size.0, zone[3] / size.1], part.start));
        }
    }
    // Pasa a ser contenido fijo: como anotación se podría mover o quitar sin querer.
    doc.apply(&Edit::Flatten)?;
    Ok((doc, jumps))
}

/// Une los archivos en un expediente.
///
/// # Errors
///
/// Si algún archivo no se puede leer, está firmado o se cancela.
pub fn build(tools: &Tools<'_>, inputs: &[PathBuf], dossier: &Dossier, output: &Path) -> Result<Finished, String> {
    let error = |e: PdfError| e.to_string();
    let library = load(tools)?;
    let mut doc = Held::new(|| library.create().map_err(error))?;
    let mut parts: Vec<Part> = Vec::new();
    let mut signed = 0;
    for (i, input) in inputs.iter().enumerate() {
        tools.check()?;
        (tools.report)("Armando el expediente", i, inputs.len());
        let failed = |e: String| format!("«{}»: {e}", input.file_name().unwrap_or_default().to_string_lossy());
        let kind = extension(input);
        let mut converted = None;
        if OFFICE_EXTENSIONS.contains(&kind.as_str()) {
            let name = format!("rustpdf-expediente-{}-{i}.pdf", std::process::id());
            let pdf = Temporary(std::env::temp_dir().join(name));
            office::to_pdf(input, &pdf.0).map_err(failed)?;
            converted = Some(pdf);
        }
        let mut part = if IMAGE_EXTENSIONS.contains(&kind.as_str()) {
            let image = load_image(input)?;
            Held::new(|| library.images_to_pdf([image]).map_err(error))
        } else {
            let path = converted.as_ref().map_or(input.as_path(), |t| &t.0);
            Held::new(|| library.open(path, None).map_err(error))
        }
        .map_err(failed)?;
        let (count, outline, has_signature) = part.with(|p| (p.page_count(), p.outline(), !p.signatures().is_empty()));
        signed += usize::from(has_signature);
        let start = parts.last().map_or(0, |p| p.start + p.count);
        doc.with_other(&mut part, |d, p| d.import(p, None, start)).map_err(error).map_err(failed)?;
        parts.push(Part { name: display_name(input), start, count, outline });
    }
    let total = parts.iter().map(|p| p.count).sum::<usize>();
    if total == 0 {
        return Err("Los archivos no tienen páginas.".into());
    }
    tools.check()?;
    let (data, mut jumps) = doc.with(|d| {
        if let Some((prefix, first, digits)) = dossier.first_folio.as_deref().and_then(Folio::parse) {
            let descending = dossier.descending;
            let folio = Folio { prefix, first, digits, place: Place::TopRight, descending, ..Folio::default() };
            d.apply(&Edit::Folio(folio)).map_err(error)?;
        }
        let (front, jumps) = front(&library, dossier, &parts, total).map_err(error)?;
        d.import(&front, None, 0).map_err(error)?;
        Ok::<_, String>((d.to_bytes_unlocked().map_err(error)?, jumps))
    })?;
    let mut pdf = objects::load(&data)?;
    let ahead = objects::pages(&pdf).len() - total;
    jumps.iter_mut().for_each(|j| j.2 += ahead);
    contents::link(&mut pdf, &jumps)?;
    let mut marks = vec![(0, tr("Carátula").into_owned(), 0)];
    if dossier.has_index {
        marks.push((0, tr("Índice de documentos").into_owned(), 1));
    }
    let inside: Vec<_> = parts.into_iter().map(|p| (p.name, p.start + ahead, p.outline)).collect();
    marks.extend(joined_outline(&inside));
    set_outline(&mut pdf, &marks)?;
    write_file(output, &objects::save(&mut pdf)?)?;
    let mut message = tr(&format!("Expediente de {} documentos y {total} páginas", inside.len())).into_owned();
    if signed > 0 {
        message.push_str(&tr(&format!(". {signed} tenían firma digital: conserva los originales")));
    }
    Ok(Finished { message, path: output.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{TEST_LOCK, test_dll};
    use std::fs;
    use std::sync::atomic::AtomicBool;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
    }

    #[test]
    fn wraps_long_titles() {
        assert_eq!(wrap("uno dos tres", 7), ["uno dos", "tres"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(cut("expediente", 5), "expe…");
    }

    #[test]
    fn builds_a_dossier_with_matching_index_and_folios() {
        let _guard = TEST_LOCK.lock();
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let ocr = PathBuf::new();
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let output = std::env::temp_dir().join(format!("rustpdf-exp-{}.pdf", std::process::id()));
        let library = Library::load(&dll).expect("PDFium carga");
        let pages = library.open(&fixture("basico.pdf"), None).expect("se abre").page_count();
        for descending in [false, true] {
            let dossier = Dossier {
                title: "Adquisición de equipos".into(),
                number: "Expediente 0123-2026".into(),
                office: "Oficina de Logística".into(),
                has_index: true,
                leader: Leader::Dots,
                first_folio: Some("000101".into()),
                descending,
            };
            let done =
                build(&tools, &[fixture("basico.pdf"), fixture("basico.pdf")], &dossier, &output).expect("se arma");
            let doc = library.open(&done.path, None).expect("se abre");
            assert_eq!(doc.page_count(), pages * 2 + 2);
            assert!(!doc.text(0).expect("texto").find("Adquisición de equipos").is_empty());
            let total = pages * 2;
            // El folio de cada página es el que anuncia el índice.
            let first = if descending { 100 + total } else { 101 };
            assert!(!doc.text(1).expect("texto").find(&format!("{first:06}")).is_empty());
            assert!(!doc.text(2).expect("texto").find(&format!("{first:06}")).is_empty());
            let outline = doc.outline();
            let names: Vec<_> = outline.iter().filter(|o| o.0 == 0).map(|o| (o.1.as_str(), o.2)).collect();
            assert_eq!(
                names,
                [
                    ("Carátula", Some(0)),
                    ("Índice de documentos", Some(1)),
                    ("basico", Some(2)),
                    ("basico", Some(2 + pages))
                ]
            );
        }
        fs::remove_file(&output).expect("se limpia");
    }

    #[test]
    fn edits_bookmarks_in_the_order_shown() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("PDFium carga");
        let mut data = {
            let doc = library.create().expect("se crea");
            (0..4).for_each(|at| doc.apply(&Edit::InsertBlank { at }).expect("inserta"));
            doc.to_bytes().expect("se guarda")
        };
        let mut pdf = objects::load(&data).expect("se interpreta");
        let marks = [(0, "Uno".to_owned(), 0), (1, "Dentro".to_owned(), 1), (0, "Último".to_owned(), 3)];
        set_outline(&mut pdf, &marks).expect("se ponen");
        data = objects::save(&mut pdf).expect("se guarda");
        let titles = |data: &[u8]| -> Vec<_> { library.open_bytes(data.to_vec(), None).expect("se abre").outline() };
        let steps = [
            (Bookmark::Add { title: "Año".into(), page: 2 }, "Uno,Dentro,Año,Último"),
            (Bookmark::Rename { at: 1, title: "Anexo ñ".into() }, "Uno,Anexo ñ,Año,Último"),
            (Bookmark::Remove { at: 0 }, "Año,Último"),
            (Bookmark::Remove { at: 1 }, "Año"),
            (Bookmark::Remove { at: 0 }, ""),
        ];
        for (step, wanted) in steps {
            data = change(&data, &step).expect("se cambia").0;
            let found = titles(&data);
            assert_eq!(found.iter().map(|o| o.1.as_str()).collect::<Vec<_>>().join(","), wanted);
            assert!(found.iter().filter(|o| o.1 == "Año").all(|o| o.2 == Some(2)));
        }
        assert!(change(&data, &Bookmark::Remove { at: 0 }).is_err());
    }
}
