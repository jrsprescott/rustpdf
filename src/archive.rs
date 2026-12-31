//! Copia para archivo a largo plazo en PDF/A-2b.
//!
//! Adapta lo que se puede adaptar sin que cambie lo que se ve y rechaza lo demás con una explicación:
//! es preferible a entregar un archivo que dice cumplir la norma y no la cumple.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use lopdf::{Dictionary, Document as Pdf, Object, ObjectId, Stream, StringFormat, dictionary};

use crate::batch::{self, Tools, load};
use crate::details::{self, Properties, strip};
use crate::fonts;
use crate::objects::{self, MAX_STREAM, dict_entry, entry, follow, packed};
use crate::pdfium::{Edit, PdfError, background_turn};
use crate::sfnt;

/// Motivo para no convertir un documento firmado.
pub const SIGNED: &str = "El documento tiene firma digital y convertirlo la anularía. Archívalo tal como está.";

/// Convierte un documento sin contraseña.
///
/// # Errors
///
/// Si contiene algo que la norma no admite y no se puede adaptar.
pub fn convert(tools: &Tools<'_>, data: Vec<u8>) -> Result<Vec<u8>, String> {
    let error = |e: PdfError| e.to_string();
    if batch::is_signed(&data) {
        return Err(SIGNED.into());
    }
    let found = details::read(&data)?;
    if !found.attachments.is_empty() {
        return Err("PDF/A no admite estos archivos adjuntos. Guárdalos aparte y quítalos en «Adjuntos».".into());
    }
    if found.has_layers {
        return Err(
            "El documento tiene capas, que pueden ocultar contenido. Aplánalas en el programa de origen.".into()
        );
    }
    (tools.report)("Convirtiendo a PDF/A", 0, 0);
    let library = load(tools)?;
    let flat = {
        let _turn = background_turn();
        let doc = library.open_bytes(data, None).map_err(error)?;
        if !doc.signatures().is_empty() {
            return Err(SIGNED.into());
        }
        // Los comentarios y formularios pasan a ser contenido fijo.
        doc.apply(&Edit::Flatten).map_err(error)?;
        doc.to_bytes().map_err(error)?
    };
    tools.check()?;
    let mut pdf = objects::load(&flat)?;
    remove_forbidden(&mut pdf)?;
    embed_fonts(&mut pdf)?;
    check_content(&pdf)?;
    tools.check()?;
    describe(&mut pdf, &found.properties)?;
    let data = objects::save(&mut pdf)?;
    let _turn = background_turn();
    library.open_bytes(data.clone(), None).map_err(error)?;
    Ok(data)
}

/// Quita acciones, programas y opciones prohibidas que no cambian lo que se ve impreso.
fn remove_forbidden(pdf: &mut Pdf) -> Result<(), String> {
    let error = |e: lopdf::Error| e.to_string();
    let mut names = pdf.catalog().ok().and_then(|c| dict_entry(pdf, c, b"Names")).cloned();
    let catalog = pdf.catalog_mut().map_err(error)?;
    for key in [&b"AcroForm"[..], b"OpenAction", b"AA", b"Perms", b"Requirements", b"Collection", b"NeedsRendering"] {
        catalog.remove(key);
    }
    if let Some(names) = &mut names {
        let keep = names.get(b"Dests").cloned();
        *names = Dictionary::new();
        if let Ok(dests) = keep {
            names.set("Dests", dests);
        }
        catalog.set("Names", names.clone());
    }
    for page in objects::pages(pdf) {
        keep_links(pdf, page).map_err(error)?;
    }
    let keys: [&[u8]; 6] = [b"Metadata", b"AA", b"Interpolate", b"Alternates", b"OPI", b"PieceInfo"];
    for object in pdf.objects.values_mut() {
        strip(object, &keys);
        each_dict(object, &mut |d| {
            // Una máscara también puede llevar `TR`, pero siempre junto a `S`.
            if !d.has(b"S") {
                for key in [&b"TR"[..], b"TR2", b"HTP", b"HTO"] {
                    d.remove(key);
                }
            }
            // PDFium omite esta tabla. Su valor por defecto es el mismo, pero PDF/A exige escribirlo.
            let is_cid = d.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"CIDFontType2");
            if is_cid && !d.has(b"CIDToGIDMap") {
                d.set("CIDToGIDMap", "Identity");
            }
        });
    }
    pdf.prune_objects();
    Ok(())
}

/// Recorre un diccionario y todos los que lleva dentro.
fn each_dict(object: &mut Object, f: &mut impl FnMut(&mut Dictionary)) {
    let dict = match object {
        Object::Dictionary(d) => d,
        Object::Stream(s) => &mut s.dict,
        Object::Array(list) => return list.iter_mut().for_each(|o| each_dict(o, f)),
        _ => return,
    };
    f(dict);
    dict.iter_mut().for_each(|(_, o)| each_dict(o, f));
}

/// De las anotaciones solo quedan los enlaces a páginas o direcciones web.
fn keep_links(pdf: &mut Pdf, page: ObjectId) -> lopdf::Result<()> {
    let list = entry(pdf, pdf.get_dictionary(page)?, b"Annots").and_then(|o| o.as_array().ok());
    let Some(list) = list else { return Ok(()) };
    let name = |d: &Dictionary, key: &[u8]| entry(pdf, d, key).and_then(|o| o.as_name().ok()).map(<[u8]>::to_vec);
    let kept: Vec<Dictionary> = list
        .iter()
        .filter_map(|o| follow(pdf, o)?.as_dict().ok())
        .filter(|a| name(a, b"Subtype").as_deref() == Some(b"Link"))
        .filter(|a| match dict_entry(pdf, a, b"A") {
            Some(action) => matches!(name(action, b"S").as_deref(), Some(b"URI" | b"GoTo")) && !action.has(b"Next"),
            None => a.has(b"Dest"),
        })
        .cloned()
        .collect();
    let mut links = Vec::new();
    for mut link in kept {
        const PRINT: i64 = 4;
        link.set("F", PRINT);
        link.remove(b"AP");
        links.push(Object::Reference(pdf.add_object(link)));
    }
    let page = pdf.get_dictionary_mut(page)?;
    if links.is_empty() {
        page.remove(b"Annots");
    } else {
        page.set("Annots", links);
    }
    Ok(())
}

/// Incrusta las fuentes básicas, que RustPDF y otros programas usan sin incluirlas.
fn embed_fonts(pdf: &mut Pdf) -> Result<(), String> {
    // Una fuente escrita dentro de otro objeto pasa a ser un objeto propio, para tratarlas todas igual.
    let mut next = pdf.max_id;
    let mut own = Vec::new();
    for object in pdf.objects.values_mut() {
        each_dict(object, &mut |d| {
            for (_, value) in d.iter_mut() {
                lift_fonts(value, &mut next, &mut own);
            }
        });
    }
    pdf.max_id = next;
    pdf.objects.extend(own);
    let mut missing = Vec::new();
    for (id, object) in &pdf.objects {
        let Ok(font) = object.as_dict() else { continue };
        let name = |key: &[u8]| entry(pdf, font, key).and_then(|o| o.as_name().ok()).unwrap_or_default();
        if !font.has(b"BaseFont") || matches!(name(b"Subtype"), b"Type0" | b"Type3") {
            continue;
        }
        let descriptor = dict_entry(pdf, font, b"FontDescriptor");
        let files = [&b"FontFile"[..], b"FontFile2", b"FontFile3"];
        if descriptor.is_some_and(|d| files.iter().any(|f| d.has(f))) {
            continue;
        }
        let base = String::from_utf8_lossy(name(b"BaseFont")).into_owned();
        // Con otra codificación, cada código podría ser otra letra.
        if !is_basic(&base) || name(b"Encoding") != b"WinAnsiEncoding" {
            return Err(format!(
                "La fuente «{base}» no viene dentro del documento. Vuelve a crearlo desde el programa de origen \
                 incrustando las fuentes, o usa allí «Guardar como PDF/A»."
            ));
        }
        missing.push((*id, base));
    }
    let mut made: HashMap<String, ObjectId> = HashMap::new();
    let mut map = HashMap::new();
    for (id, base) in missing {
        let new = match made.get(&base) {
            Some(new) => *new,
            None => {
                let new = embedded_font(pdf, &base)?;
                made.insert(base, new);
                new
            }
        };
        map.insert(id, new);
    }
    objects::redirect(pdf, &map);
    pdf.prune_objects();
    Ok(())
}

/// Cambia las fuentes escritas dentro de un valor por referencias a objetos nuevos.
fn lift_fonts(value: &mut Object, next: &mut u32, out: &mut Vec<(ObjectId, Object)>) {
    match value {
        Object::Dictionary(d) if d.has(b"BaseFont") => {
            *next += 1;
            let id = (*next, 0);
            let mut font = std::mem::replace(value, Object::Reference(id));
            // Una fuente compuesta lleva otra dentro.
            if let Object::Dictionary(d) = &mut font {
                d.iter_mut().for_each(|(_, o)| lift_fonts(o, next, out));
            }
            out.push((id, font));
        }
        Object::Array(list) => list.iter_mut().for_each(|o| lift_fonts(o, next, out)),
        _ => {}
    }
}

/// Fuentes con las mismas medidas que Arial, Times New Roman o Courier New. Los nombres deben coincidir
/// enteros: «Arial Narrow» o «Arial Black» son otras letras.
fn is_basic(font: &str) -> bool {
    let name = font.split_once('+').map_or(font, |(_, name)| name).to_lowercase();
    let name: String = name.chars().filter(|c| c.is_alphanumeric()).collect();
    let name = ["bold", "italic", "oblique", "psmt", "mt"].iter().fold(name, |n, style| n.replace(style, ""));
    let name = name.strip_suffix("ps").unwrap_or(&name);
    ["helvetica", "arial", "times", "timesroman", "timesnewroman", "courier", "couriernew"].contains(&name)
}

fn embedded_font(pdf: &mut Pdf, base: &str) -> Result<ObjectId, String> {
    let lower = base.to_lowercase();
    let (family, flags) = match () {
        () if lower.contains("times") => ("Times New Roman", 2),
        () if lower.contains("courier") => ("Courier New", 1),
        () => ("Arial", 0),
    };
    let (bold, italic) = (lower.contains("bold"), lower.contains("italic") || lower.contains("oblique"));
    let font = fonts::installed(family, bold, italic).and_then(|f| sfnt::western(&f));
    let font = font.ok_or_else(|| format!("Falta la fuente «{family}» en Windows y PDF/A exige incrustarla."))?;
    let style = [("Bold", bold), ("Italic", italic)].iter().filter(|s| s.1).map(|s| s.0).collect::<String>();
    // El prefijo indica que solo lleva una parte de la fuente.
    let name = format!("RSTPDF+{}{}{style}", family.replace(' ', ""), if style.is_empty() { "" } else { "-" });
    let length = font.data.len() as i64;
    let file = pdf.add_object(packed(dictionary! { "Length1" => length }, font.data));
    let descriptor = pdf.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => name.as_str(),
        "Flags" => 32 + flags + if italic { 64 } else { 0 },
        "FontBBox" => font.bounds.map(Object::Integer).to_vec(),
        "ItalicAngle" => if italic { -12 } else { 0 },
        "Ascent" => font.ascent,
        "Descent" => font.descent,
        "CapHeight" => 716,
        "StemV" => if bold { 138 } else { 88 },
        "FontFile2" => file,
    });
    Ok(pdf.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => name.as_str(),
        "Encoding" => "WinAnsiEncoding",
        "FirstChar" => 32,
        "LastChar" => 255,
        "Widths" => font.widths.into_iter().map(Object::Integer).collect::<Vec<_>>(),
        "FontDescriptor" => descriptor,
    }))
}

/// Rechaza lo que obligaría a cambiar los colores o el dibujo.
fn check_content(pdf: &Pdf) -> Result<(), String> {
    const CMYK: &str = "El documento usa colores de imprenta (CMYK) y esta conversión solo admite colores de pantalla. \
                        Vuelve a crearlo desde el programa de origen como PDF/A.";
    let is_cmyk = |o: &Object| matches!(o.as_name(), Ok(b"DeviceCMYK" | b"CMYK"));
    fn any(object: &Object, test: &dyn Fn(&Object) -> bool) -> bool {
        test(object)
            || match object {
                Object::Array(list) => list.iter().any(|o| any(o, test)),
                Object::Dictionary(d) => d.iter().any(|(_, o)| any(o, test)),
                Object::Stream(s) => s.dict.iter().any(|(_, o)| any(o, test)),
                _ => false,
            }
    }
    let unreadable = |e: lopdf::Error| format!("No se pudo comprobar el contenido de una página: {e}");
    let plain = |s: &Stream| s.get_plain_content_with_limit(MAX_STREAM).map_err(unreadable);
    let mut contents: Vec<Vec<u8>> = Vec::new();
    for object in pdf.objects.values() {
        if any(object, &is_cmyk) {
            return Err(CMYK.into());
        }
        let Ok(stream) = object.as_stream() else { continue };
        let name = |key: &[u8]| entry(pdf, &stream.dict, key).and_then(|o| o.as_name().ok()).unwrap_or_default();
        let filters = stream.filters().unwrap_or_default();
        if filters.iter().any(|f| matches!(*f, b"JPXDecode" | b"LZWDecode" | b"Crypt")) {
            return Err("El documento usa una compresión que esta conversión no admite. Prueba antes «Comprimir», \
                        nivel «Ligera», y convierte esa copia."
                .into());
        }
        if name(b"Subtype") == b"PS" || stream.dict.has(b"F") {
            return Err("El documento depende de contenido externo y no puede ser PDF/A.".into());
        }
        let is_tile = entry(pdf, &stream.dict, b"PatternType").and_then(|o| o.as_i64().ok()) == Some(1);
        if name(b"Subtype") == b"Form" || is_tile {
            contents.push(plain(stream)?);
        }
    }
    // Letras dibujadas una a una dentro del documento.
    for font in pdf.objects.values().filter_map(|o| o.as_dict().ok()) {
        for (_, letter) in dict_entry(pdf, font, b"CharProcs").into_iter().flat_map(Dictionary::iter) {
            if let Some(Ok(stream)) = follow(pdf, letter).map(Object::as_stream) {
                contents.push(plain(stream)?);
            }
        }
    }
    for page in objects::pages(pdf) {
        contents.push(pdf.get_page_content_with_limit(page, MAX_STREAM).map_err(unreadable)?);
    }
    for content in contents {
        let content = lopdf::content::Content::decode(&content).map_err(unreadable)?;
        let uses = |o: &lopdf::content::Operation| {
            matches!(o.operator.as_str(), "k" | "K") || o.operands.iter().any(|o| any(o, &is_cmyk))
        };
        if content.operations.iter().any(uses) {
            return Err(CMYK.into());
        }
    }
    Ok(())
}

/// Añade la identificación, el perfil de color y las propiedades en los dos formatos.
fn describe(pdf: &mut Pdf, properties: &Properties) -> Result<(), String> {
    // Identifica el archivo, no lo protege: basta con que cambie cuando cambia el contenido.
    let hash = |seed: u8| {
        let mut hasher = DefaultHasher::new();
        seed.hash(&mut hasher);
        pdf.objects.values().filter_map(|o| o.as_stream().ok()).for_each(|s| s.content.hash(&mut hasher));
        hasher.finish().to_be_bytes()
    };
    let id = [hash(0), hash(1)].concat();
    let id = Object::String(id, StringFormat::Hexadecimal);
    pdf.trailer.set("ID", vec![id.clone(), id]);
    pdf.version = "1.7".into();
    // Una sola copia de las propiedades evita que las dos digan cosas distintas.
    pdf.trailer.remove(b"Info");
    let profile = pdf.add_object(packed(dictionary! { "N" => 3 }, srgb_profile()));
    let intent = pdf.add_object(dictionary! {
        "Type" => "OutputIntent",
        "S" => "GTS_PDFA1",
        "OutputConditionIdentifier" => Object::string_literal("sRGB"),
        "Info" => Object::string_literal("sRGB IEC61966-2.1"),
        "DestOutputProfile" => profile,
    });
    let head = dictionary! { "Type" => "Metadata", "Subtype" => "XML" };
    // Sin comprimir, para que cualquier programa de archivo pueda leerlo.
    let metadata = pdf.add_object(Stream::new(head, xmp(properties, crate::log::today()).into_bytes()));
    let catalog = pdf.catalog_mut().map_err(|e| e.to_string())?;
    catalog.set("OutputIntents", vec![Object::Reference(intent)]);
    catalog.set("Metadata", metadata);
    Ok(())
}

fn xmp(p: &Properties, (year, month, day): (u16, u16, u16)) -> String {
    let escape = |t: &str| {
        let clean: String = t.chars().filter(|c| !c.is_control()).collect();
        clean.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    };
    let mut fields = String::new();
    let mut add = |value: &str, start: &str, end: &str| {
        if !value.trim().is_empty() {
            fields.push_str(&format!("{start}{}{end}\n", escape(value.trim())));
        }
    };
    let alt = "<rdf:Alt><rdf:li xml:lang=\"x-default\">";
    add(&p.title, &format!("<dc:title>{alt}"), "</rdf:li></rdf:Alt></dc:title>");
    add(&p.author, "<dc:creator><rdf:Seq><rdf:li>", "</rdf:li></rdf:Seq></dc:creator>");
    add(&p.subject, &format!("<dc:description>{alt}"), "</rdf:li></rdf:Alt></dc:description>");
    add(&p.keywords, "<pdf:Keywords>", "</pdf:Keywords>");
    format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
         xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\n\
         <pdfaid:part>2</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>\n\
         <xmp:ModifyDate>{year:04}-{month:02}-{day:02}</xmp:ModifyDate><pdf:Producer>RustPDF</pdf:Producer>\n\
         {fields}</rdf:Description></rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>"
    )
}

/// Perfil de color sRGB, calculado a partir de los valores públicos de la norma IEC 61966-2-1.
fn srgb_profile() -> Vec<u8> {
    const STEPS: u16 = 1024;
    let fixed = |v: f64| ((v * 65_536.0).round() as i32).to_be_bytes();
    let xyz = |v: [f64; 3]| [b"XYZ \0\0\0\0".to_vec(), v.iter().flat_map(|&v| fixed(v)).collect()].concat();
    let name = b"sRGB IEC61966-2.1\0";
    let mut desc = b"desc\0\0\0\0".to_vec();
    desc.extend((name.len() as u32).to_be_bytes());
    desc.extend(name);
    // Sin versiones en Unicode ni de Macintosh, cuyos campos vacíos son obligatorios.
    desc.extend([0; 78]);
    let mut curve = b"curv\0\0\0\0".to_vec();
    curve.extend(u32::from(STEPS).to_be_bytes());
    for i in 0..STEPS {
        let v = f64::from(i) / f64::from(STEPS - 1);
        let linear = if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        curve.extend(((linear * 65_535.0).round() as u16).to_be_bytes());
    }
    const WHITE: [f64; 3] = [0.9642, 1.0, 0.8249];
    let blocks = [
        desc,
        b"text\0\0\0\0Dominio publico\0".to_vec(),
        xyz(WHITE),
        xyz([0.436_074_7, 0.222_504_5, 0.013_932_2]),
        xyz([0.385_064_9, 0.716_878_6, 0.097_104_5]),
        xyz([0.143_080_4, 0.060_616_9, 0.714_173_3]),
        curve,
    ];
    let tags: [(&[u8], usize); 9] = [
        (b"desc", 0),
        (b"cprt", 1),
        (b"wtpt", 2),
        (b"rXYZ", 3),
        (b"gXYZ", 4),
        (b"bXYZ", 5),
        (b"rTRC", 6),
        (b"gTRC", 6),
        (b"bTRC", 6),
    ];
    let start = 128 + 4 + tags.len() * 12;
    let (mut body, mut places) = (Vec::new(), Vec::new());
    for block in blocks {
        places.push(((start + body.len()) as u32, block.len() as u32));
        body.extend(block);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    let mut out = ((start + body.len()) as u32).to_be_bytes().to_vec();
    out.extend(b"\0\0\0\0\x02\x10\0\0mntrRGB XYZ ");
    for v in [2026u16, 1, 1, 0, 0, 0] {
        out.extend(v.to_be_bytes());
    }
    out.extend(b"acspMSFT");
    out.resize(68, 0);
    out.extend(WHITE.iter().flat_map(|&v| fixed(v)));
    out.resize(128, 0);
    out.extend((tags.len() as u32).to_be_bytes());
    for (tag, block) in tags {
        out.extend(tag);
        out.extend(places[block].0.to_be_bytes());
        out.extend(places[block].1.to_be_bytes());
    }
    out.extend(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Folio, Image, Library, OcrWord, Place, TEST_LOCK, test_dll};
    use crate::text::Rect;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    /// Con `RUSTPDF_PDFA` se guardan los resultados en esa carpeta para pasarlos por veraPDF.
    fn keep(name: &str, data: &[u8]) {
        if let Some(folder) = std::env::var_os("RUSTPDF_PDFA") {
            std::fs::write(Path::new(&folder).join(name), data).expect("se guarda");
        }
    }

    #[test]
    fn archives_a_scan_with_text_and_folios() {
        let _guard = TEST_LOCK.lock();
        let (dll, ocr, cancel) = (test_dll(), PathBuf::new(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let library = Library::load(&dll).expect("PDFium carga");
        let page = image::RgbImage::from_fn(620, 877, |x, y| {
            if x / 9 % 5 == 0 && y / 12 % 3 == 0 { image::Rgb([40, 40, 60]) } else { image::Rgb([250, 248, 240]) }
        });
        let mut jpeg = Vec::new();
        page.write_with_encoder(image::codecs::jpeg::JpegEncoder::new(&mut jpeg)).expect("codifica");
        let doc = library.images_to_pdf([Image::Jpeg { data: jpeg, width: 620, height: 877 }]).expect("se crea");
        let rect = Rect { x0: 0.1, y0: 0.1, x1: 0.3, y1: 0.13 };
        let words = ["Resolución", "Łódź"].map(|t| OcrWord { text: t.into(), rect });
        doc.add_ocr(0, &words).expect("añade texto");
        let folio = Folio {
            prefix: "Folio ".into(),
            first: 1,
            digits: 6,
            place: Place::TopRight,
            descending: false,
            in_words: true,
            ..Default::default()
        };
        doc.apply(&Edit::Folio(folio)).expect("folia");
        let source = details::set_properties(
            &doc.to_bytes().expect("se guarda"),
            &Properties { title: "Acta <1> & anexo".into(), author: "Mesa de partes".into(), ..Properties::default() },
        )
        .expect("se nombra");
        let data = convert(&tools, source).expect("se convierte");
        keep("escaneo.pdf", &data);
        let text = library.open_bytes(data.clone(), None).expect("se abre").text(0).expect("texto");
        assert!(!text.find("Resolucion").is_empty() && !text.find("Folio 000001").is_empty());
        let pdf = objects::load(&data).expect("se interpreta");
        assert!(pdf.trailer.has(b"ID") && pdf.catalog().expect("catálogo").has(b"OutputIntents"));
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let basic = std::fs::read(root.join("tests/fixtures/basico.pdf")).expect("se lee");
        match convert(&tools, basic) {
            Ok(data) => keep("basico.pdf", &data),
            Err(e) => assert!(e.contains('«'), "{e}"),
        }
    }

    #[test]
    fn only_replaces_fonts_with_the_same_widths() {
        for name in
            ["Helvetica-BoldOblique", "ArialMT", "Arial,Bold", "ABCDEF+TimesNewRomanPS-BoldItalicMT", "CourierNewPSMT"]
        {
            assert!(is_basic(name), "{name}");
        }
        for name in ["ArialNarrow", "Arial-Black", "ArialUnicodeMS", "TimesTen-Roman", "Calibri", "Symbol"] {
            assert!(!is_basic(name), "{name}");
        }
    }

    #[test]
    fn finds_what_is_written_inside_other_objects() {
        let mut pdf = Pdf::with_version("1.7");
        let font = dictionary! { "Subtype" => "TrueType", "BaseFont" => "Calibri", "Encoding" => "WinAnsiEncoding" };
        let fonts = dictionary! { "F1" => font };
        let page = pdf.add_object(dictionary! { "Resources" => dictionary! { "Font" => fonts } });
        pdf.trailer.set("Root", page);
        assert!(embed_fonts(&mut pdf).expect_err("falta la fuente").contains("Calibri"));
        let mut pdf = Pdf::with_version("1.7");
        pdf.add_object(Stream::new(dictionary! { "PatternType" => 1 }, b"0 0 0 1 k 0 0 9 9 re f".to_vec()));
        assert!(check_content(&pdf).expect_err("se rechaza").contains("CMYK"));
    }

    #[test]
    fn refuses_print_colours() {
        let mut pdf = Pdf::with_version("1.7");
        pdf.add_object(dictionary! { "ColorSpace" => vec!["Indexed".into(), "DeviceCMYK".into()] });
        assert!(check_content(&pdf).expect_err("se rechaza").contains("CMYK"));
    }
}
