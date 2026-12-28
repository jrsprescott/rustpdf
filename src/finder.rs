//! Búsqueda de un texto en todos los PDF de una carpeta y sus subcarpetas.

use std::fs;
use std::path::{Path, PathBuf};

use crate::batch::{Held, Tools, load};
use crate::convert::extension;
use crate::i18n::tr;
use crate::pdfium::PdfError;

/// Archivo con el texto buscado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub hits: usize,
    /// Primera página donde aparece, desde 0.
    pub page: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Results {
    pub query: String,
    /// De más a menos coincidencias.
    pub found: Vec<Found>,
    pub searched: usize,
    /// Con páginas escaneadas sin texto, que hay que reconocer antes.
    pub without_text: usize,
    /// No se pudieron abrir: con contraseña, dañados o sin permiso.
    pub unreadable: usize,
    /// Subcarpetas a las que no se pudo entrar.
    pub skipped_folders: usize,
    /// Había demasiados archivos y no se miraron todos.
    pub was_truncated: bool,
    pub was_cancelled: bool,
}

impl Results {
    /// Lo que no se pudo revisar, para no dar por completo un resultado que no lo es.
    pub fn pending(&self) -> String {
        let mut text = String::new();
        if self.without_text > 0 {
            text.push_str(&tr(&format!(". {} con páginas escaneadas sin texto: reconócelo antes", self.without_text)));
        }
        if self.unreadable > 0 {
            text.push_str(&tr(&format!(". {} no se pudieron abrir", self.unreadable)));
        }
        if self.skipped_folders > 0 {
            text.push_str(&tr(&format!(". {} subcarpetas sin permiso", self.skipped_folders)));
        }
        if self.was_truncated {
            text.push_str(&tr(". Hay más archivos de los que se pueden revisar: elige una carpeta más concreta"));
        }
        if self.was_cancelled && !self.found.is_empty() {
            text.push_str(&tr(". Búsqueda cancelada antes de terminar"));
        }
        text
    }
}

/// PDF de una carpeta y sus subcarpetas. No sigue enlaces, que podrían dar vueltas.
fn documents(folder: &Path, tools: &Tools<'_>, results: &mut Results) -> Vec<PathBuf> {
    /// Más archivos harían la espera interminable: conviene elegir una carpeta más concreta.
    const MAX_FILES: usize = 20_000;
    let (mut out, mut stack) = (Vec::new(), vec![folder.to_owned()]);
    while let Some(folder) = stack.pop() {
        if !tools.is_active() {
            break;
        }
        // Una subcarpeta sin permiso no impide buscar en las demás.
        let Ok(entries) = fs::read_dir(folder) else {
            results.skipped_folders += 1;
            continue;
        };
        for entry in entries.flatten() {
            if out.len() >= MAX_FILES {
                results.was_truncated = true;
                return out;
            }
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() && extension(&entry.path()) == "pdf" {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    out
}

/// Busca `query` sin distinguir mayúsculas ni tildes.
///
/// # Errors
///
/// Si la carpeta no tiene ningún PDF o PDFium no carga.
pub fn search(tools: &Tools<'_>, folder: &Path, query: &str) -> Result<Results, String> {
    let mut results = Results { query: query.to_owned(), ..Results::default() };
    let files = documents(folder, tools, &mut results);
    if files.is_empty() {
        return Err("La carpeta no tiene archivos PDF.".into());
    }
    let library = load(tools)?;
    for (i, path) in files.iter().enumerate() {
        if !tools.is_active() {
            results.was_cancelled = true;
            break;
        }
        (tools.report)("Buscando en la carpeta", i, files.len());
        results.searched += 1;
        let opened = Held::new(|| library.open(path, None).map_err(|e: PdfError| e.to_string()));
        let Ok(mut doc) = opened else {
            results.unreadable += 1;
            continue;
        };
        let (mut hits, mut first, mut is_scan) = (0, None, false);
        for page in 0..doc.with(|d| d.page_count()) {
            if !tools.is_active() {
                break;
            }
            let Ok(text) = doc.with(|d| d.text(page)) else { continue };
            is_scan |= text.chars.is_empty() && doc.with(|d| d.images(page).is_ok_and(|i| !i.is_empty()));
            let count = text.find(query).len();
            if count > 0 {
                hits += count;
                first.get_or_insert(page);
            }
        }
        if let Some(page) = first {
            results.found.push(Found { path: path.clone(), hits, page });
        }
        results.without_text += usize::from(is_scan);
    }
    results.found.sort_by(|a, b| b.hits.cmp(&a.hits).then_with(|| a.path.cmp(&b.path)));
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{TEST_LOCK, test_dll};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn finds_text_in_subfolders() {
        let _guard = TEST_LOCK.lock();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let folder = std::env::temp_dir().join(format!("rustpdf-busca-{}", std::process::id()));
        fs::create_dir_all(folder.join("año 2026")).expect("se crea");
        fs::copy(root.join("basico.pdf"), folder.join("año 2026/informe.PDF")).expect("se copia");
        fs::copy(root.join("clave.pdf"), folder.join("clave.pdf")).expect("se copia");
        fs::write(folder.join("roto.pdf"), "nada").expect("se escribe");
        let (dll, ocr, cancel) = (test_dll(), PathBuf::new(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let results = search(&tools, &folder, "ANALISIS CLINICO").expect("busca");
        assert_eq!((results.searched, results.unreadable, results.found.len()), (3, 2, 1));
        assert!(results.found[0].path.ends_with("informe.PDF") && results.found[0].hits > 0);
        assert!(search(&tools, &folder, "palabra inexistente").expect("busca").found.is_empty());
        assert!(search(&tools, &root.join("no-existe"), "x").is_err());
        fs::remove_dir_all(&folder).expect("se limpia");
    }
}
