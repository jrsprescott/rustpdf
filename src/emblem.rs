//! Logo que acompaña a la firma digital visible. Lo elige cada persona y queda guardado en su perfil.

use std::path::{Path, PathBuf};
use std::{env, fs};

use lopdf::{ObjectId, dictionary};

use crate::convert;
use crate::objects::packed;

/// Lado menor que hace falta para que no se vea borroso, en píxeles.
const MIN: u32 = 64;
/// Lado mayor que se guarda: impreso a su tamaño son unos 600 puntos por pulgada.
const MAX: u32 = 480;
/// Tope del archivo que se elige.
const MAX_FILE: u64 = 20 << 20;

/// Imagen ya reducida, en RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emblem(image::RgbaImage);

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("APPDATA")?).join("RustPDF").join("logo-firma.png"))
}

impl Emblem {
    /// El guardado, si lo hay y se puede leer.
    pub fn saved() -> Option<Self> {
        Self::read(&file()?).ok()
    }

    /// Lee una imagen, la reduce y la deja guardada para las siguientes firmas.
    ///
    /// # Errors
    ///
    /// Si no es una imagen, es demasiado pequeña o no se puede guardar.
    pub fn choose(path: &Path) -> Result<Self, String> {
        let logo = Self::read(path)?;
        let mut png = std::io::Cursor::new(Vec::new());
        logo.0.write_to(&mut png, image::ImageFormat::Png).map_err(|e| format!("No se pudo guardar el logo: {e}"))?;
        let file = file().ok_or("No se encontró la carpeta del usuario.")?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder).map_err(|e| format!("No se pudo guardar el logo: {e}"))?;
        }
        convert::write_file(&file, &png.into_inner())?;
        Ok(logo)
    }

    fn read(path: &Path) -> Result<Self, String> {
        let bad = |e: &dyn std::fmt::Display| format!("No se pudo leer la imagen «{}»: {e}", path.display());
        if fs::metadata(path).map_err(|e| bad(&e))?.len() > MAX_FILE {
            return Err("La imagen del logo es demasiado grande.".into());
        }
        // El lector limita la memoria, así que una imagen maliciosa no puede agotarla.
        let image = image::ImageReader::open(path)
            .and_then(|r| r.with_guessed_format())
            .map_err(|e| bad(&e))?
            .decode()
            .map_err(|e| bad(&e))?;
        if image.width().min(image.height()) < MIN {
            return Err(format!("El logo debe medir al menos {MIN} píxeles por lado."));
        }
        let is_big = image.width().max(image.height()) > MAX;
        let image = if is_big { image.thumbnail(MAX, MAX) } else { image };
        Ok(Self(image.into_rgba8()))
    }

    /// Lo añade al documento. Devuelve el objeto y su ancho dividido entre su alto.
    pub fn embed(&self, pdf: &mut lopdf::Document) -> (ObjectId, f64) {
        let (w, h) = self.0.dimensions();
        let picture = |space: &str| {
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => i64::from(w),
                "Height" => i64::from(h),
                "BitsPerComponent" => 8,
                "ColorSpace" => space,
            }
        };
        let mask = pdf.add_object(packed(picture("DeviceGray"), self.0.pixels().map(|p| p.0[3]).collect()));
        let mut color = picture("DeviceRGB");
        color.set("SMask", mask);
        let pixels = self.0.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2]]).collect();
        (pdf.add_object(packed(color, pixels)), f64::from(w) / f64::from(h.max(1)))
    }

    #[cfg(test)]
    pub fn plain(w: u32, h: u32, color: [u8; 4]) -> Self {
        Self(image::RgbaImage::from_pixel(w, h, image::Rgba(color)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduces_big_images_and_rejects_the_rest() {
        let folder = env::temp_dir().join(format!("rustpdf-logo-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        let save = |name: &str, w, h| {
            let path = folder.join(name);
            Emblem::plain(w, h, [200, 0, 0, 128]).0.save(&path).expect("se guarda");
            path
        };
        let big = Emblem::read(&save("a.png", 1200, 600)).expect("se lee");
        assert_eq!(big.0.dimensions(), (480, 240));
        assert_eq!(big.0.get_pixel(5, 5).0[3], 128, "conserva la transparencia");
        assert!(Emblem::read(&save("b.png", 300, 20)).is_err());
        fs::write(folder.join("c.png"), b"no es una imagen").expect("se escribe");
        assert!(Emblem::read(&folder.join("c.png")).is_err());
        fs::remove_dir_all(&folder).expect("se limpia");
    }
}
