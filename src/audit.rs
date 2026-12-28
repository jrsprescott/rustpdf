//! Informe de accesibilidad: qué impide leer un PDF con un lector de pantalla o con el teclado.

use lopdf::{Dictionary, Document as Pdf, Object, decode_text_string};

use crate::batch::{Held, MIN_CHARS, Tools, load};
use crate::i18n::{self, tr};
use crate::objects::{self, dict_entry, entry, follow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Good,
    Bad,
    /// Solo una persona puede decidirlo.
    Check,
}

/// Resultado de una comprobación, con qué hacer si no pasa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub verdict: Verdict,
    pub name: &'static str,
    pub detail: String,
}

/// Imágenes con y sin descripción en la estructura del documento.
fn figures(pdf: &Pdf, root: &Dictionary) -> (usize, usize) {
    const MAX_NODES: usize = 200_000;
    let (mut described, mut bare, mut visited) = (0, 0, 0);
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<&Object> = root.get(b"K").into_iter().collect();
    while let Some(object) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES {
            break;
        }
        // Un árbol dañado puede volver sobre sí mismo.
        if object.as_reference().is_ok_and(|id| !seen.insert(id)) {
            continue;
        }
        match follow(pdf, object) {
            Some(Object::Array(list)) => stack.extend(list),
            Some(Object::Dictionary(d)) => {
                if entry(pdf, d, b"S").and_then(|o| o.as_name().ok()) == Some(b"Figure") {
                    let alt = entry(pdf, d, b"Alt").and_then(|o| decode_text_string(o).ok()).unwrap_or_default();
                    *if alt.trim().is_empty() { &mut bare } else { &mut described } += 1;
                }
                stack.extend(d.get(b"K"));
            }
            _ => {}
        }
    }
    (described, bare)
}

/// Revisa un documento sin contraseña.
///
/// # Errors
///
/// Si su estructura está dañada o se cancela.
pub fn check(tools: &Tools<'_>, data: Vec<u8>) -> Result<Vec<Item>, String> {
    /// Desde aquí cuesta orientarse sin índice.
    const LONG: usize = 20;
    let pdf = objects::load(&data)?;
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data, None).map_err(|e| e.to_string()))?;
    let count = doc.with(|d| d.page_count());
    let mut scanned = Vec::new();
    let mut unnamed_images = false;
    for page in 0..count {
        tools.check()?;
        (tools.report)("Revisando accesibilidad", page, count);
        let (chars, images) =
            doc.with(|d| (d.text(page).map_or(0, |t| t.chars.len()), d.images(page).map_or(0, |i| i.len())));
        if chars < MIN_CHARS && images > 0 {
            scanned.push(page + 1);
        }
        unnamed_images |= images > 0;
    }
    let catalog = pdf.catalog().map_err(|e| e.to_string())?;
    let text = |dict: Option<&Dictionary>, key: &[u8]| {
        let value = dict.and_then(|d| entry(&pdf, d, key)).and_then(|o| decode_text_string(o).ok());
        value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
    };
    let mut items = Vec::new();
    let mut add = |ok: bool, name, good: String, bad: String| {
        let verdict = if ok { Verdict::Good } else { Verdict::Bad };
        items.push(Item { verdict, name, detail: if ok { good } else { bad } });
    };
    let list = scanned.iter().take(15).map(ToString::to_string).collect::<Vec<_>>().join(", ");
    let more =
        if scanned.len() > 15 { tr(&format!(" y {} más", scanned.len() - 15)).into_owned() } else { String::new() };
    add(
        scanned.is_empty(),
        "El texto se puede leer",
        "Todas las páginas con imágenes tienen texto.".into(),
        format!("Son solo imagen las páginas {list}{more}. Usa «Reconocer texto» en la pestaña «Escaneos»."),
    );
    let title = text(dict_entry(&pdf, &pdf.trailer, b"Info"), b"Title");
    add(
        title.is_some(),
        "Tiene título",
        format!("«{}»", title.unwrap_or_default()),
        "Un lector de pantalla anunciará el nombre del archivo. Escríbelo en «Propiedades».".into(),
    );
    let language = text(Some(catalog), b"Lang");
    add(
        language.is_some(),
        "Indica el idioma",
        format!("Idioma: {}.", language.unwrap_or_default()),
        "La voz puede pronunciar mal el texto. Al crearlo desde Word, revisa el idioma del documento.".into(),
    );
    let tree = dict_entry(&pdf, catalog, b"StructTreeRoot");
    let is_marked = dict_entry(&pdf, catalog, b"MarkInfo")
        .and_then(|m| entry(&pdf, m, b"Marked"))
        .and_then(|o| o.as_bool().ok())
        .unwrap_or(false);
    add(
        tree.is_some() && is_marked,
        "Tiene estructura",
        "Los títulos, párrafos y tablas están etiquetados.".into(),
        "No distingue títulos, listas ni tablas. En Word, usa estilos de título y guarda como PDF con \
         «Etiquetas de la estructura del documento»."
            .into(),
    );
    if unnamed_images && let Some(tree) = tree {
        let (described, bare) = figures(&pdf, tree);
        add(
            bare == 0,
            "Las imágenes tienen descripción",
            format!("{described} imágenes descritas."),
            format!("{bare} imágenes sin texto alternativo. Añádelo en Word antes de crear el PDF."),
        );
    }
    if count >= LONG {
        add(
            catalog.has(b"Outlines"),
            "Tiene marcadores",
            "Se puede saltar entre sus partes.".into(),
            format!("Tiene {count} páginas y ningún marcador. Añádelos en la pestaña «Expediente»."),
        );
    }
    items.push(Item {
        verdict: Verdict::Check,
        name: "Revisa a mano",
        detail: "El contraste de los colores, el orden de lectura y si las descripciones de las imágenes explican lo \
                 importante."
            .into(),
    });
    Ok(items)
}

/// Escribe el informe como página web, que cualquier lector de pantalla entiende.
pub fn page(file: &str, items: &[Item]) -> String {
    let escape = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let bad = items.iter().filter(|i| i.verdict == Verdict::Bad).count();
    let summary = match bad {
        0 => "No se encontraron problemas en las comprobaciones automáticas.".to_owned(),
        1 => "Se encontró 1 problema.".to_owned(),
        n => format!("Se encontraron {n} problemas."),
    };
    let rows: String = items
        .iter()
        .map(|i| {
            let (class, state) = match i.verdict {
                Verdict::Good => ("bien", "Correcto"),
                Verdict::Bad => ("mal", "Por mejorar"),
                Verdict::Check => ("ver", "Sin comprobar"),
            };
            let (name, state, detail) = (escape(&tr(i.name)), tr(state), escape(&tr(&i.detail)));
            format!("<tr><th scope=\"row\">{name}</th><td class=\"{class}\">{state}</td><td>{detail}</td></tr>\n")
        })
        .collect();
    let language = i18n::LANGUAGES[i18n::current()].0;
    let [title, check, result, detail, note] = [
        "Informe de accesibilidad",
        "Comprobación",
        "Resultado",
        "Detalle",
        "Es una ayuda para encontrar lo más común. No certifica que cumpla una norma como PDF/UA.",
    ]
    .map(tr);
    let summary = tr(&summary);
    format!(
        "<!DOCTYPE html>\n<html lang=\"{language}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title><style>\
         body{{font:16px/1.5 'Segoe UI',sans-serif;max-width:52rem;margin:2rem auto;padding:0 1rem;color:#1b1f27}}\
         table{{border-collapse:collapse;width:100%}}th,td{{text-align:left;vertical-align:top;padding:.6rem;\
         border-bottom:1px solid #8a919e}}.bien{{color:#17663a}}.mal{{color:#a3141f;font-weight:600}}</style></head>\
         <body><h1>{title}</h1><p>{}</p><p><strong>{summary}</strong></p>\
         <table><thead><tr><th scope=\"col\">{check}</th><th scope=\"col\">{result}</th>\
         <th scope=\"col\">{detail}</th></tr></thead><tbody>\n{rows}</tbody></table>\
         <p>{note}</p></body></html>\n",
        escape(&tr(&format!("Documento: {file}")))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Image, Library, TEST_LOCK, test_dll};
    use lopdf::{dictionary, text_string};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn tells_a_scan_from_an_accessible_document() {
        let _guard = TEST_LOCK.lock();
        let (dll, ocr, cancel) = (test_dll(), std::path::PathBuf::new(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let library = Library::load(&dll).expect("PDFium carga");
        let image = Image::Pixels { data: vec![200; 64 * 64 * 4], width: 64, height: 64 };
        let data = library.images_to_pdf([image]).expect("se crea").to_bytes().expect("se guarda");
        let bad =
            |items: &[Item]| items.iter().filter(|i| i.verdict == Verdict::Bad).map(|i| i.name).collect::<Vec<_>>();
        let scan = check(&tools, data.clone()).expect("revisa");
        assert_eq!(bad(&scan), ["El texto se puede leer", "Tiene título", "Indica el idioma", "Tiene estructura"]);
        let mut pdf = objects::load(&data).expect("se interpreta");
        let figure = pdf.add_object(dictionary! { "S" => "Figure" });
        let tree = pdf.add_object(dictionary! { "Type" => "StructTreeRoot", "K" => vec![figure.into()] });
        let info = pdf.add_object(dictionary! { "Title" => text_string("Informe <2026>") });
        pdf.trailer.set("Info", info);
        let catalog = pdf.catalog_mut().expect("hay catálogo");
        catalog.set("Lang", text_string("es-PE"));
        catalog.set("StructTreeRoot", tree);
        catalog.set("MarkInfo", dictionary! { "Marked" => true });
        let items = check(&tools, objects::save(&mut pdf).expect("se guarda")).expect("revisa");
        assert_eq!(bad(&items), ["El texto se puede leer", "Las imágenes tienen descripción"]);
        let html = page("a<b>.pdf", &items);
        assert!(
            html.contains("Informe &lt;2026&gt;") && html.contains("a&lt;b&gt;.pdf") && html.contains("2 problemas")
        );
    }
}
