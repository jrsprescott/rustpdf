//! Firmas que cada persona guarda para reutilizarlas, en `%APPDATA%\RustPDF\firmas`.
//!
//! Windows las cifra para el usuario actual (DPAPI): otra cuenta u otro equipo no puede leerlas.

use std::path::{Path, PathBuf};
use std::{env, fs, ptr, slice};

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

use crate::pdfium::Image;

pub const MAX_SAVED: usize = 4;

type Strokes = Vec<Vec<(f32, f32)>>;

/// Lo que se puede colocar con un clic.
#[derive(Debug, Clone, PartialEq)]
pub enum Stamp {
    Image(Image),
    /// Trazos en 0..1 de su recuadro, y ancho dividido entre alto.
    Ink(Strokes, f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    file: PathBuf,
    pub stamp: Stamp,
}

pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("APPDATA")?).join("RustPDF").join("firmas"))
}

/// Cifra o descifra con la cuenta de Windows del usuario.
pub fn seal_for_user(data: &[u8], decrypt: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: u32::try_from(data.len()).ok()?, pbData: data.as_ptr().cast_mut() };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: ptr::null_mut() };
    let none = ptr::null_mut();
    // SAFETY: Windows solo lee `input`; el bloque devuelto se copia y se libera una vez.
    unsafe {
        let ok = if decrypt {
            CryptUnprotectData(&input, none, ptr::null(), ptr::null(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let copy = slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Some(copy)
    }
}

fn to_bytes(stamp: &Stamp) -> Option<Vec<u8>> {
    match stamp {
        Stamp::Image(Image::Jpeg { data, .. }) => Some(data.clone()),
        Stamp::Image(Image::Pixels { data, width, height }) => {
            let mut rgba = image::RgbaImage::from_raw(*width, *height, data.clone())?;
            rgba.pixels_mut().for_each(|p| p.0.swap(0, 2));
            let mut out = std::io::Cursor::new(Vec::new());
            rgba.write_to(&mut out, image::ImageFormat::Png).ok()?;
            Some(out.into_inner())
        }
        Stamp::Ink(strokes, aspect) => {
            let mut text = format!("trazos {aspect}\n");
            for s in strokes {
                text.push_str(&s.iter().map(|(x, y)| format!("{x},{y}")).collect::<Vec<_>>().join(" "));
                text.push('\n');
            }
            Some(text.into_bytes())
        }
    }
}

fn from_bytes(data: &[u8]) -> Option<Stamp> {
    let Some(text) = data.strip_prefix(b"trazos ") else {
        return crate::convert::decode_image(data).ok().map(Stamp::Image);
    };
    let mut lines = std::str::from_utf8(text).ok()?.lines();
    let aspect: f32 = lines.next()?.parse().ok().filter(|a: &f32| a.is_finite() && *a > 0.0)?;
    let point = |p: &str| {
        let (x, y) = p.split_once(',')?;
        let p: (f32, f32) = (x.parse().ok()?, y.parse().ok()?);
        ((0.0..=1.001).contains(&p.0) && (0.0..=1.001).contains(&p.1)).then_some(p)
    };
    let strokes = lines.map(|l| l.split(' ').map(point).collect()).collect::<Option<Strokes>>()?;
    (!strokes.is_empty()).then_some(Stamp::Ink(strokes, aspect))
}

/// Firmas guardadas, de la más reciente a la más antigua.
pub fn load(folder: &Path) -> Vec<Saved> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<PathBuf> =
        entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "firma")).collect();
    files.sort();
    files
        .into_iter()
        .rev()
        .filter_map(|file| Some(Saved { stamp: from_bytes(&seal_for_user(&fs::read(&file).ok()?, true)?)?, file }))
        .take(MAX_SAVED)
        .collect()
}

/// Guarda una firma y descarta la más antigua si se pasa del máximo.
pub fn save(folder: &Path, stamp: &Stamp) -> Result<(), String> {
    let failed = || "No se pudo guardar la firma.".to_owned();
    let saved = load(folder);
    if saved.iter().any(|s| s.stamp == *stamp) {
        return Ok(());
    }
    let data = to_bytes(stamp).and_then(|d| seal_for_user(&d, false)).ok_or_else(failed)?;
    fs::create_dir_all(folder).map_err(|_| failed())?;
    let name = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_micros());
    crate::convert::write_file(&folder.join(format!("{name:020}.firma")), &data)?;
    saved.iter().skip(MAX_SAVED - 1).for_each(Saved::remove);
    Ok(())
}

impl Saved {
    pub fn remove(&self) {
        let _ = fs::remove_file(&self.file);
    }
}

/// Imagen reducida sobre fondo blanco para el cuadro de firmas: píxeles, ancho y alto.
pub fn preview(image: &Image) -> Option<(Vec<u32>, i32, i32)> {
    const SIZE: (u32, u32) = (240, 110);
    let full = match image {
        Image::Jpeg { data, .. } => image::load_from_memory(data).ok()?,
        Image::Pixels { data, width, height } => {
            let mut rgba = image::RgbaImage::from_raw(*width, *height, data.clone())?;
            rgba.pixels_mut().for_each(|p| p.0.swap(0, 2));
            image::DynamicImage::from(rgba)
        }
    };
    let small = full.thumbnail(SIZE.0, SIZE.1).into_rgba8();
    let pixels = small.pixels().map(|p| {
        let [r, g, b, a] = p.0.map(u32::from);
        let over = |c: u32| (c * a + 255 * (255 - a)) / 255;
        over(r) << 16 | over(g) << 8 | over(b)
    });
    Some((pixels.collect(), small.width() as i32, small.height() as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_encrypted_and_forgets() {
        let folder = env::temp_dir().join(format!("rustpdf-firmas-{}", std::process::id()));
        let ink = Stamp::Ink(vec![vec![(0.0, 0.25), (1.0, 0.5)], vec![(0.5, 0.0), (0.5, 1.0)]], 2.5);
        let image = Stamp::Image(Image::Pixels { data: [10, 20, 30, 40].repeat(6), width: 3, height: 2 });
        assert_eq!(load(&folder), []);
        for s in [&ink, &image, &ink] {
            save(&folder, s).expect("se guarda");
        }
        let saved = load(&folder);
        assert_eq!(saved.iter().map(|s| &s.stamp).collect::<Vec<_>>(), [&image, &ink], "sin repetir");
        let raw = fs::read(&saved[1].file).expect("se lee");
        assert!(!raw.windows(6).any(|w| w == b"trazos"), "debe estar cifrada");
        for i in 0..5 {
            save(&folder, &Stamp::Ink(vec![vec![(0.0, 0.0), (1.0, 1.0)]], 1.0 + i as f32)).expect("se guarda");
        }
        let saved = load(&folder);
        assert_eq!((saved.len(), fs::read_dir(&folder).expect("existe").count()), (MAX_SAVED, MAX_SAVED));
        saved.iter().for_each(Saved::remove);
        fs::remove_dir(&folder).expect("se limpia");
        assert!(from_bytes(b"trazos 1\n5,5 1,1").is_none() && from_bytes(b"basura").is_none());
    }
}
