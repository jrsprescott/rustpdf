//! Lectura y escritura de la estructura interna de un PDF, para lo que PDFium no puede cambiar.

use std::collections::HashMap;

use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId, Stream};

/// Tope de un flujo ya descomprimido: un archivo malicioso podría crecer sin fin.
pub const MAX_STREAM: usize = 512 << 20;

/// Interpreta un PDF sin contraseña.
///
/// # Errors
///
/// Si la estructura está dañada o el documento está cifrado.
pub fn load(data: &[u8]) -> Result<Document, String> {
    let options = LoadOptions { max_decompressed_size: Some(MAX_STREAM), ..LoadOptions::default() };
    let doc = Document::load_mem_with_options(data, options)
        .map_err(|e| format!("No se pudo leer la estructura del PDF: {e}"))?;
    if doc.is_encrypted() {
        return Err("El documento está cifrado.".into());
    }
    Ok(doc)
}

/// Escribe el documento agrupando y comprimiendo sus objetos.
///
/// # Errors
///
/// Si algún objeto no se puede escribir.
pub fn save(doc: &mut Document) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    doc.save_modern(&mut out).map_err(|e| format!("No se pudo escribir el PDF: {e}"))?;
    Ok(out)
}

/// Sigue las referencias hasta el objeto.
pub fn follow<'d>(doc: &'d Document, object: &'d Object) -> Option<&'d Object> {
    doc.dereference(object).ok().map(|(_, o)| o)
}

/// Entrada de un diccionario, siguiendo referencias.
pub fn entry<'d>(doc: &'d Document, dict: &'d Dictionary, key: &[u8]) -> Option<&'d Object> {
    dict.get(key).ok().and_then(|o| follow(doc, o))
}

pub fn dict_entry<'d>(doc: &'d Document, dict: &'d Dictionary, key: &[u8]) -> Option<&'d Dictionary> {
    entry(doc, dict, key).and_then(|o| o.as_dict().ok())
}

/// Páginas en orden.
pub fn pages(doc: &Document) -> Vec<ObjectId> {
    doc.get_pages().into_values().collect()
}

/// Atributo de una página, que puede heredar de los grupos que la contienen.
pub fn inherited<'d>(doc: &'d Document, page: ObjectId, key: &[u8]) -> Option<&'d Object> {
    /// Un árbol más profundo que esto está dañado o se contiene a sí mismo.
    const MAX_DEPTH: usize = 64;
    let mut node = doc.get_dictionary(page).ok()?;
    for _ in 0..MAX_DEPTH {
        if let Some(found) = entry(doc, node, key) {
            return Some(found);
        }
        node = dict_entry(doc, node, b"Parent")?;
    }
    None
}

/// Cuatro o más números de una lista, por ejemplo un rectángulo.
pub fn numbers(doc: &Document, object: &Object) -> Vec<f64> {
    let list = object.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter().filter_map(|o| follow(doc, o)?.as_float().ok().map(f64::from)).collect()
}

/// Cambia referencias en todo el documento, según la tabla.
pub fn redirect(doc: &mut Document, map: &HashMap<ObjectId, ObjectId>) {
    fn visit(object: &mut Object, map: &HashMap<ObjectId, ObjectId>) {
        match object {
            Object::Reference(id) => {
                if let Some(new) = map.get(id) {
                    *id = *new;
                }
            }
            Object::Array(list) => list.iter_mut().for_each(|o| visit(o, map)),
            Object::Dictionary(d) => d.iter_mut().for_each(|(_, o)| visit(o, map)),
            Object::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| visit(o, map)),
            _ => {}
        }
    }
    if !map.is_empty() {
        doc.objects.values_mut().for_each(|o| visit(o, map));
        doc.trailer.iter_mut().for_each(|(_, o)| visit(o, map));
    }
}

/// Flujo comprimido sin pérdida.
pub fn packed(dict: Dictionary, content: Vec<u8>) -> Stream {
    let mut stream = Stream::new(dict, content);
    // Si no se puede comprimir, queda tal cual: sigue siendo válido.
    let _ = stream.compress();
    stream
}

/// Texto de una cadena o de un flujo, como los programas incrustados.
pub fn packed_text(object: &Object) -> String {
    /// Un programa más largo no se examina entero: basta para saber que no es inofensivo.
    const MAX: usize = 1 << 20;
    match object {
        Object::Stream(s) => match s.get_plain_content_with_limit(MAX) {
            Ok(data) => String::from_utf8_lossy(&data).into_owned(),
            Err(_) => "ilegible".into(),
        },
        other => lopdf::decode_text_string(other).unwrap_or_else(|_| "ilegible".into()),
    }
}

/// Deja solo las páginas dadas, en ese orden, y descarta lo que quede sin uso.
///
/// # Errors
///
/// Si el documento no tiene un árbol de páginas válido.
pub fn set_pages(doc: &mut Document, kept: &[ObjectId]) -> Result<(), String> {
    let error = |e: lopdf::Error| format!("La lista de páginas está dañada: {e}");
    // El árbol pasa a tener un solo nivel: lo que las páginas heredaban se copia en cada una.
    for &page in kept {
        for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
            let own = doc.get_dictionary(page).map_err(error)?.has(key);
            if !own && let Some(value) = inherited(doc, page, key).cloned() {
                doc.get_dictionary_mut(page).map_err(error)?.set(key, value);
            }
        }
    }
    let root = doc.catalog().and_then(|c| c.get(b"Pages")).and_then(Object::as_reference).map_err(error)?;
    for &page in kept {
        doc.get_dictionary_mut(page).map_err(error)?.set("Parent", root);
    }
    let tree = doc.get_dictionary_mut(root).map_err(error)?;
    for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
        tree.remove(key);
    }
    tree.set("Kids", kept.iter().map(|&p| Object::Reference(p)).collect::<Vec<_>>());
    tree.set("Count", kept.len() as i64);
    doc.prune_objects();
    Ok(())
}

/// Rodea el contenido de una página: `before` debe empezar por `q`, que se cierra al final.
///
/// # Errors
///
/// Si la página no existe.
pub fn wrap_content(doc: &mut Document, page: ObjectId, before: String) -> Result<(), String> {
    let error = |e: lopdf::Error| e.to_string();
    let old = match doc.get_dictionary(page).map_err(error)?.get(b"Contents") {
        Ok(Object::Array(list)) => list.clone(),
        Ok(Object::Reference(id)) => match doc.get_object(*id).map_err(error)? {
            Object::Array(list) => list.clone(),
            _ => vec![Object::Reference(*id)],
        },
        _ => return Ok(()),
    };
    let first = doc.add_object(Stream::new(Dictionary::new(), before.into_bytes()));
    let last = doc.add_object(Stream::new(Dictionary::new(), b"\nQ".to_vec()));
    let mut parts = vec![Object::Reference(first)];
    parts.extend(old);
    parts.push(Object::Reference(last));
    doc.get_dictionary_mut(page).map_err(error)?.set("Contents", parts);
    Ok(())
}
