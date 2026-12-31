//! Fuentes de Windows y, si falta alguna, descarga desde Google Fonts.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::{env, fs, ptr};

use windows_sys::Win32::Graphics::Gdi::{
    AddFontResourceW, CreateCompatibleDC, CreateFontW, DEFAULT_CHARSET, DeleteDC, DeleteObject, EnumFontFamiliesExW,
    GetFontData, GetTextFaceW, HDC, LOGFONTW, NEWTEXTMETRICW, SYMBOL_CHARSET, SelectObject, TEXTMETRICW,
    TRUETYPE_FONTTYPE,
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};

use crate::download::{self, Failure};
use crate::pdfium::{Family, TextStyle};
use crate::sfnt;
use crate::wide;

const GDI_ERROR: u32 = u32::MAX;
/// Las que más se usan en documentos: van primero en la lista.
const COMMON: [&str; 8] =
    ["Arial", "Calibri", "Times New Roman", "Cambria", "Courier New", "Georgia", "Tahoma", "Verdana"];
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

/// Fuente instalada que corresponde a una familia del documento, con su nombre en Windows.
pub fn similar(family: &str) -> Option<String> {
    let wanted = family.to_lowercase();
    let name = match wanted.as_str() {
        "" => "arial",
        w if w.starts_with("helvetica") => "arial",
        w if w.starts_with("times") => "times new roman",
        w if w.starts_with("courier") => "courier new",
        w => w,
    };
    families().iter().find(|f| f.to_lowercase() == name).cloned()
}

/// Fuentes básicas de PDF: Windows trae equivalentes con las mismas medidas.
pub fn is_standard(family: &str) -> bool {
    ["helvetica", "times", "courier", "arial"].iter().any(|s| family.to_lowercase().starts_with(s))
}

/// Familias instaladas que se pueden incrustar en un PDF: primero las comunes y después el resto, por orden.
pub fn families() -> &'static [String] {
    static FOUND: OnceLock<Vec<String>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let all = enumerate();
        let is_common = |name: &str| COMMON.contains(&name);
        let first = COMMON.iter().map(|c| (*c).to_owned()).filter(|c| all.contains(c));
        let mut out: Vec<String> = first.collect();
        let mut rest: Vec<String> = all.iter().filter(|n| !is_common(n)).cloned().collect();
        rest.sort_by_key(|n| n.to_lowercase());
        out.extend(rest);
        out
    })
}

fn enumerate() -> BTreeSet<String> {
    /// OpenType con contornos de PostScript: PDFium no las incrusta bien.
    const POSTSCRIPT: u32 = 0x0002_0000;
    /// # Safety
    /// Solo la llama Windows, con `found` apuntando al conjunto de quien enumera.
    unsafe extern "system" fn add(font: *const LOGFONTW, metric: *const TEXTMETRICW, kind: u32, found: isize) -> i32 {
        if kind != TRUETYPE_FONTTYPE {
            return 1;
        }
        // SAFETY: con una fuente TrueType las medidas son un `NEWTEXTMETRICW`; el conjunto sigue vivo.
        let (font, flags, found) =
            unsafe { (&*font, (*metric.cast::<NEWTEXTMETRICW>()).ntmFlags, &mut *(found as *mut BTreeSet<String>)) };
        let end = font.lfFaceName.iter().position(|&c| c == 0).unwrap_or(font.lfFaceName.len());
        let name = String::from_utf16_lossy(&font.lfFaceName[..end]);
        // Las que empiezan por arroba son para escritura vertical.
        if flags & POSTSCRIPT == 0 && font.lfCharSet != SYMBOL_CHARSET && !name.starts_with('@') && !name.is_empty() {
            found.insert(name);
        }
        1
    }
    let mut found = BTreeSet::new();
    let all = LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() };
    // SAFETY: estructura y conjunto locales, vivos durante la llamada; el contexto se libera aquí.
    unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        EnumFontFamiliesExW(dc, &all, Some(add), (&raw mut found) as isize, 0);
        DeleteDC(dc);
    }
    found
}

/// Fuente lista para incrustar, y qué le falta para verse como se pidió.
pub struct Face {
    pub data: Vec<u8>,
    /// La familia no tiene negrita o cursiva propia: hay que imitarla al dibujar.
    pub fakes_bold: bool,
    pub fakes_italic: bool,
}

/// Fuente instalada con las letras que necesita un texto; recortada si solo usa las occidentales.
///
/// # Errors
///
/// Si no está instalada o su fabricante no permite incrustarla.
pub fn face(family: &str, bold: bool, italic: bool, is_western: bool) -> Result<Face, String> {
    let missing = || format!("No se pudo usar la fuente «{family}». Elige otra.");
    let data = installed(family, bold, italic).ok_or_else(missing)?;
    let traits = sfnt::traits(&data).ok_or_else(missing)?;
    if traits.is_restricted {
        return Err(format!("El fabricante de «{family}» no permite incrustarla en documentos. Elige otra."));
    }
    let subset = if is_western { sfnt::western_with(&data, &[b"OS/2", b"name", b"post"]) } else { None };
    Ok(Face {
        data: subset.map_or(data, |s| s.data),
        fakes_bold: bold && !traits.is_bold,
        fakes_italic: italic && !traits.is_italic,
    })
}

/// Lee una fuente que comparte archivo con otras: sus tablas se piden una a una.
///
/// # Safety
/// `dc` debe tener seleccionada la fuente, y `data` ser lo que Windows devuelve de ella.
unsafe fn from_collection(dc: HDC, data: &[u8]) -> Option<Vec<u8>> {
    let mut tables = Vec::new();
    for tag in sfnt::tags(data)? {
        let id = u32::from_le_bytes(tag);
        // SAFETY: el búfer tiene el tamaño que informa la primera llamada.
        let table = unsafe {
            let size = GetFontData(dc, id, 0, ptr::null_mut(), 0);
            if size == GDI_ERROR {
                continue;
            }
            let mut table = vec![0u8; size as usize];
            GetFontData(dc, id, 0, table.as_mut_ptr().cast(), size);
            table
        };
        tables.push((tag, table));
    }
    tables.sort_by_key(|t| t.0);
    if let Some((_, head)) = tables.iter_mut().find(|t| t.0 == *b"head") {
        head.get_mut(8..12)?.fill(0);
    }
    let tables: Vec<(&[u8], Vec<u8>)> = tables.iter().map(|(tag, data)| (&tag[..], data.clone())).collect();
    sfnt::assemble(&tables)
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
            if GetFontData(dc, u32::from_le_bytes(*b"ttcf"), 0, ptr::null_mut(), 0) != GDI_ERROR {
                data = from_collection(dc, &data).unwrap_or_default();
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
    fn lists_fonts_that_can_be_embedded() {
        let all = families();
        assert_eq!(all.first().map(String::as_str), Some("Arial"));
        assert!(all.iter().all(|f| !f.starts_with('@') && f != "Wingdings"), "{all:?}");
        let face = face("Verdana", true, false, true).expect("Windows trae Verdana");
        assert!(!face.fakes_bold && face.data.len() < 120_000, "{}", face.data.len());
        // Cambria comparte archivo con Cambria Math.
        if all.iter().any(|f| f == "Cambria") {
            assert!(super::face("Cambria", false, false, true).is_ok());
        }
    }

    #[test]
    fn rejects_substituted_fonts() {
        assert!(installed("Arial", true, false).is_some());
        assert!(installed("Fuente Inexistente", false, false).is_none());
        assert!(download("../../etc", false, false).is_err());
    }
}
