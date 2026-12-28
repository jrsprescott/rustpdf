//! Tamaño de las páginas: pasar a A4, recortar márgenes y varias por hoja.

use lopdf::{Document as Pdf, Object, ObjectId};

use crate::batch::{Held, Tools, load};
use crate::objects::{self, entry, follow, inherited, numbers};
use crate::orders::Outcome;
use crate::pdfium::{PdfError, Purpose};
use crate::raster::{Gray, despeckle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resize {
    /// Todas las páginas en A4, sin deformarlas.
    A4,
    /// Oculta los márgenes vacíos.
    Trim,
}

const A4: (f64, f64) = (595.28, 841.89);

/// Ajusta todas las páginas.
///
/// # Errors
///
/// Si se cancela o el documento está dañado.
pub fn resize(tools: &Tools<'_>, data: Vec<u8>, how: Resize) -> Result<Outcome, String> {
    let mut pdf = objects::load(&data)?;
    let pages = objects::pages(&pdf);
    let mut changed = 0;
    if how == Resize::A4 {
        for page in &pages {
            tools.check()?;
            changed += usize::from(to_a4(&mut pdf, *page)?);
        }
    } else {
        let library = load(tools)?;
        let mut doc = Held::new(|| library.open_bytes(data, None).map_err(|e| e.to_string()))?;
        if doc.with(|d| d.page_count()) != pages.len() {
            return Err("La lista de páginas del documento está dañada. Prueba antes con «Reparar PDF».".into());
        }
        for (i, page) in pages.iter().enumerate() {
            tools.check()?;
            (tools.report)("Midiendo márgenes", i, pages.len());
            const DPI: f64 = 72.0;
            let gray = doc.with(|d| {
                let error = |e: PdfError| e.to_string();
                let region = d.region_at(i, DPI).map_err(error)?;
                let pixels = d.render(region, Purpose::Print).map_err(error)?;
                Ok::<_, String>(Gray::from_bgrx(&pixels, region.w.max(0) as usize, region.h.max(0) as usize))
            })?;
            let Some(bounds) = gray.as_ref().and_then(content) else { continue };
            changed += usize::from(trim(&mut pdf, *page, bounds)?);
        }
    }
    if changed == 0 {
        return Err("No hizo falta cambiar ninguna página.".into());
    }
    let what = if how == Resize::A4 { "en A4" } else { "recortadas" };
    Ok(Outcome::Replace(objects::save(&mut pdf)?, format!("{changed} páginas {what}")))
}

/// Zona con contenido, de 0 a 1 en la página tal como se ve, con un pequeño respiro.
fn content(gray: &Gray) -> Option<[f64; 4]> {
    /// Margen que se deja, como parte del ancho.
    const AIR: f64 = 0.025;
    let mut ink = gray.ink();
    despeckle(&mut ink, gray.w, 2);
    let rows: Vec<bool> = ink.chunks_exact(gray.w).map(|r| r.contains(&true)).collect();
    let (top, bottom) = (rows.iter().position(|&r| r)?, rows.iter().rposition(|&r| r)?);
    let has = |x: usize| (top..=bottom).any(|y| ink[y * gray.w + x]);
    let (left, right) = ((0..gray.w).find(|&x| has(x))?, (0..gray.w).rfind(|&x| has(x))?);
    let (w, h, air) = (gray.w as f64, gray.h as f64, gray.w as f64 * AIR);
    Some([
        ((left as f64 - air) / w).max(0.0),
        ((top as f64 - air) / h).max(0.0),
        ((right as f64 + 1.0 + air) / w).min(1.0),
        ((bottom as f64 + 1.0 + air) / h).min(1.0),
    ])
}

/// Recuadro visible de una página: izquierda, abajo, derecha y arriba.
fn visible(pdf: &Pdf, page: ObjectId) -> Option<[f64; 4]> {
    let read = |key: &[u8]| {
        let [a, b, c, d] = <[f64; 4]>::try_from(numbers(pdf, inherited(pdf, page, key)?)).ok()?;
        Some([a.min(c), b.min(d), a.max(c), b.max(d)])
    };
    let media = read(b"MediaBox")?;
    let crop = read(b"CropBox").unwrap_or(media);
    let both = [crop[0].max(media[0]), crop[1].max(media[1]), crop[2].min(media[2]), crop[3].min(media[3])];
    Some(if both[2] > both[0] && both[3] > both[1] { both } else { media })
}

fn turns(pdf: &Pdf, page: ObjectId) -> i64 {
    inherited(pdf, page, b"Rotate").and_then(|o| o.as_i64().ok()).unwrap_or(0).rem_euclid(360) / 90
}

fn boxed(values: [f64; 4]) -> Vec<Object> {
    values.iter().map(|&v| Object::Real(v)).collect()
}

fn trim(pdf: &mut Pdf, page: ObjectId, [x0, y0, x1, y1]: [f64; 4]) -> Result<bool, String> {
    /// Quitar menos que esto no se nota.
    const MIN: f64 = 0.02;
    if x0 + y0 + (1.0 - x1) + (1.0 - y1) < MIN {
        return Ok(false);
    }
    let [left, bottom, right, top] = visible(pdf, page).ok_or("Una página no tiene tamaño.")?;
    let (w, h) = (right - left, top - bottom);
    // De lo que se ve a las coordenadas de la página, que puede estar girada.
    let unit = |x: f64, y: f64| match turns(pdf, page) {
        1 => (y, x),
        2 => (1.0 - x, y),
        3 => (1.0 - y, 1.0 - x),
        _ => (x, 1.0 - y),
    };
    let ((ax, ay), (bx, by)) = (unit(x0, y0), unit(x1, y1));
    let crop = [left + ax.min(bx) * w, bottom + ay.min(by) * h, left + ax.max(bx) * w, bottom + ay.max(by) * h];
    pdf.get_dictionary_mut(page).map_err(|e| e.to_string())?.set("CropBox", boxed(crop));
    Ok(true)
}

/// Encaja una página en A4, vertical u horizontal según su forma. Devuelve si hizo falta.
fn to_a4(pdf: &mut Pdf, page: ObjectId) -> Result<bool, String> {
    let error = |e: lopdf::Error| e.to_string();
    let [left, bottom, right, top] = visible(pdf, page).ok_or("Una página no tiene tamaño.")?;
    let (w, h) = (right - left, top - bottom);
    let paper = if w > h { (A4.1, A4.0) } else { A4 };
    if (w - paper.0).abs() < 2.0 && (h - paper.1).abs() < 2.0 {
        return Ok(false);
    }
    let scale = (paper.0 / w).min(paper.1 / h);
    let (dx, dy) = ((paper.0 - w * scale) / 2.0 - left * scale, (paper.1 - h * scale) / 2.0 - bottom * scale);
    // Se recorta a lo que se veía: fuera puede haber marcas de imprenta.
    let before = format!("q {scale:.6} 0 0 {scale:.6} {dx:.4} {dy:.4} cm {left:.4} {bottom:.4} {w:.4} {h:.4} re W n\n");
    objects::wrap_content(pdf, page, before)?;
    let annotations: Vec<ObjectId> = pdf
        .get_dictionary(page)
        .ok()
        .and_then(|p| entry(pdf, p, b"Annots"))
        .and_then(|o| o.as_array().ok())
        .map(|l| l.iter().filter_map(|o| o.as_reference().ok()).collect())
        .unwrap_or_default();
    for id in annotations {
        move_annotation(pdf, id, scale, (dx, dy));
    }
    let dict = pdf.get_dictionary_mut(page).map_err(error)?;
    dict.set("MediaBox", boxed([0.0, 0.0, paper.0, paper.1]));
    for key in [&b"CropBox"[..], b"BleedBox", b"TrimBox", b"ArtBox"] {
        dict.remove(key);
    }
    // Un recorte heredado seguiría mandando: se fija el nuevo.
    dict.set("CropBox", boxed([0.0, 0.0, paper.0, paper.1]));
    Ok(true)
}

/// Mueve los puntos de una anotación igual que el contenido.
fn move_annotation(pdf: &mut Pdf, id: ObjectId, scale: f64, (dx, dy): (f64, f64)) {
    fn shift(pdf: &Pdf, object: &Object, scale: f64, d: (f64, f64)) -> Object {
        let list = follow(pdf, object).and_then(|o| o.as_array().ok()).map(Vec::as_slice).unwrap_or_default();
        let is_nested = list.iter().any(|o| follow(pdf, o).is_some_and(|o| o.as_array().is_ok()));
        let moved = list.iter().enumerate().map(|(i, o)| {
            if is_nested {
                return shift(pdf, o, scale, d);
            }
            let v = follow(pdf, o).and_then(|o| o.as_float().ok()).map_or(0.0, f64::from);
            Object::Real(v * scale + if i % 2 == 0 { d.0 } else { d.1 })
        });
        Object::Array(moved.collect())
    }
    let Ok(dict) = pdf.get_dictionary(id) else { return };
    let keys = [&b"Rect"[..], b"QuadPoints", b"InkList", b"L", b"Vertices", b"CL"];
    let new: Vec<_> = keys.iter().filter_map(|k| Some((*k, shift(pdf, dict.get(k).ok()?, scale, (dx, dy))))).collect();
    if let Ok(dict) = pdf.get_dictionary_mut(id) {
        new.into_iter().for_each(|(k, v)| dict.set(k, v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Edit, Library, TEST_LOCK, test_dll};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a4_and_trim_keep_everything_visible() {
        let _guard = TEST_LOCK.lock();
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let ocr = std::path::PathBuf::new();
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let library = Library::load(&dll).expect("PDFium carga");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let doc = library.open(&root.join("tests/fixtures/basico.pdf"), None).expect("se abre");
        doc.apply(&Edit::RotatePages(vec![1])).expect("gira");
        let original = doc.to_bytes().expect("se guarda");
        // Una página carta, más ancha y baja que A4.
        let mut pdf = objects::load(&original).expect("se interpreta");
        for page in objects::pages(&pdf) {
            pdf.get_dictionary_mut(page).expect("es página").set("MediaBox", boxed([-10.0, 0.0, 850.0, 900.0]));
        }
        let odd = objects::save(&mut pdf).expect("se guarda");
        let texts = |data: &[u8]| {
            let doc = library.open_bytes(data.to_vec(), None).expect("se abre");
            (0..doc.page_count()).map(|p| doc.text(p).expect("texto").slice(0, 5_000)).collect::<Vec<_>>()
        };
        for how in [Resize::A4, Resize::Trim] {
            let Outcome::Replace(data, _) = resize(&tools, odd.clone(), how).expect("se ajusta") else {
                panic!("cambia")
            };
            assert_eq!(texts(&data), texts(&odd), "{how:?}");
            let doc = library.open_bytes(data, None).expect("se abre");
            for (page, (w, h)) in doc.page_sizes().into_iter().enumerate() {
                let (short, long) = (f64::from(w.min(h)), f64::from(w.max(h)));
                if how == Resize::A4 {
                    assert!((short - A4.0).abs() < 1.0 && (long - A4.1).abs() < 1.0, "{w}×{h}");
                } else {
                    assert!(w < 860.0 && h < 860.0, "{w}×{h}");
                }
                // Ninguna letra queda fuera de la hoja.
                let text = doc.text(page).expect("texto");
                for r in text.rects(0, text.chars.len().saturating_sub(1)) {
                    assert!(r.x0 >= -0.01 && r.y0 >= -0.01 && r.x1 <= 1.01 && r.y1 <= 1.01, "{how:?} {page} {r:?}");
                }
            }
        }
    }
}
