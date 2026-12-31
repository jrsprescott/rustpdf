//! Trabajos largos que crean archivos nuevos. Avanzan paso a paso para no bloquear el visor.

use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::ptr;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, metadata::Orientation};

use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

use crate::crypt::{Lock, Rights};
use crate::dossier::JoinedPart;
use crate::i18n::tr;
use crate::office::{self, PageContent, Slide};
use crate::pdfium::{Document, Image, Library, OcrWord, PdfError, Purpose};
use crate::text::{PageText, Rect};
use crate::wide;

/// Extensiones de imagen que se pueden insertar o convertir.
pub const IMAGE_EXTENSIONS: [&str; 8] = ["jpg", "jpeg", "png", "bmp", "gif", "tif", "tiff", "webp"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Export {
    Word,
    Excel,
    PowerPoint,
    Text,
    /// Un JPG por página.
    Images,
    /// Copia que pide esta contraseña para abrirse.
    Protect(Box<Lock>),
    /// Copia sin contraseña.
    Unlock,
    Extract(Vec<usize>),
    /// Un PDF por página.
    Split,
    /// Un PDF por cada rango: primera y última página, contadas desde 1.
    Ranges(Vec<(usize, usize)>),
}

/// Lee rangos como «1-3, 5, 8-»; el último llega al final. Repetir uno no crea dos archivos.
pub fn page_ranges(text: &str, total: usize) -> Result<Vec<(usize, usize)>, &'static str> {
    const UNCLEAR: &str = "Escribe los rangos separados por comas, por ejemplo 1-3, 4-8.";
    let number = |s: &str| s.trim().parse::<usize>().ok().filter(|n| *n > 0).ok_or(UNCLEAR);
    let mut out = Vec::new();
    for part in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        // Al pegar desde Word, el guion puede ser una raya.
        let (first, last) = match part.split_once(['-', '–', '—']) {
            Some((first, last)) if last.trim().is_empty() => (number(first)?, total),
            Some((first, last)) => (number(first)?, number(last)?),
            None => (number(part)?, number(part)?),
        };
        if first.max(last) > total {
            return Err("Hay un rango que pasa de la última página del documento.");
        }
        if first > last {
            return Err("En cada rango, la primera página va antes que la última.");
        }
        if !out.contains(&(first, last)) {
            out.push((first, last));
        }
    }
    if out.is_empty() { Err(UNCLEAR) } else { Ok(out) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub message: String,
    pub path: PathBuf,
}

#[derive(Debug)]
pub enum Progress {
    Working { done: usize, total: usize },
    Done(Finished),
}

/// Cada llamada hace un paso.
pub type Job = Box<dyn FnMut() -> Result<Progress, String>>;

pub fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Archivo numerado junto al elegido: `informe.jpg` → `informe_03.jpg`.
fn numbered(path: &Path, n: usize, total: usize) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let digits = total.to_string().len().max(2);
    path.with_file_name(format!("{stem}_{n:0digits$}.{}", extension(path)))
}

/// Archivo de un rango junto al elegido: `informe.pdf` → `informe_1-3.pdf`.
fn ranged(path: &Path, (first, last): (usize, usize)) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let pages = if first == last { first.to_string() } else { format!("{first}-{last}") };
    path.with_file_name(format!("{stem}_{pages}.{}", extension(path)))
}

/// Escribe en un temporal y lo renombra, para no dejar un archivo a medias.
pub fn write_file(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut name = path.file_name().ok_or("La ruta no es válida.")?.to_owned();
    name.push(".rustpdf-tmp");
    let temp = path.with_file_name(name);
    let write = || {
        let mut file = File::create(&temp)?;
        file.write_all(data)?;
        // Sin esto, un corte de luz tras renombrar podría dejar el archivo vacío.
        file.sync_all()?;
        drop(file);
        replace(&temp, path)
    };
    write().map_err(|e| {
        // El temporal es nuestro; si no llegó a crearse, no hay nada que borrar.
        let _ = fs::remove_file(&temp);
        format!("No se pudo guardar «{}»: {e}", path.display())
    })
}

/// Pone `temp` en el lugar de `path`, conservando los permisos y atributos del original.
fn replace(temp: &Path, path: &Path) -> std::io::Result<()> {
    if path.exists() {
        let (old, new) = (wide(&path.to_string_lossy()), wide(&temp.to_string_lossy()));
        // SAFETY: rutas terminadas en NUL; sin copia del original ni parámetros reservados.
        if unsafe { ReplaceFileW(old.as_ptr(), new.as_ptr(), ptr::null(), 0, ptr::null(), ptr::null()) } != 0 {
            return Ok(());
        }
    }
    // Algunas carpetas de red no admiten el reemplazo con permisos.
    fs::rename(temp, path)
}

/// Lee una imagen con su orientación correcta. Los JPEG derechos se conservan tal cual.
pub fn load_image(path: &Path) -> Result<Image, String> {
    let bad = |e: &dyn std::fmt::Display| format!("No se pudo leer la imagen «{}»: {e}", path.display());
    decode_image(&fs::read(path).map_err(|e| bad(&e))?).map_err(|e| bad(&e))
}

/// Interpreta una imagen que ya está en memoria.
pub fn decode_image(data: &[u8]) -> Result<Image, image::ImageError> {
    let reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    let is_jpeg = reader.format() == Some(ImageFormat::Jpeg);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (width, height) = decoder.dimensions();
    if is_jpeg && orientation == Orientation::NoTransforms {
        drop(decoder);
        return Ok(Image::Jpeg { data: data.to_vec(), width, height });
    }
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    if is_jpeg {
        let (width, height) = (image.width(), image.height());
        let mut out = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92);
        image.to_rgb8().write_with_encoder(encoder)?;
        return Ok(Image::Jpeg { data: out, width, height });
    }
    let mut pixels = image.into_rgba8();
    let (width, height) = pixels.dimensions();
    pixels.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Ok(Image::Pixels { data: pixels.into_raw(), width, height })
}

pub fn render(doc: &Document, page: usize, dpi: f64) -> Result<Image, String> {
    let region = doc.region_at(page, dpi).map_err(|e| e.to_string())?;
    let pixels = doc.render(region, Purpose::Print).map_err(|e| e.to_string())?;
    let data = pixels.iter().flat_map(|p| (p | 0xFF00_0000).to_le_bytes()).collect();
    Ok(Image::Pixels { data, width: region.w as u32, height: region.h as u32 })
}

/// Guarda sin restos: PDFium solo descarta lo borrado o sustituido al releer el archivo.
pub fn clean_bytes(library: &Library, doc: &Document, password: Option<&str>) -> Result<Vec<u8>, PdfError> {
    library.open_bytes(doc.to_bytes()?, password)?.to_bytes()
}

pub fn megabytes(bytes: u64) -> String {
    let size = bytes as f64 / 1_048_576.0;
    let text = if size < 0.1 {
        format!("{} KB", bytes.div_ceil(1024))
    } else if size < 1000.0 {
        format!("{size:.2} MB")
    } else {
        format!("{:.1} GB", size / 1024.0)
    };
    text.replace('.', ",")
}

/// Prepara una exportación sobre una copia, de modo que el documento abierto no cambia.
pub fn export(
    library: &Library,
    doc: &Document,
    password: Option<&str>,
    kind: Export,
    output: PathBuf,
) -> Result<Job, String> {
    let bytes = doc.to_bytes().map_err(|e| e.to_string())?;
    let doc = library.open_bytes(bytes, password).map_err(|e| e.to_string())?;
    let (library, total) = (library.clone(), doc.page_count());
    // El diálogo solo pregunta por el nombre elegido, no por los numerados.
    let taken = match &kind {
        Export::Images | Export::Split => (1..=total).map(|n| numbered(&output, n, total)).find(|p| p.exists()),
        Export::Ranges(ranges) => ranges.iter().map(|r| ranged(&output, *r)).find(|p| p.exists()),
        _ => None,
    };
    if let Some(name) = taken.as_ref().and_then(|p| p.file_name()) {
        return Err(format!("Ya existe «{}». Elige otro nombre u otra carpeta.", name.to_string_lossy()));
    }
    let mut page = 0;
    let (mut contents, mut sheets, mut slides, mut text) = (Vec::new(), Vec::new(), Vec::new(), String::new());
    Ok(Box::new(move || {
        let error = |e: PdfError| e.to_string();
        let done = |message: String| Ok(Progress::Done(Finished { message, path: output.clone() }));
        if let Export::Extract(pages) = &kind {
            let new = library.create().map_err(error)?;
            new.import(&doc, Some(pages), 0).map_err(error)?;
            write_file(&output, &new.to_bytes().map_err(error)?)?;
            return done(format!("Se extrajeron {} páginas", pages.len()));
        }
        if let Export::Ranges(ranges) = &kind {
            let count = ranges.len();
            let Some(&(first, last)) = ranges.get(page) else {
                let path = ranges.first().map_or_else(|| output.clone(), |r| ranged(&output, *r));
                return Ok(Progress::Done(Finished { message: format!("Se crearon {count} archivos"), path }));
            };
            let new = library.create().map_err(error)?;
            new.import(&doc, Some(&(first - 1..last).collect::<Vec<_>>()), 0).map_err(error)?;
            write_file(&ranged(&output, (first, last)), &new.to_bytes().map_err(error)?)?;
            page += 1;
            return Ok(Progress::Working { done: page, total: count });
        }
        if page < total {
            let i = page;
            page += 1;
            match &kind {
                Export::Word => contents.push(PageContent {
                    size: doc.page_size(i).ok_or("La página no existe.")?,
                    spans: doc.spans(i).map_err(error)?,
                    images: office::encode_images(doc.images(i).map_err(error)?),
                }),
                Export::Excel => sheets.push(doc.spans(i).map_err(error)?),
                Export::PowerPoint => {
                    let spans = doc.spans(i).map_err(error)?;
                    doc.hide_text(i).map_err(error)?;
                    let background = render(&doc, i, 150.0)?;
                    let (background, _) = office::encode(&background).ok_or("No se pudo dibujar la página.")?;
                    slides.push(Slide { size: doc.page_size(i).ok_or("La página no existe.")?, background, spans });
                }
                Export::Text => {
                    text.push_str(&doc.text(i).map_err(error)?.slice(0, usize::MAX - 1));
                    text.push_str("\r\n\r\n");
                }
                Export::Images => {
                    let (data, _) = office::encode(&render(&doc, i, 200.0)?).ok_or("No se pudo dibujar la página.")?;
                    write_file(&numbered(&output, i + 1, total), &data)?;
                }
                Export::Split => {
                    let new = library.create().map_err(error)?;
                    new.import(&doc, Some(&[i]), 0).map_err(error)?;
                    write_file(&numbered(&output, i + 1, total), &new.to_bytes().map_err(error)?)?;
                }
                Export::Extract(_) | Export::Ranges(_) | Export::Protect(_) | Export::Unlock => {}
            }
            return Ok(Progress::Working { done: page, total });
        }
        let (data, message) = match &kind {
            Export::Word => (office::docx(&contents, &mut Ok)?, "Documento de Word creado".to_owned()),
            Export::Excel => (office::xlsx(std::mem::take(&mut sheets))?, "Libro de Excel creado".to_owned()),
            Export::PowerPoint => (office::pptx(&slides)?, "Presentación creada".to_owned()),
            Export::Text => (std::mem::take(&mut text).into_bytes(), "Archivo de texto creado".to_owned()),
            Export::Protect(new) => {
                let plain = library.open_bytes(doc.to_bytes_unlocked().map_err(error)?, None).map_err(error)?;
                let data = crate::crypt::protect(&plain.to_bytes().map_err(error)?, new)?;
                // Se comprueba que cada contraseña hace lo suyo, y nada más, antes de escribir nada.
                let opens = |password: &str, rights| {
                    let doc = library.open_bytes(data.clone(), Some(password));
                    doc.is_ok_and(|d| d.page_count() == total && d.rights() == rights)
                };
                let is_free = library.open_bytes(data.clone(), None).is_ok();
                if !opens(&new.owner, Rights::ALL) || !opens(&new.open, new.rights) || is_free != new.open.is_empty() {
                    return Err("No se pudo proteger el documento; no se creó ningún archivo.".into());
                }
                (data, "Copia protegida con contraseña".to_owned())
            }
            Export::Unlock => {
                let plain = library.open_bytes(doc.to_bytes_unlocked().map_err(error)?, None).map_err(error)?;
                (plain.to_bytes().map_err(error)?, "Copia sin contraseña".to_owned())
            }
            Export::Images | Export::Split | Export::Extract(_) | Export::Ranges(_) => {
                let first = numbered(&output, 1, total);
                return Ok(Progress::Done(Finished { message: format!("Se crearon {total} archivos"), path: first }));
            }
        };
        write_file(&output, &data)?;
        done(message)
    }))
}

/// Palabras que no toca ninguna zona censurada.
fn visible_words(text: &PageText, areas: &[Rect]) -> Vec<OcrWord> {
    let touches = |a: &Rect, b: &Rect| a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
    let mut out = Vec::new();
    let mut start = None;
    // Un hueco final cierra la última palabra.
    for i in 0..=text.chars.len() {
        let is_ink = text.chars.get(i).is_some_and(|c| !c.rect.is_empty());
        match (start, is_ink) {
            (None, true) => start = Some(i),
            (Some(first), false) => {
                start = None;
                // Basta un carácter tapado para descartar la palabra entera.
                if text.chars[first..i].iter().any(|c| areas.iter().any(|a| touches(&c.rect, a))) {
                    continue;
                }
                let word = text.slice(first, i - 1);
                if let Some(rect) = text.rects(first, i - 1).into_iter().reduce(Rect::union)
                    && !word.trim().is_empty()
                {
                    out.push(OcrWord { rect, text: word });
                }
            }
            _ => {}
        }
    }
    out
}

/// Censura de verdad: devuelve un documento nuevo sin lo que había bajo las zonas marcadas.
///
/// Cada página marcada se sustituye por su imagen, ya con los recuadros negros, y conserva como
/// texto buscable solo las palabras visibles. El resto se copia a un documento nuevo, así que
/// tampoco pasan metadatos, marcadores, adjuntos ni formularios, que podrían repetir el dato.
pub fn redact(library: &Library, doc: &Document, marks: &[(usize, Rect)]) -> Result<Vec<u8>, PdfError> {
    let count = doc.page_count();
    let is_marked = |p: usize| marks.iter().any(|m| m.0 == p);
    // Una plantilla o un campo de la página censurada puede ser accesible también desde otra página,
    // que al copiarse la arrastraría entera. No hay forma de saberlo: se convierte todo en imagen.
    for page in (0..count).filter(|&p| is_marked(p)) {
        if doc.has_shareable_parts(page)? {
            let new = library.create()?;
            for page in 0..count {
                let areas: Vec<Rect> = marks.iter().filter(|m| m.0 == page).map(|m| m.1).collect();
                redact_page(doc, page, &areas, &new)?;
            }
            return clean_bytes(library, &new, None);
        }
    }
    let build = |as_image: &dyn Fn(usize) -> bool| -> Result<Vec<u8>, PdfError> {
        let new = library.create()?;
        let mut page = 0;
        while page < count {
            if as_image(page) {
                let areas: Vec<Rect> = marks.iter().filter(|m| m.0 == page).map(|m| m.1).collect();
                redact_page(doc, page, &areas, &new)?;
                page += 1;
            } else {
                let run: Vec<usize> = (page..count).take_while(|&p| !as_image(p)).collect();
                page += run.len();
                new.import(doc, Some(&run), new.page_count())?;
            }
        }
        clean_bytes(library, &new, None)
    };
    let data = build(&is_marked)?;
    // Algunos PDF comparten una lista de imágenes entre todas las páginas: al copiar una vendrían
    // también las de la censurada. En ese caso se convierte en imagen el documento completo.
    let (mut hidden, mut shown) = (Vec::new(), Vec::new());
    for p in 0..count {
        if is_marked(p) { &mut hidden } else { &mut shown }.extend(doc.raw_images(p)?);
    }
    let leaks = hidden
        .iter()
        .any(|i| !i.is_empty() && !shown.contains(i) && memchr::memmem::find(&data, &i[..i.len().min(4096)]).is_some());
    if leaks { build(&|_| true) } else { Ok(data) }
}

fn redact_page(doc: &Document, page: usize, areas: &[Rect], new: &Document) -> Result<(), PdfError> {
    const DPI: f64 = 200.0;
    const QUALITY: u8 = 88;
    let bad = || PdfError::Page(page);
    let words = visible_words(&doc.text(page)?, areas);
    let size = doc.page_size(page).ok_or_else(bad)?;
    let region = doc.region_at(page, DPI)?;
    let mut pixels = doc.render(region, Purpose::Print)?;
    let (w, h) = (region.w as usize, region.h as usize);
    // Un margen de un punto cubre los bordes suavizados de las letras.
    let margin = (region.w as f64 / size.0).ceil();
    let bounds = |a: f32, b: f32, full: usize| {
        let start = (f64::from(a) * full as f64 - margin).floor().clamp(0.0, full as f64) as usize;
        let end = (f64::from(b) * full as f64 + margin).ceil().clamp(0.0, full as f64) as usize;
        start..end.max(start)
    };
    for a in areas {
        for y in bounds(a.y0, a.y1, h) {
            pixels[y * w..][bounds(a.x0, a.x1, w)].fill(0);
        }
    }
    let rgb: Vec<u8> = pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    drop(pixels);
    let mut data = Vec::new();
    image::RgbImage::from_raw(region.w as u32, region.h as u32, rgb)
        .ok_or_else(bad)?
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, QUALITY))
        .map_err(|_| bad())?;
    let at = new.page_count();
    new.add_image_page(at, size, &Image::Jpeg { data, width: region.w as u32, height: region.h as u32 })?;
    new.add_ocr(at, &words)
}

/// Archivo temporal propio, que se borra al terminar o al fallar.
#[derive(Debug)]
pub struct Temporary(pub PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Pone un marcador por archivo y, dentro, los que ya traía.
fn outlined(data: &[u8], parts: &[JoinedPart]) -> Result<Vec<u8>, String> {
    // Un solo archivo sin índice no necesita marcador.
    let marks = match parts {
        [(_, _, outline)] if outline.is_empty() => return Ok(data.to_vec()),
        parts => crate::dossier::joined_outline(parts),
    };
    let mut pdf = crate::objects::load(data)?;
    crate::dossier::set_outline(&mut pdf, &marks)?;
    crate::objects::save(&mut pdf)
}

/// Respuesta ante un documento protegido contra la copia.
pub const NO_COPY: &str = "está protegido y no permite copiar su contenido";

/// Une archivos PDF e imágenes en un documento nuevo, en el orden dado.
pub fn combine(library: &Library, inputs: Vec<PathBuf>, output: PathBuf) -> Result<Job, String> {
    let library = library.clone();
    let doc = library.create().map_err(|e| e.to_string())?;
    let mut next = 0;
    let mut parts = Vec::new();
    Ok(Box::new(move || {
        let Some(input) = inputs.get(next) else {
            let data = doc.to_bytes().map_err(|e| e.to_string())?;
            // Los marcadores ayudan, pero si fallan el documento unido vale igual.
            let data = outlined(&data, &parts).unwrap_or_else(|e| {
                crate::log::error("marcadores", &e);
                data
            });
            write_file(&output, &data)?;
            let message = format!("PDF creado con {} páginas", doc.page_count());
            return Ok(Progress::Done(Finished { message, path: output.clone() }));
        };
        let is_image = IMAGE_EXTENSIONS.contains(&extension(input).as_str());
        let part = if is_image { library.images_to_pdf([load_image(input)?]) } else { library.open(input, None) };
        if !is_image && part.as_ref().is_ok_and(|p| !p.rights().can_copy()) {
            let name = input.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!("«{name}» {}", tr(NO_COPY)));
        }
        let start = doc.page_count();
        part.and_then(|p| {
            parts.push((crate::dossier::display_name(input), start, p.outline()));
            doc.import(&p, None, start)
        })
        .map_err(|e| format!("«{}»: {e}", input.file_name().unwrap_or_default().to_string_lossy()))?;
        next += 1;
        Ok(Progress::Working { done: next, total: inputs.len() })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{TEST_LOCK, test_dll};

    fn finish(mut job: Job) -> Finished {
        loop {
            if let Progress::Done(f) = job().expect("el trabajo avanza") {
                return f;
            }
        }
    }

    #[test]
    fn reads_page_ranges() {
        assert_eq!(page_ranges("1-3, 4-8", 8), Ok(vec![(1, 3), (4, 8)]));
        assert_eq!(page_ranges(" 2 – 4 ;6; 7-, 6,", 9), Ok(vec![(2, 4), (6, 6), (7, 9)]));
        for wrong in ["", " , ", "0-2", "a", "1-2-3", "1-3 4-8", "3-1", "-3", "7-9", "9-", "99999999999999999999999"] {
            assert!(page_ranges(wrong, 8).is_err(), "«{wrong}»");
        }
    }

    #[test]
    fn creates_every_kind_of_file() {
        let _guard = TEST_LOCK.lock();
        let dir = std::env::temp_dir().join(format!("rustpdf-prueba-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("se crea la carpeta");
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let doc = library.open(&fixture, None).expect("el PDF es válido");
        let run = |kind, name: &str| finish(export(&library, &doc, None, kind, dir.join(name)).expect("empieza")).path;
        for (kind, name) in [(Export::Word, "a.docx"), (Export::Excel, "a.xlsx"), (Export::PowerPoint, "a.pptx")] {
            assert!(fs::read(run(kind, name)).expect("existe").starts_with(b"PK"), "{name}");
        }
        assert!(fs::read_to_string(run(Export::Text, "a.txt")).expect("existe").contains("Análisis clínico"));
        let count = |path: &Path| library.open(path, None).expect("es un PDF").page_count();
        assert_eq!(count(&run(Export::Extract(vec![2, 0]), "e.pdf")), 2);
        assert_eq!(run(Export::Split, "s.pdf"), dir.join("s_01.pdf"));
        assert_eq!(count(&dir.join("s_03.pdf")), 1);
        assert_eq!(run(Export::Ranges(vec![(1, 2), (3, 3)]), "r.pdf"), dir.join("r_1-2.pdf"));
        assert_eq!((count(&dir.join("r_1-2.pdf")), count(&dir.join("r_3.pdf"))), (2, 1));
        let text = |path: &Path| library.open(path, None).expect("es un PDF").text(0).expect("se lee").slice(0, 200);
        assert_eq!(text(&dir.join("r_3.pdf")), text(&dir.join("s_03.pdf")), "lleva la página pedida");
        let again = export(&library, &doc, None, Export::Ranges(vec![(2, 2), (3, 3)]), dir.join("r.pdf"));
        assert!(again.is_err() && !dir.join("r_2.pdf").exists(), "no se pisa nada");
        let jpg = run(Export::Images, "i.jpg");
        assert!(matches!(load_image(&jpg), Ok(Image::Jpeg { width: 1653, .. })));

        let small = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 40]));
        small.save(dir.join("t.png")).expect("se guarda");
        let Ok(Image::Pixels { data, .. }) = load_image(&dir.join("t.png")) else { panic!("no se leyó el PNG") };
        assert_eq!(data[..4], [30, 20, 10, 40]);
        let inputs = vec![fixture, jpg, dir.join("t.png")];
        let all = finish(combine(&library, inputs, dir.join("todo.pdf")).expect("empieza")).path;
        assert_eq!(count(&all), 5);
        let missing = combine(&library, vec![dir.join("no.pdf")], dir.join("x.pdf")).expect("empieza")();
        assert!(missing.is_err() && !dir.join("x.pdf").exists());
        fs::remove_dir_all(&dir).expect("se limpia la carpeta de la prueba");
    }

    #[test]
    fn redaction_removes_the_content() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let doc = library.open(&fixture, None).expect("el PDF es válido");
        let text = doc.text(0).expect("texto");
        let hit = text.find("Línea 3")[0];
        let area = text.rects(hit.0, hit.1)[0];
        let data = redact(&library, &doc, &[(0, area)]).expect("censura");
        assert!(memchr::memmem::find(&data, b"Author").is_none(), "no debe conservar metadatos");
        let new = library.open_bytes(data, None).expect("se abre");
        assert_eq!(new.page_sizes(), doc.page_sizes());
        assert!(new.outline().is_empty());
        let after = new.text(0).expect("texto");
        assert!(after.find("Línea 3:").is_empty(), "{}", after.slice(0, 9999));
        assert_eq!(after.find("Línea 4").len(), 1, "lo demás se sigue buscando");
        // El campo de la página 1 obliga a convertir todas: el texto sigue, aunque cambien los espacios.
        for page in 1..3 {
            let letters = |d: &Document| -> String {
                let text = d.text(page).expect("texto").slice(0, usize::MAX - 1);
                text.chars().filter(|c| c.is_alphanumeric()).collect()
            };
            assert!(!letters(&doc).is_empty());
            assert_eq!(letters(&new), letters(&doc), "página {page}");
        }
        let region = new.region_at(0, 72.0).expect("existe");
        let pixels = new.render(region, Purpose::Screen).expect("se dibuja");
        let at = |x: f32, y: f32| {
            pixels[(y * region.h as f32) as usize * region.w as usize + (x * region.w as f32) as usize]
        };
        let middle = at((area.x0 + area.x1) / 2.0, (area.y0 + area.y1) / 2.0);
        assert!(middle & 0xFF < 16 && middle >> 16 & 0xFF < 16, "debe verse negro: {middle:08X}");
        // La página original ya no aparece en ninguna parte del archivo.
        assert!(new.images(0).expect("se leen").len() == 1);
    }

    /// Dos páginas con los mismos recursos: la segunda no usa la plantilla censurada, pero la trae.
    #[test]
    fn redaction_does_not_leak_through_shared_resources() {
        const PDF: &str = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
            2 0 obj<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]/MediaBox[0 0 300 300]/Resources 5 0 R>>endobj\n\
            3 0 obj<</Type/Page/Parent 2 0 R/Contents 6 0 R>>endobj\n\
            4 0 obj<</Type/Page/Parent 2 0 R/Contents 7 0 R>>endobj\n\
            5 0 obj<</Font<</F1 9 0 R>>/XObject<</T1 8 0 R>>>>endobj\n\
            6 0 obj<</Length 6>>stream\n/T1 Do\nendstream endobj\n\
            7 0 obj<</Length 41>>stream\nBT /F1 20 Tf 20 200 Td (Publico) Tj ET    \nendstream endobj\n\
            8 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 300 300]/Resources<</Font<</F1 9 0 R>>>>/Length 41>>stream\n\
            BT /F1 20 Tf 20 200 Td (SECRETO) Tj ET    \nendstream endobj\n\
            9 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let doc = library.open_bytes(PDF.as_bytes().to_vec(), None).expect("se reconstruye");
        assert_eq!(doc.text(0).expect("texto").find("SECRETO").len(), 1);
        let all = Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 };
        let new = library.open_bytes(redact(&library, &doc, &[(0, all)]).expect("censura"), None).expect("se abre");
        assert_eq!(new.text(1).expect("texto").find("Publico").len(), 1);
        for page in 0..2 {
            assert!(!new.has_shareable_parts(page).expect("se lee"), "la plantilla sigue en la página {page}");
        }
        // Sin comprimir, el texto de la plantilla se vería en los bytes.
        assert!(memchr::memmem::find(&new.to_bytes().expect("se guarda"), b"SECRETO").is_none());
    }

    #[test]
    fn exporting_never_overwrites_numbered_files() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let doc = library.open(&fixture, None).expect("el PDF es válido");
        let base = std::env::temp_dir().join(format!("rustpdf-existe-{}.pdf", std::process::id()));
        let taken = numbered(&base, 2, 3);
        fs::write(&taken, b"mio").expect("se escribe");
        let result = export(&library, &doc, None, Export::Split, base).err();
        assert!(result.is_some_and(|e| e.contains("Ya existe")));
        fs::remove_file(&taken).expect("se limpia");
    }
}
