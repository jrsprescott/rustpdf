//! Lo que un PDF lleva además de sus páginas: propiedades, archivos adjuntos y datos ocultos.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string, dictionary, text_string};

use crate::convert::{megabytes, write_file};
use crate::objects::{self, MAX_STREAM, dict_entry, entry, follow, packed};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Properties {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
}

/// Clases de datos que no se ven al leer el documento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// Autor, programa, fechas e historial de edición.
    Metadata,
    Comments,
    Attachments,
    Scripts,
}

pub const HIDDEN: [(Hidden, &str); 4] = [
    (Hidden::Metadata, "Autor y datos"),
    (Hidden::Comments, "Comentarios"),
    (Hidden::Attachments, "Adjuntos"),
    (Hidden::Scripts, "Programas"),
];

/// Resumen de lo que lleva el documento.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub properties: Properties,
    /// Nombres de los archivos adjuntos.
    pub attachments: Vec<String>,
    pub hidden: Vec<Hidden>,
    /// Tiene capas que podrían estar apagadas: no se quitan, solo se avisa.
    pub has_layers: bool,
}

const INFO: [&[u8]; 4] = [b"Title", b"Author", b"Subject", b"Keywords"];

fn info(doc: &Document) -> Option<&Dictionary> {
    dict_entry(doc, &doc.trailer, b"Info")
}

fn properties(doc: &Document) -> Properties {
    let text = |key: &[u8]| {
        let value = info(doc).and_then(|i| entry(doc, i, key));
        value.and_then(|o| decode_text_string(o).ok()).unwrap_or_default().trim_end_matches('\0').to_owned()
    };
    let [title, author, subject, keywords] = INFO.map(text);
    Properties { title, author, subject, keywords }
}

fn subtype<'d>(doc: &'d Document, dict: &'d Dictionary) -> &'d [u8] {
    entry(doc, dict, b"Subtype").and_then(|o| o.as_name().ok()).unwrap_or_default()
}

/// Anotaciones de una página, resueltas.
fn annotations(doc: &Document, page: ObjectId) -> Vec<&Dictionary> {
    let list = doc.get_dictionary(page).ok().and_then(|p| entry(doc, p, b"Annots")).and_then(|o| o.as_array().ok());
    list.into_iter().flatten().filter_map(|o| follow(doc, o)?.as_dict().ok()).collect()
}

/// Un comentario es lo que alguien añadió: ni enlaces, ni campos de formulario.
fn is_comment(doc: &Document, annot: &Dictionary) -> bool {
    !matches!(subtype(doc, annot), b"Link" | b"Widget" | b"FileAttachment")
}

/// Recorre un árbol de nombres y devuelve sus pares.
fn names(doc: &Document, tree: &Dictionary) -> Vec<(String, Object)> {
    const MAX_NODES: usize = 10_000;
    /// Con más nombres, el árbol está dañado o hecho para agotar la memoria.
    const MAX_PAIRS: usize = 100_000;
    let (mut out, mut stack, mut visited, mut seen) = (Vec::new(), vec![tree], 0, HashSet::new());
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES || out.len() > MAX_PAIRS {
            break;
        }
        let list = entry(doc, node, b"Names").and_then(|o| o.as_array().ok());
        for pair in list.into_iter().flat_map(|l| l.as_chunks::<2>().0) {
            let name = follow(doc, &pair[0]).and_then(|o| decode_text_string(o).ok()).unwrap_or_default();
            out.push((name, pair[1].clone()));
        }
        let kids = entry(doc, node, b"Kids").and_then(|o| o.as_array().ok());
        // Un nodo que ya se vio se contiene a sí mismo.
        let new = kids.into_iter().flatten().rev().filter(|o| o.as_reference().map_or(true, |id| seen.insert(id)));
        stack.extend(new.filter_map(|o| follow(doc, o)?.as_dict().ok()));
    }
    out
}

/// Archivos asociados a cualquier parte del documento, como el XML de una factura electrónica.
fn associated(doc: &Document) -> Vec<Object> {
    fn visit<'d>(object: &'d Object, out: &mut Vec<&'d Object>) {
        match object {
            Object::Dictionary(d) => {
                out.extend(d.get(b"AF"));
                d.iter().for_each(|(_, o)| visit(o, out));
            }
            Object::Stream(s) => {
                out.extend(s.dict.get(b"AF"));
                s.dict.iter().for_each(|(_, o)| visit(o, out));
            }
            Object::Array(list) => list.iter().for_each(|o| visit(o, out)),
            _ => {}
        }
    }
    let mut lists = Vec::new();
    doc.objects.values().for_each(|o| visit(o, &mut lists));
    let specs = lists.into_iter().flat_map(|o| match follow(doc, o) {
        Some(Object::Array(list)) => list.clone(),
        Some(_) => vec![o.clone()],
        None => Vec::new(),
    });
    let has_file = |o: &Object| follow(doc, o).and_then(|o| o.as_dict().ok()).is_some_and(|d| d.has(b"EF"));
    specs.filter(has_file).collect()
}

/// Adjuntos del documento y los prendidos en sus páginas: nombre visible y descripción del archivo.
fn attachments(doc: &Document) -> Vec<(String, Object)> {
    let tree = doc.catalog().ok().and_then(|c| dict_entry(doc, c, b"Names"));
    let tree = tree.and_then(|n| dict_entry(doc, n, b"EmbeddedFiles"));
    let mut found = tree.map(|t| names(doc, t)).unwrap_or_default();
    for page in objects::pages(doc) {
        let pinned = annotations(doc, page).into_iter().filter(|a| subtype(doc, a) == b"FileAttachment");
        found.extend(pinned.filter_map(|a| Some((String::new(), a.get(b"FS").ok()?.clone()))));
    }
    let mut known: HashSet<ObjectId> = found.iter().filter_map(|(_, s)| s.as_reference().ok()).collect();
    for spec in associated(doc) {
        if spec.as_reference().map_or(true, |id| known.insert(id)) {
            found.push((String::new(), spec));
        }
    }
    for (name, spec) in &mut found {
        let own = follow(doc, spec).and_then(|o| o.as_dict().ok());
        let own = own.and_then(|d| entry(doc, d, b"UF").or_else(|| entry(doc, d, b"F")));
        if let Some(own) = own.and_then(|o| decode_text_string(o).ok()).filter(|n| !n.is_empty()) {
            *name = own;
        }
        if name.is_empty() {
            *name = "adjunto".into();
        }
    }
    found
}

fn has_scripts(doc: &Document) -> bool {
    let is_script =
        |d: &Dictionary| matches!(entry(doc, d, b"S").and_then(|o| o.as_name().ok()), Some(b"JavaScript" | b"Launch"));
    doc.objects.values().any(|o| {
        let dict = o.as_dict().ok().or_else(|| o.as_stream().ok().map(|s| &s.dict));
        dict.is_some_and(|d| is_script(d) || d.has(b"AA") || d.iter().any(|(_, v)| v.as_dict().is_ok_and(is_script)))
    })
}

/// Examina un documento sin contraseña.
///
/// # Errors
///
/// Si su estructura está dañada.
pub fn read(data: &[u8]) -> Result<Details, String> {
    let doc = objects::load(data)?;
    let attachments: Vec<String> = attachments(&doc).into_iter().map(|a| a.0).collect();
    // PDFium anota siempre quién escribió el archivo: eso solo no identifica a nadie.
    let has_info = info(&doc)
        .is_some_and(|i| i.iter().any(|(k, _)| !matches!(k.as_slice(), b"Producer" | b"CreationDate" | b"ModDate")));
    let has_metadata = has_info || holds(&doc, b"Metadata") || holds(&doc, b"PieceInfo");
    let comments = objects::pages(&doc).into_iter().any(|p| annotations(&doc, p).iter().any(|a| is_comment(&doc, a)));
    let present = [has_metadata, comments, !attachments.is_empty(), has_scripts(&doc)];
    let hidden = HIDDEN.iter().zip(present).filter(|(_, p)| *p).map(|(h, _)| h.0).collect();
    let has_layers = doc.catalog().is_ok_and(|c| c.has(b"OCProperties"));
    Ok(Details { properties: properties(&doc), attachments, hidden, has_layers })
}

fn holds(doc: &Document, key: &[u8]) -> bool {
    doc.objects.values().any(|o| match o {
        Object::Dictionary(d) => d.has(key),
        Object::Stream(s) => s.dict.has(key),
        _ => false,
    })
}

/// Quita una entrada de todos los diccionarios, también de los que están dentro de otros.
pub fn strip(object: &mut Object, keys: &[&[u8]]) {
    match object {
        Object::Dictionary(d) => strip_dict(d, keys),
        Object::Stream(s) => strip_dict(&mut s.dict, keys),
        Object::Array(list) => list.iter_mut().for_each(|o| strip(o, keys)),
        _ => {}
    }
}

fn strip_dict(dict: &mut Dictionary, keys: &[&[u8]]) {
    for key in keys {
        dict.remove(key);
    }
    dict.iter_mut().for_each(|(_, o)| strip(o, keys));
}

/// Vacía objetos ya desligados: otra parte del documento, como su estructura, podría seguir nombrándolos.
fn erase(doc: &mut Document, ids: impl IntoIterator<Item = ObjectId>) {
    for id in ids {
        doc.objects.insert(id, Object::Null);
    }
}

/// Conserva solo las anotaciones que cumplan `keep`.
fn keep_annotations(doc: &mut Document, keep: impl Fn(&Document, &Dictionary) -> bool) -> Result<(), String> {
    for page in objects::pages(doc) {
        let list = doc.get_dictionary(page).ok().and_then(|p| entry(doc, p, b"Annots")).and_then(|o| o.as_array().ok());
        let Some(list) = list else { continue };
        let stays = |o: &&Object| follow(doc, o).and_then(|o| o.as_dict().ok()).is_some_and(|a| keep(doc, a));
        let (kept, gone): (Vec<&Object>, Vec<&Object>) = list.iter().partition(stays);
        let kept: Vec<Object> = kept.into_iter().cloned().collect();
        let gone: Vec<ObjectId> = gone.into_iter().filter_map(|o| o.as_reference().ok()).collect();
        let page = doc.get_dictionary_mut(page).map_err(|e| e.to_string())?;
        if kept.is_empty() {
            page.remove(b"Annots");
        } else {
            page.set("Annots", kept);
        }
        erase(doc, gone);
    }
    Ok(())
}

/// Quita una rama del árbol de nombres del catálogo.
fn drop_names(doc: &mut Document, key: &[u8]) -> Result<(), String> {
    let error = |e: lopdf::Error| e.to_string();
    let Some(mut names) = doc.catalog().ok().and_then(|c| dict_entry(doc, c, b"Names")).cloned() else { return Ok(()) };
    names.remove(key);
    doc.catalog_mut().map_err(error)?.set("Names", names);
    Ok(())
}

/// Borra los datos ocultos elegidos.
///
/// # Errors
///
/// Si la estructura está dañada.
pub fn clean(data: &[u8], what: &[Hidden]) -> Result<Vec<u8>, String> {
    let error = |e: lopdf::Error| e.to_string();
    let mut doc = objects::load(data)?;
    if what.contains(&Hidden::Metadata) {
        doc.trailer.remove(b"Info");
        let keys: [&[u8]; 3] = [b"Metadata", b"PieceInfo", b"LastModified"];
        doc.objects.values_mut().for_each(|o| strip(o, &keys));
    }
    if what.contains(&Hidden::Comments) {
        keep_annotations(&mut doc, |doc, a| !is_comment(doc, a))?;
    }
    if what.contains(&Hidden::Attachments) {
        keep_annotations(&mut doc, |doc, a| subtype(doc, a) != b"FileAttachment")?;
        drop_names(&mut doc, b"EmbeddedFiles")?;
        let files: Vec<ObjectId> = attachments(&doc).iter().filter_map(|(_, s)| s.as_reference().ok()).collect();
        doc.objects.values_mut().for_each(|o| strip(o, &[b"AF"]));
        erase(&mut doc, files);
    }
    if what.contains(&Hidden::Scripts) {
        drop_names(&mut doc, b"JavaScript")?;
        let is_page = |o: &Object| o.as_array().is_ok();
        // Una acción inicial que solo elige la página no hace daño.
        let opens = doc.catalog().ok().and_then(|c| entry(&doc, c, b"OpenAction")).is_some_and(is_page);
        if !opens {
            doc.catalog_mut().map_err(error)?.remove(b"OpenAction");
        }
        doc.objects.values_mut().for_each(|o| {
            strip(o, &[b"AA"]);
            disarm(o);
        });
    }
    doc.prune_objects();
    objects::save(&mut doc)
}

/// Deja sin efecto las acciones que ejecutan programas.
fn disarm(object: &mut Object) {
    match object {
        Object::Dictionary(d) => {
            let runs = matches!(d.get(b"S").and_then(Object::as_name), Ok(b"JavaScript" | b"Launch"));
            if runs {
                *d = Dictionary::new();
            }
            d.iter_mut().for_each(|(_, o)| disarm(o));
        }
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| disarm(o)),
        Object::Array(list) => list.iter_mut().for_each(disarm),
        _ => {}
    }
}

/// Cambia las propiedades del documento; las vacías se quitan.
///
/// # Errors
///
/// Si la estructura está dañada.
pub fn set_properties(data: &[u8], new: &Properties) -> Result<Vec<u8>, String> {
    let mut doc = objects::load(data)?;
    let mut dict = info(&doc).cloned().unwrap_or_default();
    for (key, value) in INFO.into_iter().zip([&new.title, &new.author, &new.subject, &new.keywords]) {
        if value.trim().is_empty() {
            dict.remove(key);
        } else {
            dict.set(key, text_string(value.trim()));
        }
    }
    let id = doc.add_object(dict);
    doc.trailer.set("Info", id);
    // La copia en XML quedaría diciendo otra cosa, y muchos programas la prefieren.
    doc.catalog_mut().map_err(|e| e.to_string())?.remove(b"Metadata");
    doc.prune_objects();
    objects::save(&mut doc)
}

/// Adjunta un archivo.
///
/// # Errors
///
/// Si no se puede leer, es demasiado grande o el documento está dañado.
pub fn attach(data: &[u8], path: &Path) -> Result<Vec<u8>, String> {
    /// Un PDF mayor deja de poder enviarse o abrirse con comodidad.
    const MAX: u64 = 100 << 20;
    let error = |e: lopdf::Error| e.to_string();
    let size = fs::metadata(path).map_err(|e| format!("No se pudo leer el archivo: {e}"))?.len();
    if size > MAX {
        return Err(format!("El archivo es demasiado grande para adjuntarlo (máximo {}).", megabytes(MAX)));
    }
    let content = fs::read(path).map_err(|e| format!("No se pudo leer el archivo: {e}"))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut doc = objects::load(data)?;
    let params = dictionary! { "Size" => content.len() as i64 };
    let file = doc.add_object(packed(dictionary! { "Type" => "EmbeddedFile", "Params" => params }, content));
    let spec = doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => text_string(&name),
        "UF" => text_string(&name),
        "EF" => dictionary! { "F" => file },
    });
    let mut tree = doc.catalog().ok().and_then(|c| dict_entry(&doc, c, b"Names")).cloned().unwrap_or_default();
    let mut files = dict_entry(&doc, &tree, b"EmbeddedFiles").map(|t| names(&doc, t)).unwrap_or_default();
    let mut key = name.clone();
    let mut n = 2;
    while files.iter().any(|(k, _)| *k == key) {
        key = format!("{name} ({n})");
        n += 1;
    }
    files.push((key, spec.into()));
    tree.set("EmbeddedFiles", name_tree(files));
    doc.catalog_mut().map_err(error)?.set("Names", tree);
    objects::save(&mut doc)
}

/// Árbol de nombres de un solo nivel, ordenado como exige el formato.
fn name_tree(pairs: Vec<(String, Object)>) -> Dictionary {
    let mut pairs: Vec<(Object, Object)> = pairs.into_iter().map(|(k, v)| (text_string(&k), v)).collect();
    pairs.sort_by(|a, b| a.0.as_str().unwrap_or_default().cmp(b.0.as_str().unwrap_or_default()));
    dictionary! { "Names" => pairs.into_iter().flat_map(|(k, v)| [k, v]).collect::<Vec<_>>() }
}

/// Guarda en el disco el adjunto con ese número.
///
/// # Errors
///
/// Si no existe o no se puede escribir.
pub fn extract(data: &[u8], at: usize, output: &Path) -> Result<(), String> {
    let doc = objects::load(data)?;
    let found = attachments(&doc);
    let spec = found.get(at).and_then(|(_, s)| follow(&doc, s)?.as_dict().ok()).ok_or("Ese adjunto ya no existe.")?;
    let files = dict_entry(&doc, spec, b"EF").ok_or("El adjunto no trae el archivo.")?;
    let stream = entry(&doc, files, b"F").or_else(|| entry(&doc, files, b"UF")).and_then(|o| o.as_stream().ok());
    let stream = stream.ok_or("El adjunto no trae el archivo.")?;
    let content =
        stream.get_plain_content_with_limit(MAX_STREAM).map_err(|e| format!("El adjunto está dañado: {e}"))?;
    write_file(output, &content)
}

/// Quita el adjunto con ese número.
///
/// # Errors
///
/// Si no existe.
pub fn detach(data: &[u8], at: usize) -> Result<Vec<u8>, String> {
    let mut doc = objects::load(data)?;
    let spec = attachments(&doc).get(at).ok_or("Ese adjunto ya no existe.")?.1.clone();
    let mut tree = doc.catalog().ok().and_then(|c| dict_entry(&doc, c, b"Names")).cloned().unwrap_or_default();
    if let Some(files) = dict_entry(&doc, &tree, b"EmbeddedFiles").map(|t| names(&doc, t)) {
        let kept: Vec<_> = files.into_iter().filter(|(_, s)| *s != spec).collect();
        if kept.is_empty() {
            tree.remove(b"EmbeddedFiles");
        } else {
            tree.set("EmbeddedFiles", name_tree(kept));
        }
        doc.catalog_mut().map_err(|e| e.to_string())?.set("Names", tree);
    }
    keep_annotations(&mut doc, |_, a| a.get(b"FS").ok() != Some(&spec))?;
    if let Ok(id) = spec.as_reference() {
        doc.objects.values_mut().for_each(|o| unlist(o, id));
        erase(&mut doc, [id]);
    }
    doc.prune_objects();
    objects::save(&mut doc)
}

/// Quita un objeto de todas las listas que lo nombran.
fn unlist(object: &mut Object, id: ObjectId) {
    match object {
        Object::Array(list) => {
            list.retain(|o| o.as_reference().ok() != Some(id));
            list.iter_mut().for_each(|o| unlist(o, id));
        }
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, o)| unlist(o, id)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| unlist(o, id)),
        _ => {}
    }
}

/// Nombre de archivo sin carpetas ni signos que Windows no admite: el adjunto pudo ponerlo cualquiera.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars().filter(|c| !c.is_control() && !r#"<>:"|?*"#.contains(*c)).take(120).collect();
    let clean = clean.trim().trim_end_matches('.').to_owned();
    // Windows reserva estos nombres para dispositivos, aunque lleven extensión.
    let base = clean.split('.').next().unwrap_or_default().trim().to_uppercase();
    let is_port = |p: &str| base.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && !n.starts_with('0'));
    if clean.is_empty() {
        "adjunto".into()
    } else if ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) || is_port("COM") || is_port("LPT") {
        format!("_{clean}")
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Edit, Library, Rgb, TEST_LOCK, test_dll};

    fn sample() -> (Library, Vec<u8>) {
        let library = Library::load(&test_dll()).expect("PDFium carga");
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let doc = library.open(&root.join("tests/fixtures/basico.pdf"), None).expect("se abre");
        let note = Edit::Note { page: 0, at: (0.5, 0.5), text: "Nota reservada".into(), color: Rgb(255, 0, 0) };
        doc.apply(&note).expect("se anota");
        let data = doc.to_bytes().expect("se guarda");
        (library, data)
    }

    #[test]
    fn hidden_data_is_found_and_really_removed() {
        let _guard = TEST_LOCK.lock();
        let (library, data) = sample();
        let names =
            Properties { title: "Informe Núm. 1".into(), author: "Autora Secreta".into(), ..Properties::default() };
        let data = set_properties(&data, &names).expect("se cambian");
        assert_eq!(read(&data).expect("se lee").properties, names);
        let file = std::env::temp_dir().join(format!("rustpdf-adj-{}.txt", std::process::id()));
        fs::write(&file, "contenido reservado").expect("se escribe");
        let data = attach(&attach(&data, &file).expect("se adjunta"), &file).expect("se adjunta otra vez");
        let mut doc = objects::load(&data).expect("se interpreta");
        let script = dictionary! { "S" => "JavaScript", "JS" => text_string("app.alert('reservado')") };
        doc.catalog_mut().expect("hay catálogo").set("OpenAction", script);
        let data = objects::save(&mut doc).expect("se guarda");
        let found = read(&data).expect("se lee");
        assert_eq!(found.hidden, HIDDEN.map(|h| h.0));
        assert_eq!(found.attachments.len(), 2);

        extract(&data, 1, &file).expect("se extrae");
        assert_eq!(fs::read_to_string(&file).expect("se lee"), "contenido reservado");
        assert_eq!(read(&detach(&data, 0).expect("se quita")).expect("se lee").attachments.len(), 1);
        fs::remove_file(&file).expect("se limpia");

        let cleaned = clean(&data, &found.hidden).expect("se limpia");
        assert_eq!(read(&cleaned).expect("se lee").hidden, []);
        // Ni siquiera descomprimiendo todo aparece lo que se quitó.
        let mut doc = objects::load(&cleaned).expect("se interpreta");
        doc.decompress();
        let dump = format!("{:?}", doc.objects)
            + &doc
                .objects
                .values()
                .filter_map(|o| o.as_stream().ok())
                .map(|s| String::from_utf8_lossy(&s.content).into_owned())
                .collect::<String>();
        for secret in ["Secreta", "reservad", "JavaScript"] {
            assert!(!dump.contains(secret), "queda «{secret}»");
        }
        let doc = library.open_bytes(cleaned, None).expect("se abre");
        assert!(!doc.text(0).expect("texto").find("Análisis clínico").is_empty(), "el contenido sigue");
    }

    /// Una factura electrónica nombra su XML en varios sitios, y la estructura puede nombrar un comentario.
    #[test]
    fn removed_data_does_not_stay_behind_other_references() {
        let _guard = TEST_LOCK.lock();
        let (_, data) = sample();
        let file = std::env::temp_dir().join(format!("rustpdf-af-{}.xml", std::process::id()));
        fs::write(&file, "<factura>secreta</factura>").expect("se escribe");
        let mut doc = objects::load(&attach(&data, &file).expect("se adjunta")).expect("se interpreta");
        fs::remove_file(&file).expect("se limpia");
        let spec = attachments(&doc)[0].1.clone();
        let page = objects::pages(&doc)[0];
        let note = entry(&doc, doc.get_dictionary(page).expect("página"), b"Annots").expect("hay nota");
        let note = note.as_array().expect("lista")[0].clone();
        doc.get_dictionary_mut(page).expect("página").set("AF", vec![spec.clone()]);
        let kid = doc.add_object(dictionary! { "Type" => "OBJR", "Obj" => note });
        let tree = doc.add_object(dictionary! { "Type" => "StructTreeRoot", "K" => vec![kid.into()] });
        let catalog = doc.catalog_mut().expect("catálogo");
        catalog.set("AF", vec![spec]);
        catalog.set("StructTreeRoot", tree);
        let data = objects::save(&mut doc).expect("se guarda");
        assert_eq!(read(&data).expect("se lee").attachments.len(), 1, "no se cuenta dos veces");
        let dump = |data: Vec<u8>| {
            let mut doc = objects::load(&data).expect("se interpreta");
            doc.decompress();
            let streams = doc.objects.values().filter_map(|o| o.as_stream().ok());
            let text: String = streams.map(|s| String::from_utf8_lossy(&s.content).into_owned()).collect();
            let strings = doc.objects.values().filter_map(|o| o.as_dict().ok()).filter_map(|d| d.get(b"Contents").ok());
            text + &strings.filter_map(|o| decode_text_string(o).ok()).collect::<String>()
        };
        assert!(dump(data.clone()).contains("secreta") && dump(data.clone()).contains("Nota reservada"));
        assert!(!dump(detach(&data, 0).expect("se quita")).contains("secreta"));
        let clean = dump(clean(&data, &[Hidden::Attachments, Hidden::Comments]).expect("se limpia"));
        assert!(!clean.contains("secreta") && !clean.contains("Nota reservada"));
    }

    #[test]
    fn attachment_names_cannot_escape_the_folder() {
        assert_eq!(safe_name("..\\..\\Windows\\a:b?.txt"), "ab.txt");
        assert_eq!(safe_name("../"), "adjunto");
        assert_eq!([safe_name("nul"), safe_name("COM1.pdf"), safe_name("Contrato")], ["_nul", "_COM1.pdf", "Contrato"]);
        assert_eq!(safe_name("Año 2026.xlsx"), "Año 2026.xlsx");
    }
}
