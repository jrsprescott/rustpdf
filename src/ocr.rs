//! Reconocimiento de texto con el Tesseract que acompaña al programa.

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::{env, thread};

use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

use crate::pdfium::OcrWord;
use crate::raster::Gray;
use crate::text::Rect;

/// Resolución recomendada por Tesseract.
pub const DPI: f64 = 300.0;
/// Confianza mínima (0 a 100) para aceptar una palabra.
const MIN_CONFIDENCE: f32 = 30.0;

/// Páginas que conviene reconocer a la vez: Tesseract usa un núcleo por página.
pub fn parallel() -> usize {
    const MAX: usize = 4;
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, MAX))
}

/// Carpeta `ocr` junto al programa.
pub fn folder() -> PathBuf {
    env::current_exe().map(|p| p.with_file_name("ocr")).unwrap_or_default()
}

/// Carpeta de los datos, si no es la del programa, e idiomas unidos con `+`. Vacío: español e inglés.
static LANGUAGES: Mutex<(Option<PathBuf>, String)> = Mutex::new((None, String::new()));

pub fn set_languages(folder: Option<PathBuf>, codes: &str) {
    *LANGUAGES.lock().expect("nadie falla mientras lo usa") = (folder, codes.to_owned());
}

/// Reconoce una página dibujada en BGRX. Si el papel salió gris o con sombras, antes lo blanquea.
pub fn recognize(folder: &Path, pixels: &[u32], width: usize, height: usize) -> Result<Vec<OcrWord>, String> {
    let mut image = Gray::from_bgrx(pixels, width, height).ok_or("La página no se puede dibujar.")?;
    if image.has_dirty_paper() {
        image = image.whitened();
    }
    Ok(parse(&read(folder, &image)?, width as f32, height as f32, MIN_CONFIDENCE))
}

/// Letras de las palabras leídas sin dudar: mide si la página está del derecho.
pub fn certain_letters(folder: &Path, image: &Gray) -> Result<usize, String> {
    /// Con la hoja girada también se «leen» palabras, pero con poca confianza.
    const SURE: f32 = 85.0;
    let words = parse(&read(folder, image)?, image.w as f32, image.h as f32, SURE);
    let letters = |w: &OcrWord| w.text.chars().filter(|c| c.is_alphabetic()).count();
    Ok(words.iter().map(letters).filter(|&n| n >= 3).sum())
}

/// Pasa una imagen por Tesseract y devuelve su tabla de palabras.
fn read(folder: &Path, gray: &Gray) -> Result<String, String> {
    // PGM: formato de grises sin compresión que Tesseract lee sin bibliotecas extra.
    let mut image = format!("P5\n{} {}\n255\n", gray.w, gray.h).into_bytes();
    image.extend_from_slice(&gray.data);
    let (data, codes) = LANGUAGES.lock().expect("nadie falla mientras lo usa").clone();
    let mut child = Command::new(folder.join("tesseract.exe"))
        .args(["stdin", "stdout", "--tessdata-dir"])
        .arg(data.as_deref().unwrap_or(folder))
        .args(["-l", if codes.is_empty() { "spa+eng" } else { &codes }, "--dpi", "300", "-c", "tessedit_create_tsv=1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .spawn()
        .map_err(|e| format!("No se encontró el reconocimiento de texto (carpeta «ocr»): {e}"))?;
    let mut stdin = child.stdin.take().ok_or("No se pudo iniciar el reconocimiento.")?;
    // Se escribe desde otro hilo para no bloquearse si Tesseract responde antes de leerlo todo.
    let writer = thread::spawn(move || stdin.write_all(&image));
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    // Si falló la escritura, el código de salida ya lo refleja.
    let _ = writer.join();
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Falló el reconocimiento: {}", detail.lines().last().unwrap_or("sin detalle")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse(tsv: &str, width: f32, height: f32, min: f32) -> Vec<OcrWord> {
    tsv.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            let [level, _, _, _, _, _, x, y, w, h, confidence, text] = f[..] else { return None };
            let text = text.trim();
            if level != "5" || text.is_empty() || confidence.parse::<f32>().ok()? < min {
                return None;
            }
            let [x, y, w, h] = [x, y, w, h].map(|v| v.parse::<f32>().unwrap_or(0.0));
            let rect = Rect { x0: x / width, y0: y / height, x1: (x + w) / width, y1: (y + h) / height };
            (!rect.is_empty()).then(|| OcrWord { rect, text: text.to_owned() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Library, Purpose, Region, TEST_LOCK, test_dll};

    #[test]
    fn reads_the_table_and_drops_noise() {
        let tsv = "level\tpage\n5\t1\t1\t1\t1\t1\t100\t200\t50\t20\t96.5\tAño\n5\t1\t1\t1\t1\t2\t1\t1\t5\t5\t3\t~\n";
        let words = parse(tsv, 1000.0, 1000.0, MIN_CONFIDENCE);
        assert_eq!(words.len(), 1);
        assert_eq!((words[0].text.as_str(), words[0].rect.x0), ("Año", 0.1));
    }

    /// Una fotocopia con sombra debe leerse igual de bien.
    #[test]
    fn reads_a_shaded_copy() {
        let _guard = TEST_LOCK.lock();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let doc = Library::load(&test_dll())
            .and_then(|l| l.open(&root.join("tests/fixtures/basico.pdf"), None))
            .expect("el PDF es válido");
        let region = doc.region_at(0, 200.0).expect("hay página");
        let (w, h) = (region.w as usize, region.h as usize);
        let mut pixels = doc.render(region, Purpose::Print).expect("se dibuja");
        for (i, p) in pixels.iter_mut().enumerate() {
            let light = 225 - (i % w * 130 / w) as u32;
            let gray = (*p & 0xFF) * light / 255;
            *p = gray << 16 | gray << 8 | gray;
        }
        let words = recognize(&root.join("vendor/ocr"), &pixels, w, h).expect("reconoce");
        let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(text.contains("Análisis clínico") && text.contains("Línea 20: texto de ejemplo"), "{text}");
    }

    #[test]
    #[ignore = "necesita la carpeta dist/ocr"]
    fn recognizes_spanish() {
        let _guard = TEST_LOCK.lock();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let doc = Library::load(&test_dll())
            .and_then(|l| l.open(&root.join("tests/fixtures/basico.pdf"), None))
            .expect("el PDF es válido");
        let (w, h) = (2479, 3508);
        let region = Region { page: 0, full: (w, h), x: 0, y: 0, w, h, rotation: 0 };
        let pixels = doc.render(region, Purpose::Screen).expect("se dibuja");
        let words = recognize(&root.join("dist/ocr"), &pixels, w as usize, h as usize).expect("reconoce");
        let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        println!("{text}");
        assert!(text.contains("Análisis clínico") && text.contains("Línea 20: texto de ejemplo para seleccionar"));
    }
}
