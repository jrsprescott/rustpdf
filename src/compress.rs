//! Reducción del tamaño de un PDF, con niveles y una estimación de cuánto ocupará.
//!
//! Solo se tocan las imágenes y la forma de guardar los objetos: el texto y los trazos quedan
//! idénticos. Una imagen se sustituye únicamente si la nueva versión ocupa menos.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use fax::{Color, VecWriter, decoder, encoder};
use image::{DynamicImage, ImageFormat, ImageReader, imageops::FilterType};
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use crate::objects::{self, MAX_STREAM, dict_entry, entry, follow, inherited, numbers};
use crate::raster::{Gray, despeckle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Nada cambia a la vista.
    Lossless,
    Light,
    Medium,
    Strong,
    /// Las páginas escaneadas pasan a blanco y negro puro.
    BlackAndWhite,
}

/// Niveles en el orden en que se ofrecen, con su nombre y su explicación.
pub const LEVELS: [(Level, &str, &str); 5] = [
    (Level::Lossless, "Sin pérdida", "Idéntico al original"),
    (Level::Light, "Ligera", "200 ppp: para imprimir"),
    (Level::Medium, "Recomendada", "150 ppp: se lee bien en pantalla e impreso"),
    (Level::Strong, "Fuerte", "110 ppp: para enviar; la letra muy pequeña pierde nitidez"),
    (Level::BlackAndWhite, "Blanco y negro", "Texto nítido, pero sellos y fotos pierden el color"),
];

impl Level {
    /// Resolución máxima y calidad JPEG.
    fn limits(self) -> Option<(f64, f32)> {
        match self {
            Self::Lossless => None,
            Self::Light => Some((200.0, 82.0)),
            Self::Medium | Self::BlackAndWhite => Some((150.0, 70.0)),
            Self::Strong => Some((110.0, 55.0)),
        }
    }
}

/// Dónde se ve una imagen en su aparición más grande.
#[derive(Debug, Clone, Copy, Default)]
struct Usage {
    /// Ancho en puntos; 0 si no se encontró.
    width: f64,
    /// Parte de la página que ocupa, de 0 a 1.
    share: f64,
}

type Matrix = [f64; 6];

/// Aplica primero `a` y después `b`.
fn multiply(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn matrix(values: &[f64]) -> Option<Matrix> {
    values.try_into().ok()
}

/// Imágenes encontradas y lo que queda por leer.
struct Found<'w> {
    usages: HashMap<ObjectId, Usage>,
    /// Bytes que aún se pueden recorrer: un archivo malicioso puede repetir un bloque sin fin.
    budget: usize,
    /// Bloques pequeños ya interpretados, con su tamaño: se repiten mucho (logotipos, membretes).
    blocks: HashMap<ObjectId, Block>,
    watch: Watch<'w>,
}

type Block = (Rc<[Operation]>, usize);

fn decoded(content: &[u8]) -> Rc<[Operation]> {
    Content::decode(content).map_or_else(|_| Rc::from([]), |c| c.operations.into())
}

/// Interpreta un bloque, o lo recuerda.
fn block(found: &mut Found<'_>, id: ObjectId, stream: &Stream) -> Option<Block> {
    const MAX_KEPT: usize = 64 << 10;
    if let Some(known) = found.blocks.get(&id) {
        return Some(known.clone());
    }
    let data = stream.get_plain_content_with_limit(MAX_STREAM).ok()?;
    if found.budget < data.len() {
        found.budget = 0;
        return None;
    }
    let new = (decoded(&data), data.len());
    if data.len() <= MAX_KEPT {
        found.blocks.insert(id, new.clone());
    }
    Some(new)
}

/// Recorre un contenido y anota el tamaño con que se dibuja cada imagen.
fn trace(
    doc: &Document,
    (operations, size): Block,
    resources: &Dictionary,
    base: Matrix,
    area: f64,
    depth: usize,
    found: &mut Found<'_>,
) {
    /// Bloques anidados que se siguen; más allá, el archivo se contiene a sí mismo.
    const MAX_DEPTH: usize = 6;
    /// Coste de cada bloque, aunque esté casi vacío.
    const STEP: usize = 1000;
    let cost = size + STEP;
    if found.budget < cost || !(found.watch)(0, 0) {
        found.budget = 0;
        return;
    }
    found.budget -= cost;
    let objects = dict_entry(doc, resources, b"XObject");
    let (mut now, mut stack) = (base, Vec::new());
    for op in &*operations {
        match op.operator.as_str() {
            "q" => stack.push(now),
            "Q" => now = stack.pop().unwrap_or(base),
            "cm" => {
                let values: Vec<f64> = op.operands.iter().filter_map(|o| o.as_float().ok().map(f64::from)).collect();
                if let Some(m) = matrix(&values) {
                    now = multiply(m, now);
                }
            }
            "Do" => {
                let name = op.operands.first().and_then(|o| o.as_name().ok());
                let Some(object) = name.and_then(|n| objects?.get(n).ok()) else { continue };
                let (Ok(id), Some(Ok(stream))) = (object.as_reference(), follow(doc, object).map(Object::as_stream))
                else {
                    continue;
                };
                if stream.dict.has_type(b"Form")
                    || stream.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Form")
                {
                    if depth >= MAX_DEPTH || found.budget == 0 {
                        continue;
                    }
                    let inner = entry(doc, &stream.dict, b"Matrix").and_then(|o| matrix(&numbers(doc, o)));
                    let inner = inner.map_or(now, |m| multiply(m, now));
                    let own = dict_entry(doc, &stream.dict, b"Resources").unwrap_or(resources);
                    if let Some(inside) = block(found, id, stream) {
                        trace(doc, inside, own, inner, area, depth + 1, found);
                    }
                } else {
                    let (width, height) = (now[0].hypot(now[1]), now[2].hypot(now[3]));
                    let usage = found.usages.entry(id).or_default();
                    if width > usage.width {
                        *usage = Usage { width, share: width * height / area };
                    }
                }
            }
            _ => {}
        }
    }
}

/// Las que no se lleguen a encontrar conservan su resolución.
fn usages(doc: &Document, watch: Watch<'_>) -> HashMap<ObjectId, Usage> {
    let mut found = Found { usages: HashMap::new(), budget: MAX_STREAM, blocks: HashMap::new(), watch };
    let empty = Dictionary::new();
    for page in objects::pages(doc) {
        let Ok(content) = doc.get_page_content_with_limit(page, MAX_STREAM) else { continue };
        let resources = inherited(doc, page, b"Resources").and_then(|o| o.as_dict().ok()).unwrap_or(&empty);
        let size = inherited(doc, page, b"MediaBox").map(|o| numbers(doc, o)).unwrap_or_default();
        let area = if let [x0, y0, x1, y1] = size[..] { ((x1 - x0) * (y1 - y0)).abs().max(1.0) } else { 595.0 * 842.0 };
        let content = (decoded(&content), content.len());
        trace(doc, content, resources, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], area, 0, &mut found);
    }
    found.usages
}

/// Imagen ya descodificada.
enum Pixels {
    /// Un bit por píxel, con `true` donde la muestra vale 1.
    Bits {
        w: usize,
        h: usize,
        data: Vec<bool>,
    },
    Tones(DynamicImage),
}

/// Canales de un espacio de color sencillo.
fn channels(doc: &Document, space: &Object) -> Option<usize> {
    if let Ok(name) = space.as_name() {
        return match name {
            b"DeviceGray" | b"G" | b"CalGray" => Some(1),
            b"DeviceRGB" | b"RGB" | b"CalRGB" => Some(3),
            _ => None,
        };
    }
    let list = space.as_array().ok()?;
    match list.first()?.as_name().ok()? {
        b"ICCBased" => {
            let n = entry(doc, &follow(doc, list.get(1)?)?.as_stream().ok()?.dict, b"N")?.as_i64().ok()?;
            usize::try_from(n).ok().filter(|n| matches!(n, 1 | 3))
        }
        b"CalGray" => Some(1),
        b"CalRGB" => Some(3),
        _ => None,
    }
}

/// Lado mayor que admiten los formatos de salida.
const MAX_SIDE: usize = 65_000;
/// Un A3 a 600 ppp tiene 70 millones de puntos; mucho más agotaría la memoria.
const MAX_PIXELS: usize = 120_000_000;

/// Descodifica las imágenes habituales. Las raras (CMYK, JPEG 2000, colores planos…) se dejan como están.
fn decode(doc: &Document, stream: &Stream) -> Option<Pixels> {
    let dict = &stream.dict;
    let size = |key: &[u8]| entry(doc, dict, key)?.as_i64().ok().and_then(|n| usize::try_from(n).ok());
    let (w, h) = (size(b"Width").filter(|&n| n > 0)?, size(b"Height").filter(|&n| n > 0)?);
    if w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
        return None;
    }
    let is_mask = entry(doc, dict, b"ImageMask").and_then(|o| o.as_bool().ok()).unwrap_or(false);
    // Un color transparente o unos valores invertidos no sobreviven a la recodificación.
    let has_color_key = entry(doc, dict, b"Mask").is_some_and(|o| o.as_array().is_ok());
    if has_color_key || !is_mask && dict.has(b"Decode") {
        return None;
    }
    let filters = stream.filters().unwrap_or_default();
    let space = entry(doc, dict, b"ColorSpace");
    if filters == [b"DCTDecode"] {
        channels(doc, space?)?;
        let image = ImageReader::with_format(Cursor::new(&stream.content), ImageFormat::Jpeg).decode().ok()?;
        return matches!(image, DynamicImage::ImageLuma8(_) | DynamicImage::ImageRgb8(_))
            .then_some(Pixels::Tones(image));
    }
    if !filters.iter().all(|f| matches!(*f, b"FlateDecode" | b"LZWDecode")) {
        return None;
    }
    let data = stream.get_plain_content_with_limit(MAX_STREAM).ok()?;
    let bits = if is_mask { 1 } else { size(b"BitsPerComponent")? };
    if bits == 1 {
        // Solo grises o máscaras: con paleta, el 0 podría no ser negro.
        if !is_mask && channels(doc, space?)? != 1 {
            return None;
        }
        let row = w.div_ceil(8);
        let rows = data.get(..row.checked_mul(h)?)?.chunks_exact(row);
        let data = rows.flat_map(|r| (0..w).map(move |x| r[x / 8] >> (7 - x % 8) & 1 == 1)).collect();
        return Some(Pixels::Bits { w, h, data });
    }
    if bits != 8 {
        return None;
    }
    let (iw, ih) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    let area = w.checked_mul(h)?;
    if let Some(n) = channels(doc, space?) {
        let data = data.get(..area.checked_mul(n)?)?.to_vec();
        return Some(Pixels::Tones(if n == 1 {
            image::GrayImage::from_raw(iw, ih, data)?.into()
        } else {
            image::RgbImage::from_raw(iw, ih, data)?.into()
        }));
    }
    // Paleta de colores.
    let list = space?.as_array().ok()?;
    if !matches!(list.first()?.as_name().ok()?, b"Indexed" | b"I") || channels(doc, follow(doc, list.get(1)?)?)? != 3 {
        return None;
    }
    let table = match follow(doc, list.get(3)?)? {
        Object::String(s, _) => s.clone(),
        Object::Stream(s) => s.get_plain_content_with_limit(MAX_STREAM).ok()?,
        _ => return None,
    };
    let mut rgb = Vec::with_capacity(area.checked_mul(3)?);
    for &i in data.get(..area)? {
        rgb.extend_from_slice(table.get(usize::from(i) * 3..usize::from(i) * 3 + 3).unwrap_or(&[0; 3]));
    }
    Some(Pixels::Tones(image::RgbImage::from_raw(iw, ih, rgb)?.into()))
}

/// Comprime puntos blancos y negros con CCITT G4, sin pérdida. `None` si no se pudo o no se recupera igual.
///
/// `is_black` indica los puntos que se escriben como negros en el formato.
fn fax(is_black: &[bool], w: usize) -> Option<Vec<u8>> {
    let width = u16::try_from(w).ok()?;
    let height = u16::try_from(is_black.len() / w).ok()?;
    let mut encoder = encoder::Encoder::new(VecWriter::new());
    for row in is_black.chunks_exact(w) {
        let row = row.iter().map(|&b| if b { Color::Black } else { Color::White });
        encoder.encode_line(row, width).ok()?;
    }
    let data = encoder.finish().ok()?.finish();
    // Se descodifica y compara: en un documento oficial no puede cambiar ni un punto.
    let (mut rows, mut same) = (0, true);
    decoder::decode_g4(data.iter().copied(), width, Some(height), |line| {
        let expected = &is_black[rows * w..(rows + 1) * w];
        rows += 1;
        same &= decoder::pels(line, width).map(|c| c == Color::Black).eq(expected.iter().copied());
    })?;
    (same && rows == usize::from(height)).then_some(data)
}

fn fax_params(w: usize, h: usize) -> Dictionary {
    dictionary! { "K" => -1, "Columns" => w as i64, "Rows" => h as i64 }
}

/// Codifica con mozjpeg, que a igual calidad ocupa menos que un JPEG corriente.
fn jpeg(image: &DynamicImage, quality: f32) -> Option<Vec<u8>> {
    /// Por encima de esta calidad se conserva todo el detalle del color.
    const FULL_COLOR: f32 = 80.0;
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 || w > 65_000 || h > 65_000 {
        return None;
    }
    let (space, data) = match image {
        DynamicImage::ImageLuma8(i) => (mozjpeg::ColorSpace::JCS_GRAYSCALE, i.as_raw()),
        DynamicImage::ImageRgb8(i) => (mozjpeg::ColorSpace::JCS_RGB, i.as_raw()),
        _ => return None,
    };
    let mut c = mozjpeg::Compress::new(space);
    c.set_size(w as usize, h as usize);
    c.set_quality(quality);
    if quality >= FULL_COLOR && space == mozjpeg::ColorSpace::JCS_RGB {
        c.set_chroma_sampling_pixel_sizes((1, 1), (1, 1));
    }
    let mut c = c.start_compress(Vec::new()).ok()?;
    c.write_scanlines(data).ok()?;
    c.finish().ok()
}

/// Versión más ligera de una imagen, o `None` si no compensa cambiarla.
fn shrink(doc: &Document, stream: &Stream, usage: Usage, level: Level) -> Option<Stream> {
    /// Un ahorro menor no justifica perder calidad.
    const WORTH: usize = 90;
    /// Desde esta parte de la página, la imagen es la hoja escaneada y no un logotipo.
    const SHEET: f64 = 0.5;
    let before = stream.content.len();
    let mut dict = stream.dict.clone();
    match decode(doc, stream)? {
        Pixels::Bits { w, h, data } => {
            // En grises el 1 es blanco; en una máscara el 1 no se pinta. En ambos casos el 0 es el negro del formato.
            let black: Vec<bool> = data.iter().map(|&one| !one).collect();
            let data = fax(&black, w)?;
            dict.set("Filter", "CCITTFaxDecode");
            dict.set("DecodeParms", fax_params(w, h));
            (data.len() < before).then(|| Stream::new(dict, data))
        }
        Pixels::Tones(image) => {
            let (max_dpi, quality) = level.limits()?;
            let dpi = if usage.width > 0.0 { f64::from(image.width()) * 72.0 / usage.width } else { 0.0 };
            if level == Level::BlackAndWhite && usage.share >= SHEET && !dict.has(b"SMask") {
                return black_and_white(&image, dpi, dict).filter(|s| s.content.len() < before);
            }
            let image = if dpi > max_dpi * 1.1 {
                let size = |n: u32| ((f64::from(n) * max_dpi / dpi).round() as u32).max(1);
                image.resize_exact(size(image.width()), size(image.height()), FilterType::CatmullRom)
            } else {
                image
            };
            let data = jpeg(&image, quality)?;
            if data.len() * 100 >= before * WORTH {
                return None;
            }
            let was_indexed = entry(doc, &dict, b"ColorSpace").is_some_and(|s| channels(doc, s).is_none());
            if was_indexed {
                dict.set("ColorSpace", "DeviceRGB");
            }
            dict.set("Width", i64::from(image.width()));
            dict.set("Height", i64::from(image.height()));
            dict.set("BitsPerComponent", 8);
            dict.set("Filter", "DCTDecode");
            dict.remove(b"DecodeParms");
            Some(Stream::new(dict, data))
        }
    }
}

/// Pasa una hoja escaneada a blanco y negro, limpiando el fondo.
fn black_and_white(image: &DynamicImage, dpi: f64, mut dict: Dictionary) -> Option<Stream> {
    /// Con menos resolución las letras saldrían dentadas: se amplía antes de decidir cada punto.
    const MIN_DPI: f64 = 200.0;
    const MAX_DPI: f64 = 300.0;
    let gray = image.to_luma8();
    let scale = if dpi <= 0.0 { 1.0 } else { dpi.clamp(MIN_DPI, MAX_DPI) / dpi };
    let gray = if (scale - 1.0).abs() > 0.05 {
        let size = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
        // Una imagen diminuta estirada a un tamaño absurdo.
        if size(gray.width()) as usize > MAX_SIDE
            || size(gray.height()) as usize > MAX_SIDE
            || size(gray.width()) as usize * size(gray.height()) as usize > MAX_PIXELS
        {
            return None;
        }
        image::imageops::resize(&gray, size(gray.width()), size(gray.height()), FilterType::CatmullRom)
    } else {
        gray
    };
    let (w, h) = (gray.width() as usize, gray.height() as usize);
    let mut ink = Gray::new(w, h, gray.into_raw())?.ink();
    despeckle(&mut ink, w, 3);
    let data = fax(&ink, w)?;
    dict.set("Width", w as i64);
    dict.set("Height", h as i64);
    dict.set("BitsPerComponent", 1);
    dict.set("ColorSpace", "DeviceGray");
    dict.set("Filter", "CCITTFaxDecode");
    dict.set("DecodeParms", fax_params(w, h));
    dict.remove(b"Intent");
    Some(Stream::new(dict, data))
}

fn is_image(object: &Object) -> bool {
    object.as_stream().is_ok_and(|s| s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image"))
}

/// Une las imágenes, fuentes y perfiles de color repetidos.
fn merge_duplicates(doc: &mut Document) {
    let mut seen: HashMap<u64, Vec<ObjectId>> = HashMap::new();
    let mut map = HashMap::new();
    for (&id, object) in &doc.objects {
        let Ok(stream) = object.as_stream() else { continue };
        if !is_image(object) && !stream.dict.has(b"Length1") && !stream.dict.has(b"N") {
            continue;
        }
        let mut hasher = DefaultHasher::new();
        stream.content.hash(&mut hasher);
        let same = seen.entry(hasher.finish()).or_default();
        let equal = same.iter().find(|other| {
            doc.get_object(**other)
                .and_then(Object::as_stream)
                .is_ok_and(|o| o.dict == stream.dict && o.content == stream.content)
        });
        match equal {
            Some(&other) => {
                map.insert(id, other);
            }
            None => same.push(id),
        }
    }
    objects::redirect(doc, &map);
}

/// Informa del avance y dice si hay que seguir.
pub type Watch<'w> = &'w (dyn Fn(usize, usize) -> bool + Sync);

/// Procesa las imágenes dadas repartiéndolas entre varios núcleos, dejando otros libres para el resto del equipo.
fn shrink_all(
    doc: &Document,
    images: &[(ObjectId, Usage)],
    level: Level,
    watch: Watch<'_>,
) -> Result<Vec<(ObjectId, Option<Stream>)>, String> {
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let work = || {
        let mut out = Vec::new();
        while let Some(&(id, usage)) = images.get(next.fetch_add(1, Ordering::Relaxed)) {
            if !watch(done.load(Ordering::Relaxed), images.len()) {
                return Err("Trabajo cancelado.".to_owned());
            }
            let stream = doc.get_object(id).and_then(Object::as_stream).ok();
            out.push((id, stream.and_then(|s| shrink(doc, s, usage, level))));
            done.fetch_add(1, Ordering::Relaxed);
        }
        Ok(out)
    };
    let parts = thread::scope(|scope| {
        let threads: Vec<_> = (0..crate::ocr::parallel().min(images.len())).map(|_| scope.spawn(work)).collect();
        threads.into_iter().map(|t| t.join().expect("la compresión no falla con pánico")).collect::<Vec<_>>()
    });
    parts.into_iter().collect::<Result<Vec<_>, _>>().map(|p| p.into_iter().flatten().collect())
}

/// Imágenes del documento, sin las que solo marcan la transparencia de otra.
fn images(doc: &Document, watch: Watch<'_>) -> Vec<(ObjectId, Usage)> {
    let usages = usages(doc, watch);
    let masks: Vec<ObjectId> = doc
        .objects
        .values()
        .filter(|o| is_image(o))
        .filter_map(|o| o.as_stream().ok()?.dict.get(b"SMask").ok()?.as_reference().ok())
        .collect();
    doc.objects
        .iter()
        .filter(|(id, o)| is_image(o) && !masks.contains(id))
        .map(|(id, _)| (*id, usages.get(id).copied().unwrap_or_default()))
        .collect()
}

/// Comprime un PDF sin contraseña. Si no se consigue reducir, devuelve los mismos datos.
///
/// # Errors
///
/// Si el archivo no se puede interpretar o `watch` pide parar.
pub fn compress(data: Vec<u8>, level: Level, watch: Watch<'_>) -> Result<Vec<u8>, String> {
    let mut doc = objects::load(&data)?;
    doc.compress();
    let images = images(&doc, watch);
    for (id, stream) in shrink_all(&doc, &images, level, watch)? {
        if let Some(stream) = stream {
            doc.objects.insert(id, stream.into());
        }
    }
    merge_duplicates(&mut doc);
    doc.prune_objects();
    let out = objects::save(&mut doc)?;
    Ok(if out.len() < data.len() { out } else { data })
}

/// Tamaño aproximado que tendría el archivo con cada nivel, en el orden de [`LEVELS`].
///
/// Comprime de verdad unas cuantas imágenes repartidas por el documento y supone que las demás
/// ahorran en la misma proporción.
///
/// # Errors
///
/// Los mismos que [`compress`].
pub fn estimate(data: &[u8], watch: Watch<'_>) -> Result<[u64; LEVELS.len()], String> {
    /// Imágenes que se prueban en cada nivel.
    const SAMPLE: usize = 8;
    let mut doc = objects::load(data)?;
    doc.compress();
    merge_duplicates(&mut doc);
    doc.prune_objects();
    let mut images = images(&doc, watch);
    let size = |doc: &Document, id| doc.get_object(id).and_then(Object::as_stream).map_or(0, |s| s.content.len());
    // De mayor a menor: las grandes deciden el resultado y se prueban casi todas.
    images.sort_by_key(|&(id, _)| std::cmp::Reverse(size(&doc, id)));
    let total: usize = images.iter().map(|&(id, _)| size(&doc, id)).sum();
    let sample: Vec<_> = if images.len() <= SAMPLE {
        images
    } else {
        (0..SAMPLE).map(|i| images[i * (images.len() - 1) / (SAMPLE - 1)]).collect()
    };
    let before: usize = sample.iter().map(|&(id, _)| size(&doc, id)).sum();
    let mut kept = [0u64; LEVELS.len()];
    for (i, (level, ..)) in LEVELS.iter().enumerate() {
        let step = |done: usize, of: usize| watch(i * of + done, of * LEVELS.len());
        let after: usize = shrink_all(&doc, &sample, *level, &step)?
            .iter()
            .map(|(id, new)| new.as_ref().map_or_else(|| size(&doc, *id), |s| s.content.len()))
            .sum();
        kept[i] = (after as f64 / before.max(1) as f64 * total as f64) as u64;
    }
    // Lo demás (texto, fuentes, estructura) se mide guardándolo de verdad.
    let rest = objects::save(&mut doc)?.len().saturating_sub(total) as u64;
    Ok(kept.map(|k| (k + rest).min(data.len() as u64)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Image, Library, Purpose, TEST_LOCK, test_dll};
    use std::path::Path;

    /// Página de texto convertida en foto, como la deja un escáner en color.
    fn scanned(library: &Library, dpi: f64) -> Vec<u8> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let doc = library.open(&root.join("tests/fixtures/basico.pdf"), None).expect("se abre");
        let region = doc.region_at(0, dpi).expect("hay página");
        let pixels = doc.render(region, Purpose::Print).expect("se dibuja");
        let mut rgb = Vec::new();
        for (i, p) in pixels.iter().enumerate() {
            // Grano leve y papel amarillento.
            let noise = (i as u32).wrapping_mul(2_654_435_761) >> 29;
            let [b, g, r, _] = p.to_le_bytes();
            rgb.extend([r.saturating_sub(8 + noise as u8), g.saturating_sub(12 + noise as u8), b.saturating_sub(30)]);
        }
        let image = image::RgbImage::from_raw(region.w as u32, region.h as u32, rgb).expect("cuadra");
        let mut data = Vec::new();
        image
            .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 95))
            .expect("se codifica");
        let image = Image::Jpeg { data, width: region.w as u32, height: region.h as u32 };
        library.images_to_pdf([image]).expect("se crea").to_bytes().expect("se guarda")
    }

    #[test]
    fn every_level_stays_readable_and_the_estimate_is_close() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("PDFium carga");
        let original = scanned(&library, 300.0);
        let guess = estimate(&original, &|_, _| true).expect("se estima");
        let ocr = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/ocr");
        let mut sizes = Vec::new();
        for ((level, name, _), guess) in LEVELS.iter().zip(guess) {
            let data = compress(original.clone(), *level, &|_, _| true).expect("se comprime");
            assert!(guess.abs_diff(data.len() as u64) * 10 < original.len() as u64, "{name}: {guess} ≠ {}", data.len());
            sizes.push(data.len());
            let doc = library.open_bytes(data, None).expect("se abre");
            let region = doc.region_at(0, crate::ocr::DPI).expect("hay página");
            let pixels = doc.render(region, Purpose::Print).expect("se dibuja");
            let words = crate::ocr::recognize(&ocr, &pixels, region.w as usize, region.h as usize).expect("reconoce");
            let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            assert!(text.contains("clínico"), "{name}: {text}");
        }
        eprintln!("{} → {sizes:?}, estimado {guess:?}", original.len());
        assert!(sizes[1] > sizes[2] && sizes[2] > sizes[3], "{sizes:?}");
        assert!(sizes[2] * 3 < original.len() && sizes[4] * 3 < original.len(), "{sizes:?}");
    }

    #[test]
    fn fax_keeps_every_dot() {
        let mut seed = 7u32;
        for (w, density) in [(1usize, 2), (7, 2), (64, 5), (2550, 40), (333, 1)] {
            let dots: Vec<bool> = (0..w * 60)
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    (seed >> 16).is_multiple_of(density)
                })
                .collect();
            assert!(fax(&dots, w).is_some(), "ancho {w}, uno de cada {density}");
        }
    }

    /// Guarda una imagen de un bit sin comprimir y comprueba que se ve igual tras reducirla.
    #[test]
    fn lossless_level_does_not_change_a_single_pixel() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("PDFium carga");
        let mut doc = objects::load(&scanned(&library, 100.0)).expect("se interpreta");
        let id = *doc.objects.iter().find(|(_, o)| is_image(o)).expect("hay imagen").0;
        let (w, h) = (800usize, 1100usize);
        let bits: Vec<u8> = (0..w / 8 * h).map(|i| if i / 1000 % 3 == 0 { 0xF0 } else { 0xFF }).collect();
        for mask in [false, true] {
            let mut dict = dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64, "BitsPerComponent" => 1,
            };
            if mask {
                dict.set("ImageMask", true);
                dict.set("Decode", vec![1.into(), 0.into()]);
            } else {
                dict.set("ColorSpace", "DeviceGray");
            }
            doc.objects.insert(id, Stream::new(dict, bits.clone()).into());
            let before = objects::save(&mut doc.clone()).expect("se guarda");
            let mut raw = Vec::new();
            doc.clone().save_to(&mut raw).expect("se guarda");
            let after = compress(raw.clone(), Level::Lossless, &|_, _| true).expect("se comprime");
            assert!(after.len() * 10 < raw.len() && after != before, "{} → {}", raw.len(), after.len());
            let draw = |data: Vec<u8>| {
                let doc = library.open_bytes(data, None).expect("se abre");
                doc.render(doc.region_at(0, 100.0).expect("hay página"), Purpose::Print).expect("se dibuja")
            };
            assert!(draw(raw) == draw(after), "máscara: {mask}");
        }
    }

    #[test]
    fn stops_when_asked() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("PDFium carga");
        assert!(compress(scanned(&library, 72.0), Level::Medium, &|_, _| false).is_err());
    }

    /// Archivos hechos para agotar la memoria o no terminar nunca.
    #[test]
    fn survives_hostile_documents() {
        let build = |content: &[u8], extra: &dyn Fn(&mut Document) -> Dictionary| {
            let mut doc = Document::with_version("1.7");
            let objects = extra(&mut doc);
            let content = doc.add_object(Stream::new(Dictionary::new(), content.to_vec()));
            let tree = doc.new_object_id();
            let page = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => tree, "Contents" => content,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "XObject" => objects },
            });
            doc.objects
                .insert(tree, dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into());
            let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
            doc.trailer.set("Root", root);
            objects::save(&mut doc).expect("se guarda")
        };
        let huge = build(b"q 1000000 0 0 1000000 0 0 cm /I Do Q", &|doc| {
            let dict = dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 100, "Height" => 100,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
            };
            let noise = (0..30_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
            dictionary! { "I" => doc.add_object(Stream::new(dict, noise)) }
        });
        estimate(&huge, &|_, _| true).expect("no se agota la memoria");
        let nested = build(b"/F Do", &|doc| {
            let mut last = doc.add_object(Stream::new(dictionary! { "Subtype" => "Form" }, Vec::new()));
            for _ in 0..6 {
                let own = dictionary! { "XObject" => dictionary! { "F" => last } };
                let dict = dictionary! { "Subtype" => "Form", "Resources" => own };
                last = doc.add_object(Stream::new(dict, b"/F Do ".repeat(1000)));
            }
            dictionary! { "F" => last }
        });
        let start = std::time::Instant::now();
        estimate(&nested, &|_, _| true).expect("termina");
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }
}
