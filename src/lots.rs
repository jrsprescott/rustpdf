//! Lotes escaneados: hojas separadoras con código QR y reparto en archivos con nombre automático.

use std::path::Path;

use qrcodegen::{QrCode, QrCodeEcc};

use crate::batch::{Held, Tools, free_path, load};
use crate::convert::{Finished, write_file};
use crate::details::safe_name;
use crate::pdfium::{Document, Edit, Family, Image, Library, PdfError, Purpose, Rgb, TextStyle};
use crate::raster::Gray;

/// Señal de que un código es de una hoja separadora de RustPDF.
const PREFIX: &str = "RUSTPDF|";
/// Hojas separadoras que se crean como máximo de una vez.
pub const MAX_SHEETS: usize = 200;

/// Qué páginas abren un documento nuevo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    /// Las hojas separadoras, que no se conservan.
    Sheet,
    /// Cualquier página con un código QR, que se conserva.
    AnyCode,
}

/// Crea un PDF con una hoja separadora por nombre.
///
/// # Errors
///
/// Si no hay nombres, son demasiados o no caben en el código.
pub fn sheets(library: &Library, names: &[String]) -> Result<Vec<u8>, String> {
    /// Píxeles por cuadro del código.
    const DOT: usize = 8;
    /// Margen blanco obligatorio alrededor, en cuadros.
    const QUIET: usize = 4;
    if names.is_empty() || names.len() > MAX_SHEETS {
        return Err(format!("Escribe entre 1 y {MAX_SHEETS} nombres, separados por punto y coma."));
    }
    let error = |e: PdfError| e.to_string();
    let doc = library.create().map_err(error)?;
    for (page, name) in names.iter().enumerate() {
        let code = QrCode::encode_text(&format!("{PREFIX}{name}"), QrCodeEcc::High)
            .map_err(|_| format!("El nombre «{name}» es demasiado largo."))?;
        let modules = usize::try_from(code.size()).unwrap_or(0);
        let side = (modules + QUIET * 2) * DOT;
        let mut data = Vec::with_capacity(side * side * 4);
        for y in 0..side {
            for x in 0..side {
                let at = |v: usize| (v / DOT) as i32 - QUIET as i32;
                let v = if code.get_module(at(x), at(y)) { 0 } else { 255 };
                data.extend([v, v, v, 255]);
            }
        }
        doc.apply(&Edit::InsertBlank { at: page }).map_err(error)?;
        let (w, h) = doc.page_size(page).ok_or("No se pudo crear la hoja.")?;
        let half = 0.3f32;
        let tall = half * (w / h) as f32;
        let rect = crate::text::Rect { x0: 0.5 - half, y0: 0.42 - tall, x1: 0.5 + half, y1: 0.42 + tall };
        let image = Image::Pixels { data, width: side as u32, height: side as u32 };
        doc.apply(&Edit::Image { page, rect, image }).map_err(error)?;
        let style = |size, bold| TextStyle { family: Family::Sans, bold, italic: false, size, color: Rgb(0, 0, 0) };
        let title = vec!["HOJA SEPARADORA".to_owned()];
        doc.apply(&Edit::Text { page, at: (0.1, 0.06), lines: title, style: style(22.0, true), frame: None })
            .map_err(error)?;
        let label = if name.is_empty() { "Documento siguiente".to_owned() } else { name.clone() };
        let lines = vec![label, "Coloca esta hoja delante del documento antes de escanear.".to_owned()];
        doc.apply(&Edit::Text { page, at: (0.1, 0.76), lines, style: style(14.0, false), frame: None })
            .map_err(error)?;
    }
    doc.apply(&Edit::Flatten).map_err(error)?;
    doc.to_bytes().map_err(error)
}

/// Lee los códigos QR de una imagen.
fn read_codes(image: &Gray) -> Vec<String> {
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(image.w, image.h, |x, y| image.data[y * image.w + x]);
    image.detect_grids().iter().filter_map(|g| g.decode().ok()).map(|(_, text)| text).collect()
}

fn codes(doc: &mut Held<Document>, page: usize) -> Result<Vec<String>, String> {
    /// Con menos resolución se pierden los códigos pequeños; con más, tarda sin ganar nada.
    const DPI: f64 = 150.0;
    let gray = doc.with(|d| {
        let region = d.region_at(page, DPI).map_err(|e| e.to_string())?;
        let pixels = d.render(region, Purpose::Print).map_err(|e| e.to_string())?;
        Ok::<_, String>(Gray::from_bgrx(&pixels, region.w.max(0) as usize, region.h.max(0) as usize))
    })?;
    let gray = gray.ok_or("La página no se puede dibujar.")?;
    let found = read_codes(&gray);
    // Una hoja mal escaneada se lee mejor con el papel blanqueado.
    Ok(if found.is_empty() && gray.has_dirty_paper() { read_codes(&gray.whitened()) } else { found })
}

/// Datos para nombrar cada archivo.
#[derive(Debug, Clone, Copy)]
pub struct NameParts<'n> {
    pub file: &'n str,
    pub code: &'n str,
    pub number: usize,
    /// Año, mes y día.
    pub date: (u16, u16, u16),
}

/// Rellena una plantilla como `{fecha}_{codigo}_{n}` y la limpia para usarla de nombre.
pub fn fill(template: &str, parts: NameParts<'_>) -> String {
    let (y, m, d) = parts.date;
    // De una sola pasada: lo que traiga el código no se vuelve a interpretar.
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find('}') else {
            rest = tail;
            break;
        };
        match &tail[1..end] {
            "archivo" => out.push_str(parts.file),
            "codigo" | "código" => out.push_str(parts.code),
            "n" => out.push_str(&format!("{:03}", parts.number)),
            "fecha" => out.push_str(&format!("{y:04}-{m:02}-{d:02}")),
            "año" | "anio" => out.push_str(&format!("{y:04}")),
            other => out.push_str(other),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    let flat = out.replace(['/', '\\'], "-");
    let trimmed = flat.trim_matches(|c: char| c == '_' || c == '-' || c.is_whitespace());
    if trimmed.is_empty() { format!("{:03}", parts.number) } else { safe_name(trimmed) }
}

/// Reparte un documento en archivos nuevos dentro de `folder`.
///
/// # Errors
///
/// Si no hay ningún código que separe o no se puede escribir.
pub fn split(
    tools: &Tools<'_>,
    data: Vec<u8>,
    password: Option<&str>,
    (marker, template, source): (Marker, &str, &str),
    folder: &Path,
) -> Result<Finished, String> {
    let error = |e: PdfError| e.to_string();
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data, None).map_err(error))?;
    let count = doc.with(|d| d.page_count());
    // Código que abre cada documento y sus páginas.
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    let mut found = 0;
    for page in 0..count {
        tools.check()?;
        (tools.report)("Buscando códigos", page, count);
        let codes = codes(&mut doc, page)?;
        let sheet = codes.iter().find_map(|c| c.strip_prefix(PREFIX));
        match (marker, sheet, codes.first()) {
            // La hoja separadora no forma parte de ningún documento.
            (_, Some(name), _) => {
                found += 1;
                groups.push((name.to_owned(), Vec::new()));
            }
            (Marker::AnyCode, None, Some(code)) => {
                found += 1;
                groups.push((code.clone(), vec![page]));
            }
            _ => match groups.last_mut() {
                Some((_, pages)) => pages.push(page),
                None => groups.push((String::new(), vec![page])),
            },
        }
    }
    if found == 0 {
        return Err("No se encontró ninguna hoja con código QR. Crea las hojas con «Hojas QR» y ponlas entre los \
                    documentos antes de escanear."
            .into());
    }
    groups.retain(|(_, pages)| !pages.is_empty());
    if groups.is_empty() {
        return Err("El documento solo tiene hojas separadoras.".into());
    }
    let date = crate::log::today();
    let total = groups.len();
    for (i, (code, pages)) in groups.iter().enumerate() {
        tools.check()?;
        (tools.report)("Guardando", i, total);
        let bytes = doc.with(|d| {
            let part = library.create().map_err(error)?;
            part.import(d, Some(pages), 0).map_err(error)?;
            part.to_bytes_unlocked().map_err(error)
        })?;
        let bytes = crate::orders::sealed(bytes, password)?;
        let name = fill(template, NameParts { file: source, code, number: i + 1, date });
        write_file(&free_path(folder, &name, "pdf"), &bytes)?;
    }
    Ok(Finished { message: format!("{total} documentos guardados"), path: folder.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{TEST_LOCK, test_dll};
    use std::fs;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn templates_give_safe_names() {
        let parts = NameParts { file: "lote", code: "Contrato 12/2026", number: 3, date: (2026, 12, 27) };
        assert_eq!(fill("{fecha}_{codigo}_{n}", parts), "2026-12-27_Contrato 12-2026_003");
        assert_eq!(fill("{archivo} {otro", parts), "lote {otro");
        assert_eq!(fill("{codigo}", NameParts { code: "", ..parts }), "003");
        assert_eq!(fill("{codigo}", NameParts { code: "..\\..\\{n}", ..parts }), "..-..-{n}");
    }

    #[test]
    fn splits_a_scanned_batch_by_its_sheets() {
        let _guard = TEST_LOCK.lock();
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let ocr = std::path::PathBuf::new();
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let library = Library::load(&dll).expect("PDFium carga");
        let names = ["Contrato Ñ-1".to_owned(), "Oficio 2".to_owned()];
        let separators = library.open_bytes(sheets(&library, &names).expect("se crean"), None).expect("se abre");
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sample = library.open(&root.join("tests/fixtures/basico.pdf"), None).expect("se abre");
        let doc = library.create().expect("se crea");
        doc.import(&separators, Some(&[0]), 0).expect("se copia");
        doc.import(&sample, Some(&[0, 1]), 1).expect("se copia");
        doc.import(&separators, Some(&[1]), 3).expect("se copia");
        doc.import(&sample, Some(&[0]), 4).expect("se copia");
        let data = doc.to_bytes().expect("se guarda");
        let folder = std::env::temp_dir().join(format!("rustpdf-qr-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        let how = (Marker::Sheet, "{codigo}", "lote");
        let done = split(&tools, data, None, how, &folder).expect("se separa");
        assert_eq!(done.message, "2 documentos guardados");
        let pages = |name: &str| library.open(&folder.join(name), None).expect("existe").page_count();
        assert_eq!((pages("Contrato Ñ-1.pdf"), pages("Oficio 2.pdf")), (2, 1));
        let plain = sample.to_bytes().expect("se guarda");
        assert!(split(&tools, plain, None, how, &folder).is_err(), "sin códigos no se separa nada");
        fs::remove_dir_all(&folder).expect("se limpia");
    }
}
