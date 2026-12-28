//! Preferencias por usuario en `%APPDATA%\RustPDF\ajustes.txt`, una por línea.

use std::path::{Path, PathBuf};
use std::{env, fs};

const MAX_RECENT: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    pub path: PathBuf,
    /// Última página leída.
    pub page: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub is_dark: bool,
    pub shows_side: bool,
    pub recent: Vec<Recent>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { is_dark: false, shows_side: true, recent: Vec::new() }
    }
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
            let _ = fs::write(file, self.format());
        }
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match key {
                "tema" => s.is_dark = value == "oscuro",
                "panel" => s.shows_side = value == "si",
                "reciente" => {
                    if let Some((page, path)) = value.split_once('|') {
                        s.recent.push(Recent { path: path.into(), page: page.parse().unwrap_or(0) });
                    }
                }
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
        let mut s = Settings { is_dark: true, shows_side: false, recent: Vec::new() };
        for i in 0..20 {
            s.remember(Path::new(&format!("C:\\año | {i}.pdf")), i);
        }
        s.remember(Path::new("C:\\año | 15.pdf"), 7);
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.last_page(Path::new("C:\\año | 15.pdf")), 7);
        assert_eq!(Settings::parse(&s.format()), s);
        assert_eq!(Settings::parse("basura\ntema"), Settings::default());
    }
}
