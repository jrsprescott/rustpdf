//! Limpieza de documentos escaneados: páginas en blanco, hojas torcidas o giradas y caras por ordenar.

use std::collections::HashSet;
use std::f64::consts::FRAC_1_SQRT_2;

use lopdf::{Document as Pdf, ObjectId};

use crate::batch::{Held, MIN_CHARS, Tools, load};
use crate::objects::{self, inherited, numbers};
use crate::ocr;
use crate::orders::Outcome;
use crate::pdfium::{Document, Purpose};
use crate::raster::{Gray, coverage, despeckle, edge_ink, skew};

/// Cómo están las caras de un documento escaneado primero por delante y después por detrás.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backs {
    /// Al dar la vuelta al montón, el último reverso sale primero: es lo habitual.
    Reversed,
    SameOrder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clean {
    pub drop_blank: bool,
    pub straighten: bool,
    pub orient: bool,
    pub interleave: Option<Backs>,
}

/// Orden de las páginas al intercalar anversos y reversos. Las caras deben ser pares.
fn interleaved(count: usize, backs: Backs) -> Vec<usize> {
    let half = count / 2;
    (0..half).flat_map(|i| [i, if backs == Backs::Reversed { count - 1 - i } else { half + i }]).collect()
}

/// Qué se vio en una página.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Finding {
    is_blank: bool,
    /// Grados que baja el texto hacia la derecha.
    skew: Option<f64>,
    /// Cuartos de vuelta a la derecha que hay que darle.
    turns: i64,
}

fn inspect(tools: &Tools<'_>, doc: &mut Held<Document>, page: usize, clean: Clean) -> Result<Finding, String> {
    /// Bastan para ver las líneas y se procesan en un instante.
    const DPI: f64 = 100.0;
    /// Porcentaje de tinta por debajo del cual la hoja está vacía. Una firma sola ocupa bastante más.
    const BLANK: f64 = 0.02;
    /// Tinta en los bordes a partir de la cual puede haber un folio, un sello o un número escrito a mano.
    const FOLIO: usize = 40;
    let error = |e: crate::pdfium::PdfError| e.to_string();
    let (gray, chars, has_annots) = doc.with(|d| {
        let region = d.region_at(page, DPI).map_err(error)?;
        let pixels = d.render(region, Purpose::Print).map_err(error)?;
        let gray = Gray::from_bgrx(&pixels, region.w.max(0) as usize, region.h.max(0) as usize);
        let has_annots = !d.annotations(page).map_err(error)?.is_empty();
        Ok::<_, String>((
            gray.ok_or("La página no se puede dibujar.")?,
            d.text(page).map_or(0, |t| t.chars.len()),
            has_annots,
        ))
    })?;
    let mut ink = gray.ink();
    despeckle(&mut ink, gray.w, 4);
    if clean.drop_blank && chars == 0 && !has_annots && coverage(&ink, gray.w) < BLANK && edge_ink(&ink, gray.w) < FOLIO
    {
        return Ok(Finding { is_blank: true, ..Finding::default() });
    }
    let mut finding = Finding::default();
    // Una página con texto propio no salió de un escáner: ya está derecha.
    if chars >= MIN_CHARS || has_annots {
        return Ok(finding);
    }
    if clean.orient {
        finding.turns = turns(tools, doc, page)?;
    }
    if clean.straighten && finding.turns % 2 == 0 {
        /// Menos inclinación no se nota, y girar suaviza la imagen.
        const MIN_SKEW: f64 = 0.3;
        finding.skew = skew(&ink, gray.w).filter(|s| s.abs() >= MIN_SKEW);
    }
    Ok(finding)
}

/// Cuartos de vuelta que necesita la página: se prueba a leerla en cada posición.
fn turns(tools: &Tools<'_>, doc: &mut Held<Document>, page: usize) -> Result<i64, String> {
    const DPI: f64 = 150.0;
    /// Con tantas letras seguras, la página ya está del derecho y no hace falta probar más.
    const ENOUGH: usize = 60;
    let error = |e: crate::pdfium::PdfError| e.to_string();
    let image = doc.with(|d| {
        let region = d.region_at(page, DPI).map_err(error)?;
        let pixels = d.render(region, Purpose::Print).map_err(error)?;
        Ok::<_, String>(Gray::from_bgrx(&pixels, region.w.max(0) as usize, region.h.max(0) as usize))
    })?;
    let mut image = image.ok_or("La página no se puede dibujar.")?;
    let mut scores = [0; 4];
    for (turn, score) in scores.iter_mut().enumerate() {
        tools.check()?;
        if turn > 0 {
            image = image.quarter_turn();
        }
        *score = ocr::certain_letters(tools.ocr, &image)?;
        if turn == 0 && *score >= ENOUGH {
            return Ok(0);
        }
    }
    let best = (0..4).max_by_key(|&i| (scores[i], std::cmp::Reverse(i))).unwrap_or(0);
    // Si no gana con claridad, no se toca: puede ser un plano o una foto.
    Ok(if scores[best] >= 20 && scores[best] > scores[0] * 2 { best as i64 } else { 0 })
}

/// Gira el contenido de una página para dejar horizontales las líneas que bajan `degrees`.
fn straighten(doc: &mut Pdf, page: ObjectId, degrees: f64) -> Result<(), String> {
    let size = inherited(doc, page, b"CropBox").or_else(|| inherited(doc, page, b"MediaBox"));
    let size = size.map(|o| numbers(doc, o)).unwrap_or_default();
    let [x0, y0, x1, y1] = size[..] else { return Err("La página no tiene tamaño.".into()) };
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    // El eje vertical del PDF crece hacia arriba: subir las líneas es girar en sentido positivo.
    let (sin, cos) = degrees.to_radians().sin_cos();
    debug_assert!(cos > FRAC_1_SQRT_2, "solo se corrigen inclinaciones pequeñas");
    let (e, f) = (cx - cx * cos + cy * sin, cy - cx * sin - cy * cos);
    let before = format!("q {cos:.6} {sin:.6} {:.6} {cos:.6} {e:.4} {f:.4} cm\n", -sin);
    objects::wrap_content(doc, page, before)
}

/// Limpia el documento según lo pedido y cuenta qué hizo.
///
/// # Errors
///
/// Si se cancela, no hay nada que mejorar o las caras no se pueden emparejar.
pub fn clean(tools: &Tools<'_>, data: Vec<u8>, clean: Clean) -> Result<Outcome, String> {
    let mut pdf = objects::load(&data)?;
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data, None).map_err(|e| e.to_string()))?;
    let count = doc.with(|d| d.page_count());
    let mut done = Vec::new();
    let mut order: Vec<usize> = (0..count).collect();
    if let Some(backs) = clean.interleave {
        if count < 2 || count % 2 != 0 {
            return Err(format!(
                "El documento tiene {count} páginas: para intercalar, debe haber tantos anversos como reversos."
            ));
        }
        order = interleaved(count, backs);
        done.push("caras intercaladas".to_owned());
    }
    let ids = objects::pages(&pdf);
    if ids.len() != count {
        return Err("La lista de páginas del documento está dañada.".into());
    }
    let (mut blank, mut straight, mut turned) = (HashSet::new(), 0, 0);
    if clean.drop_blank || clean.straighten || clean.orient {
        for (page, id) in ids.iter().enumerate() {
            tools.check()?;
            (tools.report)("Revisando páginas", page, count);
            let found = inspect(tools, &mut doc, page, clean)?;
            if found.is_blank {
                blank.insert(page);
            }
            if found.turns != 0 {
                let now = inherited(&pdf, *id, b"Rotate").and_then(|o| o.as_i64().ok()).unwrap_or(0);
                let dict = pdf.get_dictionary_mut(*id).map_err(|e| e.to_string())?;
                dict.set("Rotate", (now + found.turns * 90).rem_euclid(360));
                turned += 1;
            }
            if let Some(degrees) = found.skew {
                straighten(&mut pdf, *id, degrees)?;
                straight += 1;
            }
        }
    }
    if blank.len() == count {
        return Err("Todas las páginas parecen en blanco; no se quitó ninguna.".into());
    }
    order.retain(|p| !blank.contains(p));
    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    if !blank.is_empty() {
        /// Más números no se leerían en el aviso.
        const SHOWN: usize = 12;
        let mut pages: Vec<usize> = blank.iter().map(|p| p + 1).collect();
        pages.sort_unstable();
        let list = pages.iter().take(SHOWN).map(ToString::to_string).collect::<Vec<_>>().join(", ");
        let more = if pages.len() > SHOWN { "…" } else { "" };
        let text = plural(blank.len(), "página en blanco quitada", "páginas en blanco quitadas");
        done.push(format!("{text} ({list}{more})"));
    }
    if straight > 0 {
        done.push(plural(straight, "página enderezada", "páginas enderezadas"));
    }
    if turned > 0 {
        done.push(plural(turned, "página girada", "páginas giradas"));
    }
    if done.is_empty() {
        return Err("No hizo falta cambiar nada: las páginas ya están derechas y con contenido.".into());
    }
    if order.len() != count || clean.interleave.is_some() {
        let kept: Vec<ObjectId> = order.iter().map(|&p| ids[p]).collect();
        objects::set_pages(&mut pdf, &kept)?;
    }
    Ok(Outcome::Replace(objects::save(&mut pdf)?, format!("Listo: {}", done.join(", "))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Image, TEST_LOCK, test_dll};

    #[test]
    fn pairs_fronts_with_backs() {
        assert_eq!(interleaved(6, Backs::Reversed), [0, 5, 1, 4, 2, 3]);
        assert_eq!(interleaved(6, Backs::SameOrder), [0, 3, 1, 4, 2, 5]);
    }

    /// Hoja escaneada con el texto de prueba, girado `degrees` hacia la derecha.
    fn sheet(library: &crate::pdfium::Library, degrees: f64) -> Image {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let doc = library.open(&root.join("tests/fixtures/basico.pdf"), None).expect("se abre");
        let region = doc.region_at(0, 150.0).expect("hay página");
        let pixels = doc.render(region, Purpose::Print).expect("se dibuja");
        let (w, h) = (region.w as usize, region.h as usize);
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let mut data = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                let (sx, sy) = ((cx + dx * cos + dy * sin).round(), (cy - dx * sin + dy * cos).round());
                let inside = sx >= 0.0 && sy >= 0.0 && sx < w as f64 && sy < h as f64;
                let p = if inside { pixels[sy as usize * w + sx as usize] } else { 0x00FF_FFFF };
                data.extend((p | 0xFF00_0000).to_le_bytes());
            }
        }
        Image::Pixels { data, width: w as u32, height: h as u32 }
    }

    #[test]
    fn cleans_a_scanned_document() {
        let _guard = TEST_LOCK.lock();
        let dll = test_dll();
        let library = crate::pdfium::Library::load(&dll).expect("PDFium carga");
        let (w, h) = (600u32, 850u32);
        // Hoja vacía con una mota de polvo.
        let mut empty: Vec<u8> = [250, 250, 250, 255].repeat((w * h) as usize);
        empty[(w * 400 + 300) as usize * 4] = 0;
        let empty = Image::Pixels { data: empty, width: w, height: h };
        let pages = [sheet(&library, 0.0), empty, sheet(&library, 2.5), sheet(&library, 180.0)];
        let data = library.images_to_pdf(pages).expect("se crea").to_bytes().expect("se guarda");
        let ocr = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/ocr");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let all = Clean { drop_blank: true, straighten: true, orient: true, interleave: None };
        let Outcome::Replace(data, message) = clean(&tools, data, all).expect("se limpia") else { panic!("cambia") };
        assert_eq!(message, "Listo: 1 página en blanco quitada (2), 1 página enderezada, 1 página girada");
        let doc = library.open_bytes(data.clone(), None).expect("se abre");
        assert_eq!(doc.page_count(), 3);
        for page in 0..3 {
            let region = doc.region_at(page, 300.0).expect("hay página");
            let pixels = doc.render(region, Purpose::Print).expect("se dibuja");
            let gray = Gray::from_bgrx(&pixels, region.w as usize, region.h as usize).expect("cuadra");
            let left = skew(&gray.shrunk(3).ink(), gray.w / 3).unwrap_or(0.0);
            assert!(left.abs() < 0.2, "página {page}: {left}");
            let words = ocr::recognize(&ocr, &pixels, gray.w, gray.h).expect("reconoce");
            assert!(words.iter().any(|w| w.text.contains("clínico")), "página {page}");
        }
        // Un reverso vacío pero foliado se conserva, también si el folio ya es parte de la imagen.
        let folio = crate::pdfium::Folio {
            prefix: String::new(),
            first: 7,
            digits: 6,
            place: crate::pdfium::Place::TopRight,
            descending: false,
            in_words: false,
        };
        let vacant = || Image::Pixels { data: [250, 250, 250, 255].repeat((w * h) as usize), width: w, height: h };
        let numbered = library.images_to_pdf([vacant(), vacant()]).expect("se crea");
        numbered.apply(&crate::pdfium::Edit::Folio(folio)).expect("folia");
        let blank = Clean { drop_blank: true, straighten: false, orient: false, interleave: None };
        assert!(clean(&tools, numbered.to_bytes().expect("se guarda"), blank).is_err(), "con folio de texto");
        let shots = [0, 1].map(|p| {
            let region = numbered.region_at(p, 150.0).expect("hay página");
            let pixels = numbered.render(region, Purpose::Print).expect("se dibuja");
            let data = pixels.iter().flat_map(|p| (p | 0xFF00_0000).to_le_bytes()).collect();
            Image::Pixels { data, width: region.w as u32, height: region.h as u32 }
        });
        let scanned = library.images_to_pdf(shots).expect("se crea").to_bytes().expect("se guarda");
        assert!(clean(&tools, scanned, blank).is_err(), "con folio escaneado");
        // La segunda pasada ya no encuentra nada que hacer.
        assert!(clean(&tools, data, all).is_err());
    }
}
