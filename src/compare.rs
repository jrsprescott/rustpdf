//! Compara el texto de dos versiones de un documento y marca las diferencias.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::convert::{Finished, Job, Progress, write_file};
use crate::i18n::tr;
use crate::pdfium::{Document, Edit, Family, Library, Markup, PdfError, Rgb, TextStyle};
use crate::text::{PageText, Rect};

const ADDED: Rgb = Rgb(120, 220, 130);
const REMOVED: Rgb = Rgb(240, 90, 90);
/// Texto quitado que se copia en cada nota.
const MAX_NOTE: usize = 600;

/// Palabra con el lugar que ocupa.
#[derive(Debug, Clone)]
struct Word {
    text: String,
    page: usize,
    chars: (usize, usize),
    /// Posición en el orden interno del archivo: las consecutivas se marcan juntas.
    index: usize,
}

/// Tramo distinto: palabras `old` sustituidas por palabras `new`. Cualquiera puede estar vacío.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    old: std::ops::Range<usize>,
    new: std::ops::Range<usize>,
}

fn words(page: usize, text: &PageText) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut open = false;
    for (i, c) in text.chars.iter().enumerate() {
        let Some(c) = char::from_u32(c.unit).filter(|c| !c.is_whitespace() && *c > '\u{2}' && *c != '\u{FFFE}') else {
            open = false;
            continue;
        };
        match out.last_mut().filter(|_| open) {
            Some(word) => {
                word.text.push(c);
                word.chars.1 = i;
            }
            None => {
                let out_len = out.len();
                out.push(Word { text: c.into(), page, chars: (i, i), index: out_len });
            }
        }
        open = true;
    }
    out
}

/// Palabras en el orden en que se ven: por filas y, en cada fila, de izquierda a derecha.
fn by_sight(words: &[Word], texts: &[PageText]) -> Vec<Word> {
    let place = |w: &Word| texts[w.page].rects(w.chars.0, w.chars.1).first().copied();
    let mut placed: Vec<(Rect, Word)> = words.iter().filter_map(|w| Some((place(w)?, w.clone()))).collect();
    let middle = |r: &Rect| (r.y0 + r.y1) / 2.0;
    placed.sort_by(|a, b| a.1.page.cmp(&b.1.page).then(middle(&a.0).total_cmp(&middle(&b.0))));
    let same_row = |a: &(Rect, Word), b: &(Rect, Word)| {
        a.1.page == b.1.page && middle(&b.0) - middle(&a.0) < (a.0.y1 - a.0.y0).min(b.0.y1 - b.0.y0) / 3.0
    };
    for row in placed.chunk_by_mut(same_row) {
        row.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
    }
    placed.into_iter().map(|p| p.1).collect()
}

/// Diferencias entre dos listas: se apoya en las palabras únicas y comunes, y compara lo demás.
fn diff(old: &[&str], new: &[&str]) -> Vec<Change> {
    let mut out: Vec<Change> = Vec::new();
    let mut pending = vec![(0..old.len(), 0..new.len())];
    while let Some((mut a, mut b)) = pending.pop() {
        while !a.is_empty() && !b.is_empty() && old[a.start] == new[b.start] {
            (a.start, b.start) = (a.start + 1, b.start + 1);
        }
        while !a.is_empty() && !b.is_empty() && old[a.end - 1] == new[b.end - 1] {
            (a.end, b.end) = (a.end - 1, b.end - 1);
        }
        if a.is_empty() && b.is_empty() {
            continue;
        }
        let anchors = if a.is_empty() || b.is_empty() { Vec::new() } else { anchors(old, new, &a, &b) };
        if anchors.is_empty() {
            out.push(Change { old: a, new: b });
            continue;
        }
        // Se apilan al revés para recorrerlos en orden.
        let mut parts = Vec::with_capacity(anchors.len() + 1);
        let (mut i, mut j) = (a.start, b.start);
        for (x, y) in anchors {
            parts.push((i..x, j..y));
            (i, j) = (x + 1, y + 1);
        }
        parts.push((i..a.end, j..b.end));
        pending.extend(parts.into_iter().rev());
    }
    out
}

/// Parejas de palabras iguales, crecientes en ambas listas.
fn anchors(old: &[&str], new: &[&str], a: &std::ops::Range<usize>, b: &std::ops::Range<usize>) -> Vec<(usize, usize)> {
    /// Hasta este tamaño se calcula la mejor correspondencia exacta.
    const MAX_CELLS: usize = 1_000_000;
    let mut seen: HashMap<&str, (usize, usize, usize, usize)> = HashMap::new();
    for i in a.clone() {
        let e = seen.entry(old[i]).or_default();
        (e.0, e.1) = (e.0 + 1, i);
    }
    for j in b.clone() {
        if let Some(e) = seen.get_mut(new[j]) {
            (e.2, e.3) = (e.2 + 1, j);
        }
    }
    let mut unique: Vec<(usize, usize)> =
        seen.into_values().filter(|e| e.0 == 1 && e.2 == 1).map(|e| (e.1, e.3)).collect();
    unique.sort_unstable();
    let best = increasing(&unique);
    if !best.is_empty() || a.len().saturating_mul(b.len()) > MAX_CELLS {
        return best;
    }
    // Sin palabras únicas: subsecuencia común más larga.
    let width = b.len() + 1;
    let mut table = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if old[a.start + i] == new[b.start + j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        if old[a.start + i] == new[b.start + j] {
            out.push((a.start + i, b.start + j));
            (i, j) = (i + 1, j + 1);
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Subsecuencia más larga cuyo segundo valor crece.
fn increasing(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![usize::MAX; pairs.len()];
    for (i, p) in pairs.iter().enumerate() {
        let at = tails.partition_point(|&t| pairs[t].1 < p.1);
        if at > 0 {
            previous[i] = tails[at - 1];
        }
        if at == tails.len() { tails.push(i) } else { tails[at] = i }
    }
    let mut out = Vec::new();
    let mut next = tails.last().copied();
    while let Some(i) = next {
        out.push(pairs[i]);
        next = Some(previous[i]).filter(|&p| p != usize::MAX);
    }
    out.reverse();
    out
}

fn read(doc: &Document) -> Result<(Vec<PageText>, Vec<Word>), PdfError> {
    let texts = (0..doc.page_count()).map(|p| doc.text(p)).collect::<Result<Vec<_>, _>>()?;
    let words = texts.iter().enumerate().flat_map(|(p, t)| words(p, t)).collect();
    Ok((texts, words))
}

/// Cómo se entrega la comparación.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Cada hoja lleva la página anterior a la izquierda y la nueva a la derecha.
    Sides,
    /// La versión nueva con marcas y notas.
    Marks,
}

/// Compara `doc` (la versión nueva) con `other` (la anterior) y deja el resultado en `output`.
pub fn compare(
    library: &Library,
    doc: &Document,
    password: Option<&str>,
    other: &Path,
    output: PathBuf,
    look: Look,
) -> Result<Job, String> {
    let error = |e: PdfError| e.to_string();
    let copy = library.open_bytes(doc.to_bytes().map_err(error)?, password).map_err(error)?;
    let name = other.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let old = library.open(other, None).map_err(|e| format!("«{name}»: {e}"))?;
    if !old.rights().can_copy() {
        return Err(format!("«{name}» {}", tr(crate::convert::NO_COPY)));
    }
    let library = library.clone();
    let mut pairs = Vec::new();
    let mut edits: Option<std::vec::IntoIter<Edit>> = None;
    let (mut done, mut total, mut summary) = (0, 1, String::new());
    Ok(Box::new(move || {
        let Some(list) = &mut edits else {
            let ((old_texts, old_words), (texts, new_words)) =
                (read(&old).map_err(error)?, read(&copy).map_err(error)?);
            if old_words.is_empty() || new_words.is_empty() {
                return Err("Uno de los documentos no tiene texto. Usa antes «Reconocer texto».".into());
            }
            fn plain(words: &[Word]) -> Vec<&str> {
                words.iter().map(|w| w.text.as_str()).collect()
            }
            let mut changes = diff(&plain(&old_words), &plain(&new_words));
            let (mut old_words, mut new_words) = (old_words, new_words);
            // Cada programa guarda el texto en su orden, y al editar una línea puede quedar al final.
            // Con columnas acierta el orden interno; con texto movido por dentro, el visual.
            if !changes.is_empty() {
                let (a, b) = (by_sight(&old_words, &old_texts), by_sight(&new_words, &texts));
                let seen = diff(&plain(&a), &plain(&b));
                let size = |c: &[Change]| c.iter().map(|c| c.old.len() + c.new.len()).sum::<usize>();
                if size(&seen) < size(&changes) {
                    (changes, old_words, new_words) = (seen, a, b);
                }
            }
            if changes.is_empty() {
                return Err("Los dos documentos tienen el mismo texto. No se creó ningún archivo.".into());
            }
            let count = |f: fn(&Change) -> bool| changes.iter().filter(|c| f(c)).count();
            summary = format!(
                "{} añadidos, {} quitados y {} cambiados",
                count(|c| c.old.is_empty()),
                count(|c| c.new.is_empty()),
                count(|c| !c.old.is_empty() && !c.new.is_empty())
            );
            summary = tr(&summary).into_owned();
            // Las páginas escaneadas no se pueden comparar: se avisa para no dar una falsa seguridad.
            let blank = |t: &[PageText]| t.iter().filter(|p| p.chars.is_empty()).count();
            let skipped = blank(&old_texts) + blank(&texts);
            if skipped > 0 {
                summary.push_str(&tr(&format!(" ({skipped} páginas sin texto no se compararon)")));
            }
            let found = if look == Look::Sides {
                let gone = highlights(changes.iter().map(|c| &c.old), &old_words, &old_texts, REMOVED);
                gone.iter().try_for_each(|e| old.apply(e)).map_err(error)?;
                pairs = paired(&changes, (&old_words, old_texts.len()), (&new_words, texts.len()));
                highlights(changes.iter().map(|c| &c.new), &new_words, &texts, ADDED)
            } else {
                marks(&changes, &old_words, &new_words, &texts)
            };
            total = found.len().max(1);
            edits = Some(found.into_iter());
            return Ok(Progress::Working { done: 0, total });
        };
        // Varias por paso: cada una es rápida.
        for _ in 0..10 {
            let Some(edit) = list.next() else {
                let data = match look {
                    Look::Sides => beside(&library, &old, &copy, &pairs).and_then(|d| d.to_bytes()),
                    Look::Marks => copy.to_bytes(),
                };
                write_file(&output, &data.map_err(error)?)?;
                return Ok(Progress::Done(Finished { message: summary.clone(), path: output.clone() }));
            };
            copy.apply(&edit).map_err(error)?;
            done += 1;
        }
        Ok(Progress::Working { done, total })
    }))
}

/// Resalta esas palabras. Un tramo puede cruzar de página: cada parte va en la suya.
fn highlights<'a>(
    spans: impl Iterator<Item = &'a std::ops::Range<usize>>,
    words: &[Word],
    texts: &[PageText],
    color: Rgb,
) -> Vec<Edit> {
    let mut out = Vec::new();
    for span in spans {
        for part in words[span.clone()].chunk_by(|a, b| a.page == b.page && b.index == a.index + 1) {
            let (page, first, last) = (part[0].page, part[0].chars.0, part[part.len() - 1].chars.1);
            let rects = texts[page].rects(first, last);
            if !rects.is_empty() {
                out.push(Edit::Markup { page, kind: Markup::Highlight, rects, color });
            }
        }
    }
    out
}

/// Páginas anterior y nueva que van en cada hoja. Se emparejan por el texto que comparten, para que una página
/// insertada no descoloque las siguientes; lo que solo está en una versión queda frente a una hoja en blanco.
fn paired(changes: &[Change], old: (&[Word], usize), new: (&[Word], usize)) -> Vec<(Option<usize>, Option<usize>)> {
    let mut shared: Vec<HashMap<usize, usize>> = vec![HashMap::new(); new.1];
    let (mut i, mut j) = (0, 0);
    let end = Change { old: old.0.len()..old.0.len(), new: new.0.len()..new.0.len() };
    for change in changes.iter().chain([&end]) {
        // Entre un cambio y el siguiente las palabras son las mismas.
        for (a, b) in old.0[i..change.old.start].iter().zip(&new.0[j..change.new.start]) {
            *shared[b.page].entry(a.page).or_default() += 1;
        }
        (i, j) = (change.old.end, change.new.end);
    }
    let mut out = Vec::new();
    let (mut from_old, mut from_new) = (0, 0);
    let mut gap = |old: std::ops::Range<usize>, new: std::ops::Range<usize>| {
        for k in 0..old.len().max(new.len()) {
            out.push((old.clone().nth(k), new.clone().nth(k)));
        }
    };
    for (page, found) in shared.iter().enumerate() {
        let best = found.iter().max_by_key(|&(&p, &n)| (n, std::cmp::Reverse(p))).map(|(&p, _)| p);
        if let Some(best) = best.filter(|&p| p >= from_old) {
            gap(from_old..best, from_new..page);
            gap(best..best + 1, page..page + 1);
            (from_old, from_new) = (best + 1, page + 1);
        }
    }
    gap(from_old..old.1, from_new..new.1);
    out
}

/// Pone cada pareja de páginas en una hoja.
fn beside(
    library: &Library,
    old: &Document,
    new: &Document,
    pairs: &[(Option<usize>, Option<usize>)],
) -> Result<Document, PdfError> {
    let all = library.create()?;
    for &(a, b) in pairs {
        let size = b.and_then(|b| new.page_size(b)).or_else(|| old.page_size(a?)).unwrap_or((595.0, 842.0));
        for (doc, page) in [(old, a), (new, b)] {
            let at = all.page_count();
            match page {
                Some(page) => all.import(doc, Some(&[page]), at)?,
                None => all.new_page(at, size)?,
            }
        }
    }
    for page in 0..all.page_count() {
        let (name, color) = if page % 2 == 0 { ("Anterior", Rgb(200, 40, 40)) } else { ("Nueva", Rgb(20, 130, 60)) };
        let style = TextStyle { family: Family::Sans, bold: true, italic: false, size: 9.0, color };
        let lines = vec![tr(name).into_owned()];
        all.apply(&Edit::Text { page, at: (0.015, 0.008), lines, style, frame: None })?;
    }
    all.per_sheet(library, 2)
}

/// Verde para lo añadido y nota roja donde falta algo.
fn marks(changes: &[Change], old: &[Word], new: &[Word], texts: &[PageText]) -> Vec<Edit> {
    let mut out = Vec::new();
    for c in changes {
        out.extend(highlights([&c.new].into_iter(), new, texts, ADDED));
        if c.old.is_empty() {
            continue;
        }
        let gone = old[c.old.clone()].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let mut text = format!("{}: {gone}", tr(if c.new.is_empty() { "Se quitó" } else { "Antes decía" }));
        if text.chars().count() > MAX_NOTE {
            text = text.chars().take(MAX_NOTE).chain(['…']).collect();
        }
        // La nota va donde empieza lo nuevo o tras la palabra anterior al hueco.
        let near = new.get(c.new.start).filter(|_| !c.new.is_empty());
        let near = near.or_else(|| c.new.start.checked_sub(1).and_then(|i| new.get(i))).or_else(|| new.first());
        let Some(word) = near else { continue };
        let rects = texts[word.page].rects(word.chars.0, word.chars.1);
        let at = rects.last().copied().unwrap_or(Rect { x0: 0.02, y0: 0.02, x1: 0.02, y1: 0.02 });
        let x = if c.new.is_empty() { at.x1 } else { at.x0 - 0.04 };
        let at = (x.clamp(0.0, 0.95), (at.y0 - 0.02).clamp(0.0, 0.95));
        out.push(Edit::Note { page: word.page, at, text, color: REMOVED });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{TEST_LOCK, test_dll};

    fn split(s: &str) -> Vec<&str> {
        s.split(' ').collect()
    }

    #[test]
    fn finds_the_smallest_changes() {
        let run = |a: &str, b: &str| diff(&split(a), &split(b));
        assert_eq!(run("a b c", "a b c"), []);
        assert_eq!(run("a b c d", "a x c d"), [Change { old: 1..2, new: 1..2 }]);
        assert_eq!(run("a b c", "a b nuevo c"), [Change { old: 2..2, new: 2..3 }]);
        assert_eq!(run("si si no si", "si no si"), [Change { old: 1..2, new: 1..1 }]);
        assert_eq!(run("a b", "x y"), [Change { old: 0..2, new: 0..2 }]);
        // Lo distinto, al quitarlo, deja lo mismo en ambos lados.
        let (a, b) = ("el uno el dos el tres el cuatro", "el dos el uno el tres y el cinco");
        let (a, b) = (split(a), split(b));
        let changes = diff(&a, &b);
        let keep = |w: &[&str], f: &dyn Fn(&Change) -> std::ops::Range<usize>| -> Vec<String> {
            (0..w.len()).filter(|i| !changes.iter().any(|c| f(c).contains(i))).map(|i| w[i].to_owned()).collect()
        };
        assert_eq!(keep(&a, &|c| c.old.clone()), keep(&b, &|c| c.new.clone()));
    }

    #[test]
    fn an_inserted_page_does_not_shift_the_rest() {
        let words = |pages: &[&str]| -> Vec<Word> {
            let all = pages.iter().enumerate().flat_map(|(p, t)| t.split(' ').map(move |w| (p, w)));
            all.enumerate().map(|(index, (page, t))| Word { text: t.into(), page, chars: (0, 0), index }).collect()
        };
        let (old, new) = (words(&["a b c", "d e f"]), words(&["a b c", "x y z", "d e f"]));
        let plain = |w: &[Word]| w.iter().map(|w| w.text.clone()).collect::<Vec<_>>();
        let (a, b) = (plain(&old), plain(&new));
        let changes = diff(&a.iter().map(|s| &**s).collect::<Vec<_>>(), &b.iter().map(|s| &**s).collect::<Vec<_>>());
        // La tercera página nueva no tiene texto, como un escaneo.
        let found = paired(&changes, (&old, 2), (&new, 4));
        assert_eq!(found, [(Some(0), Some(0)), (None, Some(1)), (Some(1), Some(2)), (None, Some(3))]);
    }

    #[test]
    fn marks_differences_in_a_copy() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let doc = library.open(&fixture, None).expect("el PDF es válido");
        let output = std::env::temp_dir().join(format!("rustpdf-comparado-{}.pdf", std::process::id()));
        let run = |doc: &Document, look| {
            let mut job = compare(&library, doc, None, &fixture, output.clone(), look)?;
            loop {
                if let Progress::Done(f) = job()? {
                    return Ok::<_, String>(f);
                }
            }
        };
        assert!(run(&doc, Look::Marks).expect_err("son iguales").contains("mismo texto"));
        let line = |text: &str| {
            let t = doc.text(0).expect("texto");
            doc.line_info(0, t.find(text)[0].0).expect("hay línea")
        };
        let info = line("Línea 3:");
        let text = info.text.replace("ejemplo", "muestra");
        doc.apply(&Edit::ReplaceLine { page: 0, first: info.first, last: info.last, text, font: None, style: None })
            .expect("cambia");
        let done = run(&doc, Look::Marks).expect("compara");
        let marked = library.open(&output, None).expect("se abre");
        let notes = marked.annotations(0).expect("se leen");
        assert!(notes.iter().any(|a| a.contents == "Antes decía: ejemplo"), "{notes:?} {}", done.message);
        assert_eq!(notes.len(), 2);
        drop(marked);
        std::fs::remove_file(&output).expect("se limpia");
        run(&doc, Look::Sides).expect("compara");
        let sides = library.open(&output, None).expect("se abre");
        assert_eq!(sides.page_count(), doc.page_count());
        let (w, h) = sides.page_size(0).expect("tiene página");
        assert!(w > h, "las dos versiones van una junto a otra");
        let text = sides.text(0).expect("texto");
        let left = |t: &str| text.rects(text.find(t)[0].0, text.find(t)[0].1)[0].x0 < 0.5;
        assert!(left("Línea 3: texto de ejemplo") && !left("Línea 3: texto de muestra"));
        let region = sides.region_at(0, 72.0).expect("existe");
        let pixels = sides.render(region, crate::pdfium::Purpose::Print).expect("se dibuja");
        let seen = |left: bool, wanted: &dyn Fn(i32, i32, i32) -> bool| {
            let half = |i: &usize| (i % region.w as usize) * 2 < region.w as usize;
            let part = |p: u32, shift: u32| i32::from((p >> shift) as u8);
            let is_wanted = |&p: &u32| wanted(part(p, 16), part(p, 8), part(p, 0));
            pixels.iter().enumerate().filter(|(i, _)| half(i) == left).filter(|(_, p)| is_wanted(p)).count()
        };
        assert!(seen(true, &|r, g, _| r > 150 && r - g > 80) > 60, "lo quitado se ve en rojo");
        // La marca ciñe la palabra: ni baja a la línea siguiente ni se estira.
        let marked = |&(_, &p): &(usize, &u32)| (p >> 16 & 0xFF) as i32 - (p >> 8 & 0xFF) as i32 > 80;
        let rows: Vec<usize> = pixels.iter().enumerate().filter(marked).map(|(i, _)| i / region.w as usize).collect();
        let rows: Vec<usize> = rows.into_iter().filter(|&y| y > region.h as usize / 20).collect();
        let tall = rows.iter().max().expect("hay marca") - rows.iter().min().expect("hay marca");
        assert!(tall < 14, "la marca mide {tall} puntos de alto");
        assert!(seen(false, &|r, g, _| g > 150 && g - r > 60) > 60, "lo añadido se ve en verde");
        drop(sides);
        std::fs::remove_file(&output).expect("se limpia");
    }
}
