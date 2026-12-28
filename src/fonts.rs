//! Fuentes de Windows y, si falta alguna, descarga desde Google Fonts.

use std::path::PathBuf;
use std::{env, fs, ptr};

use windows_sys::Win32::Graphics::Gdi::{
    AddFontResourceW, CreateCompatibleDC, CreateFontW, DeleteDC, DeleteObject, GetFontData, GetTextFaceW, SelectObject,
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};

use crate::download::{self, Failure};
use crate::pdfium::{Family, TextStyle};
use crate::wide;

const GDI_ERROR: u32 = u32::MAX;
const MAX_DOWNLOAD: usize = 20 << 20;

/// Fuente de Windows equivalente al estilo, con todos sus caracteres.
pub fn system_font(style: &TextStyle) -> Option<Vec<u8>> {
    let name = match style.family {
        Family::Sans => "Arial",
        Family::Serif => "Times New Roman",
        Family::Mono => "Courier New",
    };
    installed(name, style.bold, style.italic)
}

/// Convierte «TimesNewRomanPS-BoldMT» u «OpenSans-Regular» en un nombre de familia.
pub fn family_name(font: &str) -> String {
    let base = font.split(['-', ',']).next().unwrap_or(font);
    let base = base.strip_suffix("PSMT").or(base.strip_suffix("PS")).or(base.strip_suffix("MT")).unwrap_or(base);
    let mut out = String::new();
    let mut previous = ' ';
    for c in base.chars() {
        if c.is_uppercase() && previous.is_lowercase() {
            out.push(' ');
        }
        out.push(c);
        previous = c;
    }
    out.trim().to_owned()
}

/// Fuentes básicas de PDF: Windows trae equivalentes con las mismas medidas.
pub fn is_standard(family: &str) -> bool {
    ["helvetica", "times", "courier", "arial"].iter().any(|s| family.to_lowercase().starts_with(s))
}

/// Archivo de una fuente instalada; `None` si Windows la sustituiría por otra.
pub fn installed(family: &str, bold: bool, italic: bool) -> Option<Vec<u8>> {
    let name = wide(family);
    let weight = if bold { 700 } else { 400 };
    // SAFETY: los objetos se crean y liberan aquí; los búferes tienen el tamaño que se declara.
    unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        let font = CreateFontW(-100, 0, 0, 0, weight, italic.into(), 0, 0, 1, 0, 0, 0, 0, name.as_ptr());
        let old = SelectObject(dc, font);
        let mut face = [0u16; 64];
        let len = GetTextFaceW(dc, face.len() as i32, face.as_mut_ptr()).max(1) as usize - 1;
        let same = String::from_utf16_lossy(&face[..len]).to_lowercase() == family.to_lowercase();
        let size = if same { GetFontData(dc, 0, 0, ptr::null_mut(), 0) } else { GDI_ERROR };
        let mut data = Vec::new();
        if size != GDI_ERROR {
            data = vec![0u8; size as usize];
            if GetFontData(dc, 0, 0, data.as_mut_ptr().cast(), size) != size {
                data.clear();
            }
        }
        SelectObject(dc, old);
        DeleteObject(font);
        DeleteDC(dc);
        (!data.is_empty()).then_some(data)
    }
}

/// Descarga una familia de Google Fonts y la instala para el usuario actual, sin permisos de
/// administrador.
pub fn download(family: &str, bold: bool, italic: bool) -> Result<Vec<u8>, String> {
    if family.is_empty() || !family.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ') {
        return Err(format!("«{family}» no está en Google Fonts."));
    }
    let query = family.replace(' ', "+");
    let address = format!(
        "https://fonts.googleapis.com/css2?family={query}:ital,wght@{},{}",
        u8::from(italic),
        if bold { 700 } else { 400 }
    );
    let css = fetch(&address)?;
    let css = String::from_utf8_lossy(&css);
    let url = css
        .split("url(https://fonts.gstatic.com")
        .nth(1)
        .and_then(|s| s.split(')').next())
        .filter(|u| u.ends_with(".ttf"))
        .ok_or_else(|| format!("«{family}» no está en Google Fonts."))?;
    let data = fetch(&format!("https://fonts.gstatic.com{url}"))?;
    if !data.starts_with(&[0, 1, 0, 0]) && !data.starts_with(b"OTTO") {
        return Err("La fuente descargada no es válida.".into());
    }
    install(family, bold, italic, &data)?;
    Ok(data)
}

fn install(family: &str, bold: bool, italic: bool, data: &[u8]) -> Result<(), String> {
    let style = match (bold, italic) {
        (false, false) => "",
        (true, false) => " Bold",
        (false, true) => " Italic",
        (true, true) => " Bold Italic",
    };
    let root = env::var_os("LOCALAPPDATA").ok_or("No se encontró la carpeta del usuario.")?;
    let dir = PathBuf::from(root).join("Microsoft").join("Windows").join("Fonts");
    let file = dir.join(format!("{family}{style}.ttf").replace(' ', ""));
    fs::create_dir_all(&dir).and_then(|()| fs::write(&file, data)).map_err(|e| e.to_string())?;
    let (key, name) =
        (wide(r"Software\Microsoft\Windows NT\CurrentVersion\Fonts"), wide(&format!("{family}{style} (TrueType)")));
    let value = wide(&file.to_string_lossy());
    // SAFETY: cadenas terminadas en NUL; el tamaño en bytes incluye el NUL final.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        );
        AddFontResourceW(value.as_ptr());
    }
    Ok(())
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    download::bytes(url, MAX_DOWNLOAD).map_err(|e| match e {
        Failure::Connection => "No se pudo conectar con Google Fonts.".to_owned(),
        Failure::Status(_) => "Esa fuente no está en Google Fonts.".to_owned(),
        Failure::Stopped(e) => e,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "usa Internet e instala la fuente Lobster para el usuario"]
    fn downloads_from_google_fonts() {
        let data = download("Lobster", false, false).expect("se descarga");
        assert!(data.len() > 10_000);
        assert!(installed("Lobster", false, false).is_some(), "Windows ya la reconoce");
        assert!(download("Fuente Que No Existe", false, false).is_err());
    }

    #[test]
    fn reads_family_names() {
        for (font, family) in [
            ("TimesNewRomanPS-BoldMT", "Times New Roman"),
            ("ArialMT", "Arial"),
            ("OpenSans-Regular", "Open Sans"),
            ("Calibri,Bold", "Calibri"),
        ] {
            assert_eq!(family_name(font), family);
        }
    }

    #[test]
    fn rejects_substituted_fonts() {
        assert!(installed("Arial", true, false).is_some());
        assert!(installed("Fuente Inexistente", false, false).is_none());
        assert!(download("../../etc", false, false).is_err());
    }
}
