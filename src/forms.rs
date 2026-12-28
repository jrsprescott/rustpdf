//! Reúne en una hoja de Excel lo escrito en muchos formularios: una fila por archivo y una columna por campo.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string};
use rust_xlsxwriter::{Format, Workbook};

use crate::batch::{Held, Tools, load};
use crate::convert::{Finished, write_file};
use crate::i18n::tr;
use crate::objects::{self, dict_entry, entry, follow};
use crate::pdfium::Library;
use crate::tables;

/// Columnas que admite Excel, menos las del archivo y el aviso.
const MAX_COLUMNS: usize = 16_000;

/// Campo de un formulario con su contenido.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Field {
    name: String,
    /// Descripción que se muestra al pasar el ratón; suele entenderse mejor que el nombre.
    label: String,
    value: String,
}

/// Guarda en `output` los datos de cada formulario. Un archivo con error queda anotado en su fila.
///
/// # Errors
///
/// Si se cancela, ningún archivo tiene campos o no se puede escribir el libro.
pub fn to_excel(tools: &Tools<'_>, files: &[PathBuf], output: &Path) -> Result<Finished, String> {
    let library = load(tools)?;
    let mut rows = Vec::with_capacity(files.len());
    for (i, file) in files.iter().enumerate() {
        tools.check()?;
        (tools.report)("Leyendo los formularios", i, files.len());
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        rows.push((name, read(&library, file)));
    }
    let good = rows.iter().filter(|r| r.1.is_ok()).count();
    if good == 0 {
        // Con un solo archivo se dice qué le pasa a ese.
        let only = if let [(_, Err(e))] = &rows[..] { Some(e.clone()) } else { None };
        return Err(only.unwrap_or_else(|| "Ninguno de los archivos tiene campos de formulario.".into()));
    }
    write_file(output, &book(&rows)?)?;
    let mut message = tr(&format!("Datos de {good} de {} formularios guardados", files.len())).into_owned();
    if good < files.len() {
        message.push_str(&tr(". Los demás están anotados en la hoja"));
    }
    Ok(Finished { message, path: output.to_owned() })
}

fn read(library: &Library, file: &Path) -> Result<Vec<Field>, String> {
    let data = fs::read(file).map_err(|e| format!("No se pudo leer: {e}"))?;
    // Lo cifrado sin contraseña de apertura y lo dañado se leen tras pasar por PDFium.
    let doc = objects::load(&data).or_else(|_| {
        let error = |e: crate::pdfium::PdfError| e.to_string();
        let mut doc = Held::new(|| library.open_bytes(data, None).map_err(error))?;
        objects::load(&doc.with(|d| d.to_bytes_unlocked()).map_err(error)?)
    })?;
    let found = fields(&doc);
    if found.is_empty() { Err("No tiene campos de formulario".into()) } else { Ok(found) }
}

/// Lo que un campo toma del grupo que lo contiene.
#[derive(Clone, Default)]
struct Inherited {
    name: String,
    kind: Vec<u8>,
    flags: i64,
    value: Option<Object>,
    options: Option<Object>,
}

fn fields(doc: &Document) -> Vec<Field> {
    let form = doc.catalog().ok().and_then(|c| dict_entry(doc, c, b"AcroForm"));
    let list = form.and_then(|f| entry(doc, f, b"Fields")).and_then(|o| o.as_array().ok());
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    for field in list.into_iter().flatten() {
        visit(doc, field, &Inherited::default(), &mut seen, &mut out);
    }
    out
}

fn string(doc: &Document, dict: &Dictionary, key: &[u8]) -> String {
    entry(doc, dict, key).and_then(|o| decode_text_string(o).ok()).unwrap_or_default().trim().to_owned()
}

fn visit(doc: &Document, object: &Object, parent: &Inherited, seen: &mut HashSet<ObjectId>, out: &mut Vec<Field>) {
    // Un campo que se contiene a sí mismo daría vueltas sin fin.
    if object.as_reference().is_ok_and(|id| !seen.insert(id)) {
        return;
    }
    let Some(dict) = follow(doc, object).and_then(|o| o.as_dict().ok()) else { return };
    let mut own = parent.clone();
    let part = string(doc, dict, b"T");
    if !part.is_empty() {
        own.name = if parent.name.is_empty() { part } else { format!("{}.{part}", parent.name) };
    }
    if let Some(kind) = entry(doc, dict, b"FT").and_then(|o| o.as_name().ok()) {
        own.kind = kind.to_vec();
    }
    if let Some(flags) = entry(doc, dict, b"Ff").and_then(|o| o.as_i64().ok()) {
        own.flags = flags;
    }
    own.value = entry(doc, dict, b"V").cloned().or(own.value);
    own.options = entry(doc, dict, b"Opt").cloned().or(own.options);
    let kids = entry(doc, dict, b"Kids").and_then(|o| o.as_array().ok()).map(Vec::as_slice).unwrap_or_default();
    // Los hijos sin nombre son solo los sitios donde se dibuja el campo.
    let has_name = |o: &Object| follow(doc, o).and_then(|o| o.as_dict().ok()).is_some_and(|d| d.has(b"T"));
    if kids.iter().any(has_name) {
        kids.iter().for_each(|k| visit(doc, k, &own, seen, out));
        return;
    }
    if own.name.is_empty() {
        return;
    }
    if let Some(value) = content(doc, &own) {
        out.push(Field { name: own.name, label: string(doc, dict, b"TU"), value });
    }
}

/// Contenido de un campo como texto; `None` si no guarda datos, como un botón o una firma.
fn content(doc: &Document, field: &Inherited) -> Option<String> {
    const RADIO: i64 = 1 << 15;
    const PUSH: i64 = 1 << 16;
    let text = |o: &Object| match follow(doc, o)? {
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        // Un texto muy largo puede ir en un flujo.
        o @ Object::Stream(_) => Some(objects::packed_text(o)),
        o => decode_text_string(o).ok(),
    };
    match &field.kind[..] {
        b"Tx" => Some(field.value.as_ref().and_then(text).unwrap_or_default().trim().to_owned()),
        b"Btn" if field.flags & PUSH != 0 => None,
        b"Btn" => {
            let state = field.value.as_ref().and_then(text).unwrap_or_default();
            let is_on = !state.is_empty() && state != "Off";
            if field.flags & RADIO == 0 {
                return Some(tr(if is_on { "Sí" } else { "No" }).into_owned());
            }
            // El estado puede ser la posición de la opción en la lista.
            let options = field.options.as_ref().and_then(|o| o.as_array().ok());
            let named = options.zip(state.parse::<usize>().ok()).and_then(|(l, i)| text(l.get(i)?));
            Some(if is_on { named.unwrap_or(state) } else { String::new() })
        }
        b"Ch" => {
            let options = field.options.as_ref().and_then(|o| o.as_array().ok()).map(Vec::as_slice).unwrap_or_default();
            // Cada opción puede ser un par: lo que se guarda y lo que se ve.
            let shown = |stored: String| {
                let pair = |o: &Object| {
                    let [key, name] = &follow(doc, o)?.as_array().ok()?[..] else { return None };
                    (text(key)? == stored).then(|| text(name)).flatten()
                };
                options.iter().find_map(pair).unwrap_or(stored)
            };
            Some(match &field.value {
                Some(Object::Array(list)) => list.iter().filter_map(text).map(shown).collect::<Vec<_>>().join(", "),
                Some(one) => text(one).map(shown).unwrap_or_default(),
                None => String::new(),
            })
        }
        _ => None,
    }
}

/// Título de una columna y lo que tiene en cada fila.
struct Column {
    title: String,
    cells: Vec<Option<String>>,
}

/// Una columna por nombre de campo, en el orden en que aparecen.
fn columns(rows: &[(String, Result<Vec<Field>, String>)]) -> Vec<Column> {
    let mut out: Vec<Column> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut place: HashMap<String, usize> = HashMap::new();
    for (r, (_, fields)) in rows.iter().enumerate() {
        for f in fields.iter().flatten() {
            let at = *place.entry(f.name.clone()).or_insert_with(|| {
                names.push(f.name.clone());
                out.push(Column { title: f.label.clone(), cells: vec![None; rows.len()] });
                out.len() - 1
            });
            if out[at].title.is_empty() {
                out[at].title.clone_from(&f.label);
            }
            out[at].cells[r] = Some(f.value.clone());
        }
    }
    // Sin descripción, o con la misma que otro campo, se usa el nombre.
    let titles: Vec<String> = out.iter().map(|c| c.title.clone()).collect();
    for (column, name) in out.iter_mut().zip(names) {
        if column.title.is_empty() || titles.iter().filter(|t| **t == column.title).count() > 1 {
            column.title = name;
        }
    }
    out
}

fn book(rows: &[(String, Result<Vec<Field>, String>)]) -> Result<Vec<u8>, String> {
    let error = |e: rust_xlsxwriter::XlsxError| e.to_string();
    let columns = columns(rows);
    if columns.len() > MAX_COLUMNS {
        return Err("Los formularios tienen demasiados campos distintos para una sola hoja.".into());
    }
    let mut book = Workbook::new();
    let (bold, wrap) = (Format::new().set_bold().set_text_wrap(), Format::new().set_text_wrap());
    let sheet = book.add_worksheet();
    sheet.set_name(tr("Formularios")).map_err(error)?;
    let row = |r: usize| u32::try_from(r + 1).map_err(|_| "Son demasiados archivos para una sola hoja.".to_owned());
    sheet.write_string_with_format(0, 0, tr("Archivo"), &bold).map_err(error)?;
    sheet.set_column_width(0, 32).map_err(error)?;
    for (r, (name, _)) in rows.iter().enumerate() {
        sheet.write_string(row(r)?, 0, name).map_err(error)?;
    }
    let mut c = 1u16;
    for column in &columns {
        let filled = || column.cells.iter().flatten().filter(|v| !v.is_empty());
        // Todo números o todo texto: un DNI no puede perder su cero en unas filas y en otras no.
        let is_numeric = filled().all(|v| tables::number(v).is_some());
        sheet.write_string_with_format(0, c, &column.title, &bold).map_err(error)?;
        let longest = filled().map(|v| v.chars().count()).max().unwrap_or(0).max(column.title.chars().count());
        sheet.set_column_width(c, longest.clamp(8, 50) as f64 + 2.0).map_err(error)?;
        for (r, value) in column.cells.iter().enumerate() {
            let Some(value) = value.as_ref().filter(|v| !v.is_empty()) else { continue };
            // Como texto, «=…» no se ejecuta como fórmula.
            match tables::number(value).filter(|_| is_numeric) {
                Some(n) => sheet.write_number(row(r)?, c, n),
                None => sheet.write_string_with_format(row(r)?, c, clipped(value), &wrap),
            }
            .map_err(error)?;
        }
        c += 1;
    }
    if rows.iter().any(|r| r.1.is_err()) {
        sheet.write_string_with_format(0, c, tr("Aviso"), &bold).map_err(error)?;
        sheet.set_column_width(c, 45).map_err(error)?;
        for (r, (_, fields)) in rows.iter().enumerate() {
            if let Err(e) = fields {
                sheet.write_string_with_format(row(r)?, c, tr(e), &wrap).map_err(error)?;
            }
        }
        c += 1;
    }
    sheet.set_freeze_panes(1, 1).map_err(error)?;
    sheet.autofilter(0, 0, row(rows.len().saturating_sub(1))?, c - 1).map_err(error)?;
    book.save_to_buffer().map_err(error)
}

/// Excel no admite celdas más largas.
fn clipped(text: &str) -> &str {
    const MAX: usize = 32_000;
    text.char_indices().nth(MAX).map_or(text, |(end, _)| &text[..end])
}

#[cfg(test)]
mod tests {
    use lopdf::dictionary;

    use super::*;

    fn text(s: &str) -> Object {
        lopdf::text_string(s)
    }

    /// Documento con los campos dados en su formulario.
    fn form(list: Vec<Dictionary>) -> Document {
        let mut doc = Document::with_version("1.7");
        let ids: Vec<Object> = list.into_iter().map(|d| doc.add_object(d).into()).collect();
        let form = doc.add_object(dictionary! { "Fields" => ids });
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "AcroForm" => form });
        doc.trailer.set("Root", root);
        doc
    }

    fn values(doc: &Document) -> Vec<(String, String)> {
        fields(doc).into_iter().map(|f| (f.name, f.value)).collect()
    }

    #[test]
    fn reads_every_kind_of_field() {
        let mut doc = form(vec![
            dictionary! { "T" => text("dni"), "TU" => text("DNI del solicitante"), "FT" => "Tx", "V" => text("01234567") },
            dictionary! { "T" => text("acepta"), "FT" => "Btn", "V" => "Yes" },
            dictionary! { "T" => text("urgente"), "FT" => "Btn", "V" => "Off" },
            dictionary! { "T" => text("sexo"), "FT" => "Btn", "Ff" => 1 << 15, "V" => "1", "Opt" => vec![text("M"), text("F")] },
            dictionary! { "T" => text("enviar"), "FT" => "Btn", "Ff" => 1 << 16 },
            dictionary! {
                "T" => text("sede"), "FT" => "Ch", "V" => text("02"),
                "Opt" => vec![Object::Array(vec![text("01"), text("Trujillo")]), Object::Array(vec![text("02"), text("Chepén")])],
            },
            dictionary! { "T" => text("firma"), "FT" => "Sig" },
        ]);
        // Un grupo cuyos hijos heredan el tipo, y que además se contiene a sí mismo.
        let child = doc.add_object(dictionary! { "T" => text("año"), "V" => text(" 2026 ") });
        let group = doc.add_object(dictionary! { "T" => text("fecha"), "FT" => "Tx", "Kids" => vec![child.into()] });
        doc.get_dictionary_mut(group).expect("existe").set("Kids", vec![child.into(), Object::Reference(group)]);
        let id = doc.catalog().and_then(|c| c.get(b"AcroForm")).and_then(Object::as_reference).expect("formulario");
        let list = doc.get_dictionary_mut(id).and_then(|f| f.get_mut(b"Fields")).and_then(Object::as_array_mut);
        list.expect("lista").push(group.into());
        let expected = [
            ("dni", "01234567"),
            ("acepta", "Sí"),
            ("urgente", "No"),
            ("sexo", "F"),
            ("sede", "Chepén"),
            ("fecha.año", "2026"),
        ];
        assert_eq!(values(&doc), expected.map(|(a, b)| (a.to_owned(), b.to_owned())));
    }

    #[test]
    fn columns_line_up_between_different_forms() {
        let field = |name: &str, label: &str, value: &str| Field {
            name: name.into(),
            label: label.into(),
            value: value.into(),
        };
        let rows = [
            ("a.pdf".to_owned(), Ok(vec![field("t1", "Nombre", "Ana"), field("t2", "", "5")])),
            ("b.pdf".to_owned(), Err("dañado".to_owned())),
            ("c.pdf".to_owned(), Ok(vec![field("t2", "", "7"), field("t3", "Nombre", "Luis")])),
        ];
        let columns = columns(&rows);
        let titles: Vec<&str> = columns.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["t1", "t2", "t3"], "dos campos con la misma descripción se distinguen por el nombre");
        assert_eq!(columns[1].cells, [Some("5".into()), None, Some("7".into())]);
        assert!(book(&rows).expect("crea el libro").starts_with(b"PK"));
    }

    #[test]
    fn real_files_become_a_book() {
        use std::sync::atomic::AtomicBool;
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let (dll, cancel) = (crate::pdfium::test_dll(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let library = load(&tools).expect("carga");
        let found = read(&library, &fixture).expect("lee");
        assert_eq!((found[0].name.as_str(), found[0].value.as_str()), ("nombre", "Campo rellenado"));
        drop(library);
        let output = crate::convert::Temporary(std::env::temp_dir().join("rustpdf-formularios.xlsx"));
        let done = to_excel(&tools, &[fixture.clone(), fixture.with_file_name("clave.pdf")], &output.0).expect("crea");
        assert!(done.message.starts_with("Datos de 1 de 2 formularios guardados"), "{}", done.message);
        assert!(to_excel(&tools, &[fixture.with_file_name("clave.pdf")], &output.0).is_err());
    }
}
