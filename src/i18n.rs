//! Idioma de la interfaz. Los textos se escriben en español y se traducen al mostrarlos.
//!
//! El catálogo es una tabla con una línea por texto y una columna por idioma. Donde el texto lleva datos hay
//! huecos: `{}` se copia tal cual y `{t}` también se traduce. Un salto de línea se escribe `\n`.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Código, nombre propio y cómo se le pide a la IA que responda. El orden es el de las columnas del catálogo.
pub const LANGUAGES: [(&str, &str, &str); 6] = [
    ("es", "Español", "español"),
    ("en", "English", "inglés"),
    ("pt", "Português", "portugués"),
    ("fr", "Français", "francés"),
    ("de", "Deutsch", "alemán"),
    ("it", "Italiano", "italiano"),
];
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static CATALOG: &str = include_str!("../recursos/idiomas.tsv");

/// Frases ya resueltas que se recuerdan; las que llevan datos cambian sin parar.
const MAX_CACHE: usize = 2000;

thread_local! {
    static CACHE: RefCell<(usize, HashMap<String, Option<String>>)> = RefCell::default();
}

struct Catalog {
    exact: HashMap<&'static str, [&'static str; LANGUAGES.len() - 1]>,
    /// Los que tienen huecos, de más a menos texto fijo: gana el más concreto.
    patterns: Vec<(Vec<Part>, [&'static str; LANGUAGES.len() - 1])>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Fixed(&'static str),
    /// Hueco; `true` si lo que lleva también se traduce.
    Hole(bool),
}

fn parts(mut text: &'static str) -> Vec<Part> {
    let mut out = Vec::new();
    while let Some(at) = text.find('{') {
        let (size, translates) = if text[at..].starts_with("{}") {
            (2, false)
        } else if text[at..].starts_with("{t}") {
            (3, true)
        } else {
            // Una llave que forma parte del texto, como «{codigo}».
            let end = at + 1;
            let next = text[end..].find('{').map_or(text.len(), |n| end + n);
            out.push(Part::Fixed(&text[..next]));
            text = &text[next..];
            continue;
        };
        if at > 0 {
            out.push(Part::Fixed(&text[..at]));
        }
        out.push(Part::Hole(translates));
        text = &text[at + size..];
    }
    if !text.is_empty() {
        out.push(Part::Fixed(text));
    }
    out
}

/// El catálogo se carga una vez y dura lo que el programa.
fn unescaped(text: &'static str) -> &'static str {
    if text.contains("\\n") { text.replace("\\n", "\n").leak() } else { text }
}

fn catalog() -> &'static Catalog {
    static LOADED: OnceLock<Catalog> = OnceLock::new();
    LOADED.get_or_init(|| {
        let mut loaded = Catalog { exact: HashMap::new(), patterns: Vec::new() };
        for line in CATALOG.lines() {
            let mut columns = line.split('\t').map(unescaped);
            let Some(key) = columns.next().filter(|k| !k.is_empty()) else { continue };
            let row = std::array::from_fn(|_| columns.next().unwrap_or(""));
            if key.contains("{}") || key.contains("{t}") {
                loaded.patterns.push((parts(key), row));
            } else {
                loaded.exact.insert(key, row);
            }
        }
        let fixed = |p: &[Part]| p.iter().map(|p| if let Part::Fixed(s) = p { s.len() } else { 0 }).sum::<usize>();
        loaded.patterns.sort_by_key(|(p, _)| std::cmp::Reverse(fixed(p)));
        loaded
    })
}

/// Encaja un texto en una plantilla y devuelve lo que va en cada hueco.
fn captures<'t>(parts: &[Part], text: &'t str) -> Option<Vec<&'t str>> {
    match parts {
        [] => text.is_empty().then(Vec::new),
        [Part::Fixed(s), rest @ ..] => captures(rest, text.strip_prefix(s)?),
        // Lo que se traduce es siempre de una línea: varias unidas se traducen una a una.
        [Part::Hole(translates)] => (!translates || !text.contains('\n')).then(|| vec![text]),
        [Part::Hole(translates), rest @ ..] => {
            let Some(Part::Fixed(next)) = rest.first() else { return None };
            // Si el separador se repite, se prueba con cada aparición.
            text.match_indices(next).find_map(|(at, _)| {
                if *translates && text[..at].contains('\n') {
                    return None;
                }
                let mut found = captures(rest, &text[at..])?;
                found.insert(0, &text[..at]);
                Some(found)
            })
        }
    }
}

fn find(text: &str, column: usize) -> Option<String> {
    let catalog = catalog();
    if let Some(row) = catalog.exact.get(text) {
        return Some(row[column].to_owned()).filter(|s| !s.is_empty());
    }
    catalog.patterns.iter().find_map(|(key, row)| {
        let mut values = captures(key, text)?.into_iter();
        let mut holes = key.iter().filter_map(|p| if let Part::Hole(t) = p { Some(*t) } else { None });
        let target = Some(row[column]).filter(|s| !s.is_empty())?;
        let mut out = String::new();
        for part in parts(target) {
            match part {
                Part::Fixed(s) => out.push_str(s),
                Part::Hole(_) => {
                    let value = values.next()?;
                    let translates = holes.next()?;
                    out.push_str(&if translates { translated(value, column) } else { Cow::Borrowed(value) });
                }
            }
        }
        Some(out)
    })
}

fn translated(text: &str, column: usize) -> Cow<'_, str> {
    find(text, column).map_or(Cow::Borrowed(text), Cow::Owned)
}

/// Texto en el idioma elegido; si no está en el catálogo, queda en español.
pub fn tr(text: &str) -> Cow<'_, str> {
    let current = current();
    let Some(column) = current.checked_sub(1).filter(|_| !text.is_empty()) else { return Cow::Borrowed(text) };
    let known = CACHE.with_borrow_mut(|(language, known)| {
        if *language != current || known.len() > MAX_CACHE {
            known.clear();
            *language = current;
        }
        known.get(text).cloned()
    });
    let found = known.unwrap_or_else(|| {
        // Un aviso puede unir varias frases: se intenta entero y después por líneas.
        let found = find(text, column).or_else(|| {
            text.contains('\n').then(|| text.split('\n').map(|l| translated(l, column)).collect::<Vec<_>>().join("\n"))
        });
        CACHE.with_borrow_mut(|c| c.1.insert(text.to_owned(), found.clone()));
        found
    });
    found.map_or(Cow::Borrowed(text), Cow::Owned)
}

/// Posición del idioma en [`LANGUAGES`].
pub fn current() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

pub fn set(index: usize) {
    CURRENT.store(index.min(LANGUAGES.len() - 1), Ordering::Relaxed);
}

/// Posición de un código, o español si no se conoce.
pub fn index(code: &str) -> usize {
    LANGUAGES.iter().position(|l| l.0 == code).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_capture_their_data() {
        let p = parts("{} de {}… · Esc");
        assert_eq!(captures(&p, "3 de 10… · Esc"), Some(vec!["3", "10"]));
        assert_eq!(captures(&p, "a de b de c… · Esc"), Some(vec!["a", "b de c"]));
        assert_eq!(captures(&p, "3 de 10"), None);
        assert_eq!(parts("usa {codigo} o {}"), [Part::Fixed("usa {codigo} o "), Part::Hole(false)]);
    }

    /// Lo que siempre está a la vista no puede quedar sin traducir.
    #[test]
    fn everything_on_the_ribbon_is_translated() {
        let ribbon = crate::ribbon::TABS.iter().flat_map(|(tab, name)| {
            let buttons = crate::ribbon::cells(*tab).iter().filter_map(|c| match c {
                crate::ribbon::Cell::Button(b) => Some([b.label, b.hint]),
                crate::ribbon::Cell::Group(name) => Some([*name, ""]),
                _ => None,
            });
            buttons.flatten().chain([*name])
        });
        let seals = crate::seals::MODELS.iter().map(|m| m.1).chain(crate::seals::COLORS.iter().map(|c| c.0));
        let languages = crate::languages::LANGUAGES.iter().map(|l| l.name);
        let models = crate::assistant::MODELS.iter().flat_map(|m| [m.name, m.about]);
        let texts = ribbon.chain(seals).chain(languages).chain(models);
        let missing: Vec<_> = texts
            .filter(|t| t.chars().any(char::is_alphabetic) && !["PDF/A", "V.º B.º"].contains(t) && find(t, 0).is_none())
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn composed_messages_are_translated() {
        assert_eq!(find("Guardando: 3 de 10… · Esc cancela", 0).as_deref(), Some("Saving: 3 of 10… · Esc cancels"));
        assert_eq!(find("Color Azul", 0).as_deref(), Some("Blue color"));
        assert_eq!(find("a\nb: c", 0), None, "varias líneas se traducen una a una");
        let question = find("¿Abrir este enlace?\n\nhttps://a.pe", 0).expect("está en el catálogo");
        assert!(question.ends_with("\n\nhttps://a.pe"), "{question}");
    }

    /// Cada línea debe tener todos los idiomas y los mismos huecos.
    #[test]
    fn catalog_is_complete() {
        let mut seen = std::collections::HashSet::new();
        for line in CATALOG.lines().filter(|l| !l.is_empty()) {
            let columns: Vec<&'static str> = line.split('\t').collect();
            assert_eq!(columns.len(), LANGUAGES.len(), "faltan columnas: {line}");
            assert!(seen.insert(columns[0]), "repetido: {}", columns[0]);
            let holes = |s: &'static str| parts(s).iter().filter(|p| matches!(p, Part::Hole(_))).count();
            for c in &columns {
                assert!(!c.trim().is_empty(), "traducción vacía: {line}");
                assert_eq!(holes(c), holes(columns[0]), "huecos distintos: {line}");
            }
        }
    }
}
