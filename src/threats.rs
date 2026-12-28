//! Contenido que puede hacer daño al abrir un PDF con otros programas: se avisa y se puede quitar.
//!
//! RustPDF no ejecuta nada de esto. El aviso sirve para no reenviarlo ni abrirlo donde sí funcione.

use lopdf::{Dictionary, Document, Object, decode_text_string};

use crate::details;
use crate::objects::{self, dict_entry, entry, packed_text};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Threat {
    /// Programas en JavaScript y cuántos hay.
    Scripts(usize),
    /// Abre un programa o un archivo del equipo.
    Launch(String),
    /// Adjunto que Windows ejecutaría.
    Executable(String),
    /// Envía lo escrito a una dirección.
    Sends(String),
    /// Conecta con otro equipo: puede revelar la contraseña de Windows cifrada.
    Network(String),
    /// Dirección que aparenta ser otra.
    Link(String),
    /// Contenido Flash.
    Media,
}

/// Extensiones que Windows ejecuta al abrirlas.
const EXECUTABLE: [&str; 40] = [
    "exe",
    "com",
    "scr",
    "pif",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "wsc",
    "hta",
    "msi",
    "msp",
    "mst",
    "msix",
    "appx",
    "appinstaller",
    "cpl",
    "dll",
    "ocx",
    "lnk",
    "url",
    "scf",
    "reg",
    "inf",
    "jar",
    "jnlp",
    "chm",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "docm",
    "xlsm",
    "pptm",
];

impl Threat {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Scripts(_) => "Programas en JavaScript",
            Self::Launch(_) => "Abre un programa",
            Self::Executable(_) => "Adjunto que se ejecuta",
            Self::Sends(_) => "Envía los datos del formulario",
            Self::Network(_) => "Conecta con otro equipo",
            Self::Link(_) => "Enlace engañoso",
            Self::Media => "Contenido Flash",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::Scripts(1) => "1 programa que otros lectores pueden ejecutar".into(),
            Self::Scripts(n) => format!("{n} programas que otros lectores pueden ejecutar"),
            Self::Media => "Tecnología abandonada, muy usada en ataques".into(),
            Self::Launch(s) | Self::Executable(s) | Self::Sends(s) | Self::Network(s) | Self::Link(s) => {
                // Un nombre con caracteres de control podría disfrazar lo que es.
                let clean: String = s.chars().map(|c| if is_hidden(c) { '·' } else { c }).take(200).collect();
                if clean.is_empty() { "Sin nombre".into() } else { clean }
            }
        }
    }
}

/// Caracteres que no se ven o que cambian el orden de lectura.
fn is_hidden(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Los formularios corrientes dan formato a sus campos con estas funciones de Adobe, que no hacen daño.
fn is_harmless(script: &str) -> bool {
    let is_format = |s: &str| {
        s.strip_prefix("AF").is_some_and(|s| {
            let name = s.split('(').next().unwrap_or("");
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                // Un argumento que llama a otra cosa ya no es solo formato.
                && s.matches('(').count() == 1 + s.matches("Array(").count()
        })
    };
    let mut parts = script.split([';', '\n', '\r']).map(str::trim).filter(|s| !s.is_empty()).peekable();
    parts.peek().is_none() || parts.all(is_format)
}

fn is_network(path: &str) -> bool {
    let path = path.trim().to_lowercase().replace('/', "\\");
    path.starts_with("\\\\") || path.starts_with("file:")
}

/// Direcciones hechas para confundir: `banco.pe@otro.com` o letras de otro alfabeto.
fn is_deceptive(uri: &str) -> bool {
    let Some((_, rest)) = uri.split_once("://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase();
    host.contains('@') || host.split('.').any(|p| p.starts_with("xn--")) || !host.is_ascii()
}

/// Ruta de una especificación de archivo, que puede ser un texto o un diccionario.
fn path(doc: &Document, object: Option<&Object>) -> String {
    let Some(object) = object else { return String::new() };
    if let Ok(d) = object.as_dict() {
        let own = [&b"UF"[..], b"F", b"DOS", b"Unix"].into_iter().find_map(|k| entry(doc, d, k));
        return own.and_then(|o| decode_text_string(o).ok()).unwrap_or_default();
    }
    decode_text_string(object).unwrap_or_default()
}

/// Qué tiene de peligroso un diccionario suelto.
fn judge(doc: &Document, d: &Dictionary) -> Option<Threat> {
    let name = |key: &[u8]| entry(doc, d, key).and_then(|o| o.as_name().ok()).unwrap_or_default();
    if matches!(name(b"Subtype"), b"RichMedia" | b"Flash") {
        return Some(Threat::Media);
    }
    let file = || path(doc, entry(doc, d, b"F"));
    match name(b"S") {
        b"JavaScript" => {
            let script = entry(doc, d, b"JS").map(packed_text).unwrap_or_default();
            (!is_harmless(&script)).then_some(Threat::Scripts(1))
        }
        b"Launch" => {
            let own = file();
            let win = dict_entry(doc, d, b"Win").map(|w| {
                let text = |k: &[u8]| entry(doc, w, k).and_then(|o| decode_text_string(o).ok()).unwrap_or_default();
                format!("{} {}", text(b"F"), text(b"P")).trim().to_owned()
            });
            Some(Threat::Launch(win.filter(|w| !w.is_empty()).unwrap_or(own)))
        }
        b"SubmitForm" => Some(Threat::Sends(file())),
        b"GoToR" | b"GoToE" | b"ImportData" | b"Thread" => Some(file()).filter(|f| is_network(f)).map(Threat::Network),
        b"URI" => {
            let uri = entry(doc, d, b"URI").and_then(|o| decode_text_string(o).ok()).unwrap_or_default();
            if is_network(&uri) { Some(Threat::Network(uri)) } else { is_deceptive(&uri).then_some(Threat::Link(uri)) }
        }
        _ => None,
    }
}

/// Un flujo guardado fuera del archivo se pide al abrirlo.
fn external(doc: &Document, d: &Dictionary) -> Option<Threat> {
    Some(path(doc, entry(doc, d, b"F"))).filter(|f| is_network(f)).map(Threat::Network)
}

fn visit(doc: &Document, object: &Object, found: &mut Vec<Threat>) {
    match object {
        Object::Dictionary(d) => {
            found.extend(judge(doc, d));
            d.iter().for_each(|(_, o)| visit(doc, o, found));
        }
        Object::Stream(s) => {
            found.extend(judge(doc, &s.dict).or_else(|| external(doc, &s.dict)));
            s.dict.iter().for_each(|(_, o)| visit(doc, o, found));
        }
        Object::Array(list) => list.iter().for_each(|o| visit(doc, o, found)),
        _ => {}
    }
}

pub fn is_executable(name: &str) -> bool {
    // Windows ignora los puntos y espacios del final.
    let name = name.trim_end_matches(['.', ' ']).to_lowercase();
    name.rsplit_once('.').is_some_and(|(_, e)| EXECUTABLE.contains(&e))
}

/// Revisa un documento sin contraseña.
///
/// # Errors
///
/// Si su estructura está dañada.
pub fn scan(data: &[u8]) -> Result<Vec<Threat>, String> {
    let doc = objects::load(data)?;
    let mut all = Vec::new();
    doc.objects.values().for_each(|o| visit(&doc, o, &mut all));
    visit(&doc, &Object::Dictionary(doc.trailer.clone()), &mut all);
    let scripts = all.iter().filter(|t| matches!(t, Threat::Scripts(_))).count();
    let mut found = if scripts > 0 { vec![Threat::Scripts(scripts)] } else { Vec::new() };
    for threat in all.into_iter().filter(|t| !matches!(t, Threat::Scripts(_))) {
        if !found.contains(&threat) {
            found.push(threat);
        }
    }
    found.extend(details::attachment_names(&doc).into_iter().filter(|n| is_executable(n)).map(Threat::Executable));
    Ok(found)
}

/// Vacía las acciones peligrosas de un objeto.
fn disarm(object: &mut Object, bad: &dyn Fn(&Dictionary) -> bool) {
    match object {
        Object::Dictionary(d) => {
            if bad(d) {
                *d = Dictionary::new();
            }
            d.iter_mut().for_each(|(_, o)| disarm(o, bad));
        }
        Object::Stream(s) => {
            // Sin los datos externos el flujo queda vacío, pero el resto del documento sigue igual.
            if bad(&s.dict) {
                s.dict.remove(b"F");
                s.dict.remove(b"FFilter");
            }
            s.dict.iter_mut().for_each(|(_, o)| disarm(o, bad));
        }
        Object::Array(list) => list.iter_mut().for_each(|o| disarm(o, bad)),
        _ => {}
    }
}

/// Copia del documento sin nada de lo que señala [`scan`]. Lo demás no cambia.
///
/// # Errors
///
/// Si la estructura está dañada o quedara algo sin quitar.
pub fn remove(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut doc = objects::load(data)?;
    let original = doc.clone();
    let bad = |d: &Dictionary| judge(&original, d).or_else(|| external(&original, d)).is_some();
    details::keep_annotations(&mut doc, |doc, a| {
        !matches!(entry(doc, a, b"Subtype").and_then(|o| o.as_name().ok()), Some(b"RichMedia"))
    })?;
    doc.objects.values_mut().for_each(|o| disarm(o, &bad));
    doc.prune_objects();
    let mut data = objects::save(&mut doc)?;
    // De atrás adelante, para que los números de los que faltan no cambien.
    let names = details::attachment_names(&doc);
    for (at, _) in names.iter().enumerate().rev().filter(|(_, n)| is_executable(n)) {
        data = details::detach(&data, at)?;
    }
    if scan(&data)?.is_empty() { Ok(data) } else { Err("No se pudo quitar todo el contenido peligroso.".into()) }
}

/// Junta los avisos en una frase corta.
pub fn summary(found: &[Threat]) -> String {
    match found {
        [] => String::new(),
        [one] => format!("Este PDF lleva contenido que puede ser peligroso: {}", one.title()),
        many => format!("Este PDF lleva {} elementos que pueden ser peligrosos", many.len()),
    }
}

#[cfg(test)]
mod tests {
    use lopdf::{dictionary, text_string};

    use super::*;

    fn sample() -> Document {
        let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/basico.pdf")).expect("existe");
        objects::load(&data).expect("es válido")
    }

    fn with_action(action: Dictionary) -> Vec<u8> {
        let mut doc = sample();
        let id = doc.add_object(action);
        doc.catalog_mut().expect("hay catálogo").set("OpenAction", id);
        objects::save(&mut doc).expect("se guarda")
    }

    #[test]
    fn ordinary_documents_raise_no_alarm() {
        let mut doc = sample();
        let clean = objects::save(&mut doc).expect("se guarda");
        assert_eq!(scan(&clean), Ok(Vec::new()));
        for action in [
            dictionary! { "S" => "URI", "URI" => Object::string_literal("https://www.gob.pe/minsa") },
            dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("AFNumber_Format(2, 0, 0, 0, \"S/\", true);") },
            dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("AFSimple_Calculate(\"SUM\", new Array(\"a\", \"b\"));") },
            dictionary! { "S" => "GoToR", "F" => text_string("anexo.pdf") },
        ] {
            assert_eq!(scan(&with_action(action.clone())), Ok(Vec::new()), "{action:?}");
        }
    }

    #[test]
    fn dangerous_actions_are_named_and_removed() {
        let cases = [
            (
                dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("app.launchURL('http://x.example')") },
                Threat::Scripts(1),
            ),
            // Algo escondido tras una función inofensiva.
            (
                dictionary! { "S" => "JavaScript", "JS" => Object::string_literal("AFNumber_Format(eval('1'))") },
                Threat::Scripts(1),
            ),
            (
                dictionary! { "S" => "Launch", "Win" => dictionary! { "F" => Object::string_literal("cmd.exe"), "P" => Object::string_literal("/c calc") } },
                Threat::Launch("cmd.exe /c calc".into()),
            ),
            (
                dictionary! { "S" => "SubmitForm", "F" => text_string("http://x.example/a") },
                Threat::Sends("http://x.example/a".into()),
            ),
            (
                dictionary! { "S" => "GoToR", "F" => text_string("\\\\servidor\\a.pdf") },
                Threat::Network("\\\\servidor\\a.pdf".into()),
            ),
            (
                dictionary! { "S" => "URI", "URI" => Object::string_literal("https://gob.pe@x.example/a") },
                Threat::Link("https://gob.pe@x.example/a".into()),
            ),
        ];
        for (action, expected) in cases {
            let data = with_action(action);
            assert_eq!(scan(&data), Ok(vec![expected.clone()]));
            let clean = remove(&data).expect("se quita");
            assert_eq!(scan(&clean), Ok(Vec::new()), "{expected:?}");
            assert_eq!(objects::pages(&objects::load(&clean).expect("abre")).len(), objects::pages(&sample()).len());
        }
    }

    #[test]
    fn names_reveal_programs() {
        for name in ["factura.pdf.exe", "Informe.DOCM", "a.js. ", "x.lnk"] {
            assert!(is_executable(name), "{name}");
        }
        for name in ["factura.xml", "exe", "informe.docx", "firma.p7s"] {
            assert!(!is_executable(name), "{name}");
        }
        assert_eq!(Threat::Launch("a\u{202E}fdp.exe".into()).detail(), "a·fdp.exe");
    }
}
