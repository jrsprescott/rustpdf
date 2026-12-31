//! Preferencias por usuario en `%APPDATA%\RustPDF\ajustes.txt`, una por línea.

use std::path::{Path, PathBuf};
use std::{env, fs};

use crate::i18n;
use crate::measure::{Scale, UNITS};
use crate::seals::{COLORS, Draft};

const MAX_RECENT: usize = 12;
const MAX_SESSION: usize = 30;
pub const MAX_QUESTIONS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    pub path: PathBuf,
    /// Última página leída.
    pub page: usize,
}

/// Letra con la que se escribe sobre la página.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Letter {
    pub font: String,
    /// Tamaño en décimas de punto.
    pub tenths: u32,
    pub bold: bool,
    pub italic: bool,
}

impl Default for Letter {
    fn default() -> Self {
        Self { font: "Arial".to_owned(), tenths: 110, bold: false, italic: false }
    }
}

impl Letter {
    fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.splitn(4, '|').collect();
        let [tenths, bold, italic, font] = parts[..] else { return None };
        let tenths = tenths.parse().ok().filter(|t| (10..=10_000).contains(t))?;
        let is_name = !font.trim().is_empty() && font.len() < 64;
        is_name.then(|| Self { font: font.to_owned(), tenths, bold: bold == "si", italic: italic == "si" })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub is_dark: bool,
    pub shows_side: bool,
    /// Panel derecho, con lo insertado.
    pub shows_elements: bool,
    pub recent: Vec<Recent>,
    /// Idioma de la interfaz, dentro de [`i18n::LANGUAGES`].
    pub language: usize,
    /// Idiomas que busca el reconocimiento de texto.
    pub ocr: Vec<String>,
    /// Último sello usado, para no volver a escribirlo.
    pub seal: Option<Draft>,
    pub letter: Letter,
    /// Preguntar al abrir si hay una versión nueva.
    pub checks_updates: bool,
    /// Escala de las medidas, si ya se eligió.
    pub scale: Option<Scale>,
    /// Preguntas guardadas para el asistente; `None` si nunca se cambiaron las que propone el programa.
    pub questions: Option<Vec<String>>,
    /// Última versión nueva que ya se anunció con un cuadro.
    pub announced: String,
    /// Versión que se abrió la última vez.
    pub version: String,
    /// Lo que estaba abierto al cerrar, y si se abre solo al empezar.
    pub session: Vec<PathBuf>,
    pub reopens: bool,
    /// Esta ventana es la segunda: lo que quedó abierto lo recuerda la primera.
    pub is_second: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            is_dark: false,
            shows_side: true,
            shows_elements: true,
            recent: Vec::new(),
            language: 0,
            ocr: default_ocr(),
            seal: None,
            letter: Letter::default(),
            checks_updates: true,
            scale: None,
            questions: None,
            announced: String::new(),
            version: String::new(),
            session: Vec::new(),
            reopens: false,
            is_second: false,
        }
    }
}

fn seal(s: &mut Settings) -> &mut Draft {
    s.seal.get_or_insert_default()
}

fn default_ocr() -> Vec<String> {
    ["spa", "eng"].map(str::to_owned).to_vec()
}

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("APPDATA")?).join("RustPDF").join("ajustes.txt"))
}

impl Settings {
    pub fn load() -> Self {
        file().and_then(|f| fs::read_to_string(f).ok()).map(|s| Self::parse(&s)).unwrap_or_default()
    }

    /// Las preferencias no son críticas: si no se pueden guardar, se sigue sin avisar.
    pub fn save(&self) {
        if let Some(file) = file() {
            let _ = file.parent().map(fs::create_dir_all);
            let mut now = self.clone();
            if self.is_second {
                now.session = Self::load().session;
            }
            let _ = fs::write(file, now.format());
        }
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match key {
                "tema" => s.is_dark = value == "oscuro",
                "panel" => s.shows_side = value == "si",
                "elementos" => s.shows_elements = value == "si",
                "reciente" => {
                    if let Some((page, path)) = value.split_once('|') {
                        s.recent.push(Recent { path: path.into(), page: page.parse().unwrap_or(0) });
                    }
                }
                "idioma" => s.language = i18n::index(value),
                "ocr" => {
                    // Se pasan a otro programa: solo códigos de letras.
                    let is_code = |c: &&str| !c.is_empty() && c.len() < 12 && c.bytes().all(|b| b.is_ascii_lowercase());
                    let codes: Vec<String> = value.split('+').filter(is_code).map(str::to_owned).collect();
                    if !codes.is_empty() {
                        s.ocr = codes;
                    }
                }
                "actualizaciones" => s.checks_updates = value != "no",
                "pregunta" => {
                    // Una línea vacía recuerda que se quitaron todas.
                    let list = s.questions.get_or_insert_default();
                    if !value.is_empty() && list.len() < MAX_QUESTIONS {
                        list.push(value.to_owned());
                    }
                }
                "anunciada" => s.announced = value.to_owned(),
                "abierto" if s.session.len() < MAX_SESSION => s.session.push(value.into()),
                "reabrir" => s.reopens = value == "si",
                "version" => s.version = value.to_owned(),
                "medida" => {
                    s.scale = value.split_once('|').and_then(|(ratio, unit)| {
                        let unit = UNITS.iter().position(|u| u.0 == unit)?;
                        Some(Scale { ratio: crate::measure::parse(ratio)?, unit })
                    });
                }
                "letra" => s.letter = Letter::parse(value).unwrap_or_default(),
                "sello_texto" => seal(&mut s).title = value.to_owned(),
                "sello_oficina" => seal(&mut s).office = value.to_owned(),
                "sello_responsable" => seal(&mut s).person = value.to_owned(),
                "sello_numero" => seal(&mut s).number = value.to_owned(),
                "sello_fecha" => seal(&mut s).has_date = value == "si",
                "sello_color" => seal(&mut s).color = value.parse().unwrap_or(0).min(COLORS.len() - 1),
                _ => {}
            }
        }
        s.recent.truncate(MAX_RECENT);
        s
    }

    fn format(&self) -> String {
        let mut out = format!(
            "tema={}\npanel={}\n",
            if self.is_dark { "oscuro" } else { "claro" },
            if self.shows_side { "si" } else { "no" }
        );
        let language = i18n::LANGUAGES[self.language.min(i18n::LANGUAGES.len() - 1)].0;
        out.push_str(&format!("idioma={language}\nocr={}\n", self.ocr.join("+")));
        let checks = if self.checks_updates { "si" } else { "no" };
        out.push_str(&format!("actualizaciones={checks}\nanunciada={}\nversion={}\n", self.announced, self.version));
        let yes = |on| if on { "si" } else { "no" };
        let Letter { font, tenths, bold, italic } = &self.letter;
        out.push_str(&format!("letra={tenths}|{}|{}|{font}\n", yes(*bold), yes(*italic)));
        if let Some(scale) = self.scale {
            out.push_str(&format!("medida={}|{}\n", scale.ratio, UNITS[scale.unit.min(UNITS.len() - 1)].0));
        }
        if let Some(questions) = &self.questions {
            let empty = [String::new()];
            for q in if questions.is_empty() { &empty } else { questions.as_slice() } {
                out.push_str(&format!("pregunta={}\n", q.replace(['\r', '\n'], " ")));
            }
        }
        for (key, value) in self.seal.iter().flat_map(|s| {
            [
                ("sello_texto", s.title.clone()),
                ("sello_oficina", s.office.clone()),
                ("sello_responsable", s.person.clone()),
                ("sello_numero", s.number.clone()),
                ("sello_fecha", if s.has_date { "si" } else { "no" }.to_owned()),
                ("sello_color", s.color.to_string()),
            ]
        }) {
            // Un salto de línea pegado dentro de un campo crearía otra entrada.
            out.push_str(&format!("{key}={}\n", value.replace(['\r', '\n'], " ")));
        }
        out.push_str(&format!("reabrir={}\nelementos={}\n", yes(self.reopens), yes(self.shows_elements)));
        for path in self.session.iter().take(MAX_SESSION) {
            out.push_str(&format!("abierto={}\n", path.display()));
        }
        for r in &self.recent {
            out.push_str(&format!("reciente={}|{}\n", r.page, r.path.display()));
        }
        out
    }

    /// Página en la que se dejó un documento.
    pub fn last_page(&self, path: &Path) -> usize {
        self.recent.iter().find(|r| r.path == path).map_or(0, |r| r.page)
    }

    /// Pone un documento el primero de los recientes.
    pub fn remember(&mut self, path: &Path, page: usize) {
        self.recent.retain(|r| r.path != path);
        self.recent.insert(0, Recent { path: path.to_owned(), page });
        self.recent.truncate(MAX_RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_limits_recent_files() {
        let mut s =
            Settings { is_dark: true, shows_side: false, shows_elements: false, language: 1, ..Settings::default() };
        s.ocr = vec!["spa".into(), "que".into()];
        (s.checks_updates, s.announced, s.version) = (false, "1.5.0".into(), "1.4.0".into());
        s.seal = Some(Draft { office: "Mesa de Partes = Ñ".into(), number: "0099".into(), ..Draft::default() });
        for i in 0..20 {
            s.remember(Path::new(&format!("C:\\año | {i}.pdf")), i);
        }
        s.remember(Path::new("C:\\año | 15.pdf"), 7);
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.last_page(Path::new("C:\\año | 15.pdf")), 7);
        s.letter = Letter { font: "Segoe Print".into(), tenths: 145, bold: true, italic: false };
        s.questions = Some(vec!["¿Quién firma = y cuándo?".into(), "Resume".into()]);
        assert_eq!(Settings::parse(&s.format()), s);
        (s.reopens, s.session) = (true, vec!["C:\\a = b\\uno.pdf".into(), "D:\\dos.pdf".into()]);
        s.questions = Some(Vec::new());
        assert_eq!(Settings::parse(&s.format()), s);
        assert_eq!(Settings::parse("basura\ntema\nocr=../x+--y\nletra=0|si|no|\nletra=9"), Settings::default());
    }
}
