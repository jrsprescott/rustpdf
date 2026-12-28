//! Carpeta vigilada: aplica una tarea a cada archivo que llega, mientras el programa está abierto.
//!
//! Los originales no se tocan. Los resultados van a la subcarpeta «Procesados».

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use crate::batch::{self, Task, Tools};

const OUTPUT: &str = "Procesados";

/// Vigilancia en marcha; se detiene al soltarla.
pub struct Watch {
    pub folder: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Tamaño y fecha de un archivo: si no cambian, ya terminó de copiarse.
type Stamp = (u64, Option<SystemTime>);

/// Nadie lo tiene abierto para escribir: el escáner ya lo soltó.
fn is_free(path: &Path) -> bool {
    const FILE_SHARE_READ: u32 = 1;
    OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path).is_ok()
}

/// Lo que se sabe de cada archivo entre una mirada y la siguiente.
#[derive(Default)]
struct Seen {
    waiting: HashMap<PathBuf, Stamp>,
    done: HashMap<PathBuf, Stamp>,
}

impl Seen {
    /// Archivos listos: iguales que en la mirada anterior y aún sin procesar.
    fn ready(&mut self, now: Vec<(PathBuf, Stamp)>) -> Vec<(PathBuf, Stamp)> {
        let pending = now.into_iter().filter(|(p, s)| self.done.get(p) != Some(s));
        let (ready, waiting): (Vec<_>, Vec<_>) =
            pending.partition(|(p, s)| self.waiting.get(p) == Some(s) && is_free(p));
        self.waiting = waiting.into_iter().collect();
        ready
    }
}

fn look(folder: &Path, task: Task) -> Vec<(PathBuf, Stamp)> {
    // Si la carpeta de red se desconecta, se vuelve a intentar en la próxima mirada.
    let files = batch::inputs(folder, task).unwrap_or_default();
    files
        .into_iter()
        .filter_map(|p| {
            let m = fs::metadata(&p).ok()?;
            Some((p, (m.len(), m.modified().ok())))
        })
        .collect()
}

/// Empieza a vigilar. `tell` recibe un aviso por cada archivo procesado.
/// Lo que ya estaba en la carpeta no se procesa.
pub fn start(folder: PathBuf, task: Task, dll: PathBuf, ocr: PathBuf, tell: impl Fn(String) + Send + 'static) -> Watch {
    const PERIOD: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
    let stop = Arc::new(AtomicBool::new(false));
    let watch = Watch { folder: folder.clone(), stop: Arc::clone(&stop) };
    let mut seen = Seen { done: look(&folder, task).into_iter().collect(), ..Seen::default() };
    thread::spawn(move || {
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &stop, report: &|_, _, _| {} };
        let output = folder.join(OUTPUT);
        while !stop.load(Ordering::Relaxed) {
            thread::sleep(PERIOD);
            for (path, stamp) in seen.ready(look(&folder, task)) {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let made = fs::create_dir_all(&output).map_err(|e| e.to_string());
                let result = made.and_then(|()| batch::one_file(&tools, &path, task, &output));
                // Aunque falle, no se repite sin fin: solo si el archivo cambia.
                seen.done.insert(path, stamp);
                tell(match result {
                    Ok(()) => format!("Carpeta vigilada: «{name}» listo"),
                    Err(e) => format!("Carpeta vigilada: «{name}» no se pudo procesar. {e}"),
                });
            }
        }
    });
    watch
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{TEST_LOCK, test_dll};
    use std::sync::mpsc;

    #[test]
    fn processes_only_what_arrives() {
        let _guard = TEST_LOCK.lock();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let folder = std::env::temp_dir().join(format!("rustpdf-vigila-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        fs::copy(&source, folder.join("viejo.pdf")).expect("se copia");
        let (tx, rx) = mpsc::channel();
        let tell = move |text| {
            let _ = tx.send(text);
        };
        let watch = start(folder.clone(), Task::ToText, test_dll(), PathBuf::new(), tell);
        fs::copy(&source, folder.join("nuevo.pdf")).expect("se copia");
        let text = rx.recv_timeout(Duration::from_secs(20)).expect("avisa");
        assert_eq!(text, "Carpeta vigilada: «nuevo.pdf» listo");
        assert!(rx.recv_timeout(Duration::from_secs(3)).is_err(), "no se repite");
        assert!(folder.join("Procesados/nuevo.txt").exists() && !folder.join("Procesados/viejo.txt").exists());
        drop(watch);
        fs::remove_dir_all(&folder).expect("se limpia");
    }
}
