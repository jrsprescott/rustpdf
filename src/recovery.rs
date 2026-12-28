//! Copias de seguridad de lo que está sin guardar, para recuperarlo tras un cierre inesperado.
//!
//! Cada documento con cambios tiene un `.pdf` y un `.txt` con la ruta original. El `.txt` queda
//! abierto en exclusiva mientras el programa vive: si se puede abrir, su dueño ya no existe.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};

pub fn folder() -> Option<PathBuf> {
    Some(crate::log::folder()?.join("recuperacion"))
}

/// Copia de un documento abierto. Al soltarla, se borra.
#[derive(Debug)]
pub struct Backup {
    pdf: PathBuf,
    info: PathBuf,
    owner: Option<File>,
}

impl Backup {
    pub fn new(folder: &Path, original: &Path) -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        fs::create_dir_all(folder)?;
        let started = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis());
        let name = format!("{}-{started}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let info = folder.join(format!("{name}.txt"));
        let mut owner = OpenOptions::new().write(true).create_new(true).share_mode(0).open(&info)?;
        owner.write_all(original.to_string_lossy().as_bytes())?;
        Ok(Self { pdf: folder.join(format!("{name}.pdf")), info, owner: Some(owner) })
    }

    pub fn write(&self, data: &[u8]) -> Result<(), String> {
        crate::convert::write_file(&self.pdf, data)
    }
}

impl Drop for Backup {
    fn drop(&mut self) {
        self.owner = None;
        // Si no se llegó a escribir la copia, no hay nada que borrar.
        let _ = fs::remove_file(&self.pdf);
        let _ = fs::remove_file(&self.info);
    }
}

/// Copia que dejó un proceso que ya no existe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    pub pdf: PathBuf,
    pub original: PathBuf,
}

impl Orphan {
    pub fn discard(&self) {
        let _ = fs::remove_file(&self.pdf);
        let _ = fs::remove_file(self.pdf.with_extension("txt"));
    }
}

pub fn orphans(folder: &Path) -> Vec<Orphan> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<Orphan> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .filter_map(|info| {
            let mut original = String::new();
            OpenOptions::new().read(true).share_mode(0).open(&info).ok()?.read_to_string(&mut original).ok()?;
            let orphan = Orphan { pdf: info.with_extension("pdf"), original: original.into() };
            if orphan.pdf.exists() {
                return Some(orphan);
            }
            // Se cerró antes de hacer la primera copia.
            orphan.discard();
            None
        })
        .collect();
    found.sort_by(|a, b| a.pdf.cmp(&b.pdf));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_what_was_left_behind() {
        let folder = std::env::temp_dir().join(format!("rustpdf-recuperacion-{}", process::id()));
        let original = Path::new("C:\\año\\informe.pdf");
        let backup = Backup::new(&folder, original).expect("se crea");
        backup.write(b"%PDF").expect("se escribe");
        assert_eq!(orphans(&folder), [], "su dueño sigue vivo");
        // Un cierre inesperado suelta los archivos sin borrarlos.
        let mut backup = std::mem::ManuallyDrop::new(backup);
        backup.owner = None;
        let found = orphans(&folder);
        assert_eq!(found, [Orphan { pdf: backup.pdf.clone(), original: original.into() }]);
        found[0].discard();
        assert_eq!(orphans(&folder), []);
        let clean = Backup::new(&folder, original).expect("se crea");
        clean.write(b"%PDF").expect("se escribe");
        drop(clean);
        assert_eq!(fs::read_dir(&folder).expect("existe").count(), 0, "un cierre normal no deja restos");
        fs::remove_dir(&folder).expect("se limpia");
    }
}
