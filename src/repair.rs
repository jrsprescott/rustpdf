//! Recuperación de archivos PDF dañados.

use std::path::Path;

use crate::batch::{Tools, load};
use crate::convert::{Finished, decode_image, write_file};
use crate::i18n::tr;
use crate::objects;
use crate::pdfium::{Document, Library, PdfError, background_turn};

/// Copia una a una las páginas que se dejan leer. Devuelve cuántas y cuántas faltan.
fn salvage(library: &Library, source: &Document) -> Result<(Document, usize), PdfError> {
    let new = library.create()?;
    let mut lost = 0;
    for page in 0..source.page_count() {
        let at = new.page_count();
        // Una página que no se puede ni medir tampoco se podría ver.
        if source.region_at(page, 36.0).is_err() || new.import(source, Some(&[page]), at).is_err() {
            lost += 1;
        }
    }
    Ok((new, lost))
}

/// Fotos JPEG completas que haya sueltas en el archivo: en un escaneo son las propias páginas.
fn loose_photos(data: &[u8]) -> Vec<&[u8]> {
    /// Las más pequeñas son miniaturas o iconos.
    const MIN: usize = 10_000;
    const MAX_PHOTOS: usize = 2_000;
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = memchr::memmem::find(&data[at..], b"\xFF\xD8\xFF").map(|i| at + i) {
        let end = memchr::memmem::find(&data[start..], b"endstream").map_or(data.len(), |i| start + i);
        if end - start >= MIN && out.len() < MAX_PHOTOS {
            out.push(&data[start..end]);
        }
        at = end.max(start + 3);
    }
    out
}

/// Intenta recuperar un PDF, de lo mejor a lo último posible.
///
/// # Errors
///
/// Si no queda nada aprovechable.
pub fn repair(tools: &Tools<'_>, input: &Path, output: &Path) -> Result<Finished, String> {
    let error = |e: PdfError| e.to_string();
    let raw = std::fs::read(input).map_err(|e| format!("No se pudo leer el archivo: {e}"))?;
    (tools.report)("Reparando", 0, 0);
    let library = load(tools)?;
    // Algunos correos y descargas añaden basura delante.
    let start = memchr::memmem::find(&raw, b"%PDF-").unwrap_or(0);
    let data = &raw[start..];
    let _turn = background_turn();
    let mut opened = library.open_bytes(data.to_vec(), None);
    if matches!(opened, Err(PdfError::Password)) {
        return Err("El archivo pide contraseña. Ábrelo con ella y usa «Quitar contraseña» antes de repararlo.".into());
    }
    if !opened.as_ref().is_ok_and(|d| d.page_count() > 0)
        && let Ok(rebuilt) = objects::load(data).and_then(|mut d| objects::save(&mut d))
    {
        opened = library.open_bytes(rebuilt, None);
    }
    tools.check()?;
    if let Ok(doc) = opened.as_ref()
        && doc.page_count() > 0
    {
        let (new, lost) = salvage(&library, doc).map_err(error)?;
        let count = new.page_count();
        if count > 0 {
            write_file(output, &new.to_bytes().map_err(error)?)?;
            let mut message = tr(&format!("Se recuperaron {count} páginas")).into_owned();
            if lost > 0 {
                message.push_str(&tr(&format!("; {lost} no se pudieron leer")));
            }
            return Ok(Finished { message, path: output.to_owned() });
        }
    }
    let photos = loose_photos(data).into_iter().filter_map(|p| decode_image(p).ok());
    let doc = library.images_to_pdf(photos).map_err(error)?;
    let count = doc.page_count();
    if count == 0 {
        return Err("El archivo está demasiado dañado: no se encontró ninguna página ni imagen aprovechable.".into());
    }
    write_file(output, &doc.to_bytes().map_err(error)?)?;
    let message = format!("Solo se recuperaron {count} imágenes; revisa si están todas y en orden");
    Ok(Finished { message, path: output.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Image, TEST_LOCK, test_dll};
    use std::fs;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn recovers_what_it_can() {
        let _guard = TEST_LOCK.lock();
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let ocr = std::path::PathBuf::new();
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let library = Library::load(&dll).expect("PDFium carga");
        let folder = std::env::temp_dir().join(format!("rustpdf-rep-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        let (input, output) = (folder.join("roto.pdf"), folder.join("reparado.pdf"));
        let good = fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf")).expect("se lee");
        let pages = library.open_bytes(good.clone(), None).expect("se abre").page_count();
        // Basura delante y final cortado: sin tabla de posiciones.
        let end = memchr::memmem::rfind(&good, b"startxref").expect("tiene tabla");
        let broken = [b"Content-Type: application/pdf\r\n\r\n", &good[..end]].concat();
        fs::write(&input, broken).expect("se escribe");
        let done = repair(&tools, &input, &output).expect("se repara");
        assert_eq!(library.open(&output, None).expect("se abre").page_count(), pages, "{}", done.message);
        // De un escaneo sin estructura quedan las fotos.
        let photo = image::RgbImage::from_fn(900, 1200, |x, y| {
            image::Rgb([(x * 7 % 251) as u8, (y * 13 % 241) as u8, (x * y % 239) as u8])
        });
        let mut jpeg = Vec::new();
        photo.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)).expect("codifica");
        let scan = library.images_to_pdf([Image::Jpeg { data: jpeg, width: 900, height: 1200 }]).expect("se crea");
        let scan = scan.to_bytes().expect("se guarda");
        let photo_at = memchr::memmem::find(&scan, b"\xFF\xD8\xFF").expect("hay foto");
        fs::write(&input, &scan[photo_at - 10..]).expect("se escribe");
        assert!(repair(&tools, &input, &output).expect("se repara").message.contains("1 imágenes"));
        fs::write(&input, "nada").expect("se escribe");
        assert!(repair(&tools, &input, &output).is_err());
        fs::remove_dir_all(&folder).expect("se limpia");
    }
}
