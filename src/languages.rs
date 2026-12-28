//! Idiomas del reconocimiento de texto. Español e inglés vienen con el programa; los demás los descarga quien los
//! necesite, desde el repositorio oficial de Tesseract.

use std::path::{Path, PathBuf};
use std::{env, fs};

use crate::{download, ocr};

pub struct Language {
    pub code: &'static str,
    pub name: &'static str,
    /// Bytes de la descarga; cero en los que vienen incluidos.
    pub size: u64,
    /// Huella del archivo publicado: si no coincide, no se usa.
    sha256: &'static str,
}

const fn language(code: &'static str, name: &'static str, size: u64, sha256: &'static str) -> Language {
    Language { code, name, size, sha256 }
}

/// Versión fija de los datos oficiales, para que las huellas no cambien.
const SOURCE: &str =
    "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/87416418657359cb625c412a48b6e1d6d41c29bd";

/// Los más comunes. Para añadir otro basta una línea con su tamaño y su huella, siempre que `add_ocr` conserve su
/// alfabeto: con árabe, hebreo, chino, japonés y coreano el texto guardado no se puede buscar.
pub static LANGUAGES: [Language; 12] = [
    language("spa", "Español", 0, ""),
    language("eng", "Inglés", 0, ""),
    language("que", "Quechua", 5_026_336, "9a3f78b010254ae237a7ca89e65e6d0c349221e437ac1575df1877e63a76bf57"),
    language("por", "Portugués", 1_982_756, "c4932b937207a9514b7514d518b931a99938c02a28a5a5a553f8599ed58b7deb"),
    language("fra", "Francés", 1_130_365, "ced037562e8c80c13122dece28dd477d399af80911a28791a66a63ac1e3445ca"),
    language("ita", "Italiano", 2_701_314, "b8f89e1e785118dac4d51ae042c029a64edb5c3ee42ef73027a6d412748d8827"),
    language("deu", "Alemán", 1_525_436, "19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d"),
    language("cat", "Catalán", 1_146_012, "250db73cd5b380d2798581295dc12f20d0828cdb335a65d833d12dfdbf57117d"),
    language("nld", "Neerlandés", 6_050_296, "ced0e5e046a84c908a6aa7accbef9a232c4a5d9a8276691b81c6ee64d02963f6"),
    language("pol", "Polaco", 4_765_518, "c4476cdbc0e33d898d32345122b7be1cbf85ace15f920f06c7714756e1ef79b2"),
    language("ron", "Rumano", 2_376_323, "9adfde6b51ba4b97efd10ea37c3070fd3fc2bad7815e81f5c3c198cd96216cc9"),
    language("rus", "Ruso", 3_861_738, "e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225"),
];

/// Carpeta de los descargados, propia de cada usuario.
fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("RustPDF").join("idiomas"))
}

fn file(folder: &Path, code: &str) -> PathBuf {
    folder.join(format!("{code}.traineddata"))
}

/// Está junto al programa o entre los descargados.
pub fn is_installed(code: &str) -> bool {
    [Some(ocr::folder()), folder()].into_iter().flatten().any(|f| file(&f, code).is_file())
}

/// Bytes que faltan por descargar para usar estos idiomas.
pub fn missing_size(codes: &[String]) -> u64 {
    LANGUAGES.iter().filter(|l| codes.iter().any(|c| c == l.code) && !is_installed(l.code)).map(|l| l.size).sum()
}

/// Descarga los que falten. `report` recibe los bytes hechos y el total, y puede cancelar.
///
/// # Errors
///
/// Si falla la conexión o el archivo no es el publicado.
pub fn install(codes: &[String], report: &dyn Fn(u64, u64) -> Result<(), String>) -> Result<(), String> {
    let folder = folder().ok_or("No se encontró la carpeta del usuario.")?;
    let total = missing_size(codes);
    let mut before = 0;
    for l in LANGUAGES.iter().filter(|l| codes.iter().any(|c| c == l.code) && !is_installed(l.code)) {
        let url = format!("{SOURCE}/{}.traineddata", l.code);
        download::to_file(&url, l.size, l.sha256, &file(&folder, l.code), &|done| report(before + done, total))?;
        before += l.size;
    }
    Ok(())
}

/// Elige los idiomas del reconocimiento. Los que ya no están instalados se omiten.
///
/// # Errors
///
/// Si no se pueden reunir los datos en una carpeta.
pub fn activate(codes: &[String]) -> Result<(), String> {
    let present: Vec<&str> = codes.iter().map(String::as_str).filter(|c| is_installed(c)).collect();
    let bundled = ocr::folder();
    if present.is_empty() || present.iter().all(|c| file(&bundled, c).is_file()) {
        ocr::set_languages(None, &present.join("+"));
        return Ok(());
    }
    // Tesseract solo admite una carpeta: los incluidos que hagan falta se copian junto a los descargados.
    let folder = folder().ok_or("No se encontró la carpeta del usuario.")?;
    for code in &present {
        let target = file(&folder, code);
        if !target.is_file() {
            fs::copy(file(&bundled, code), target).map_err(|e| format!("No se pudo preparar el idioma: {e}"))?;
        }
    }
    ocr::set_languages(Some(folder), &present.join("+"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sound() {
        let mut codes: Vec<&str> = LANGUAGES.iter().map(|l| l.code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), LANGUAGES.len());
        assert!(LANGUAGES[2..].iter().all(|l| l.sha256.len() == 64 && l.size > 100_000));
        assert_eq!(missing_size(&["spa-no-existe".into()]), 0);
    }
}
