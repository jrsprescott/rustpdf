//! Registro local de errores en `%LOCALAPPDATA%\RustPDF\registro.txt`.
//!
//! No sale del equipo ni guarda nombres de archivos, textos ni otros datos de los documentos.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::{env, panic};

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW,
};
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

/// Al superarlo, el registro pasa a `registro.anterior.txt`.
const MAX_SIZE: u64 = 512 << 10;

/// Carpeta de datos locales del programa.
pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("RustPDF"))
}

pub fn file() -> Option<PathBuf> {
    Some(folder()?.join("registro.txt"))
}

/// Año, mes y día locales.
pub fn today() -> (u16, u16, u16) {
    let mut t = SYSTEMTIME::default();
    // SAFETY: estructura local.
    unsafe { GetLocalTime(&mut t) };
    (t.wYear, t.wMonth, t.wDay)
}

/// Fecha y hora con su huso, como la guardan los PDF: `D:20261228140500-05'00'`.
pub fn pdf_date() -> String {
    let (mut t, mut utc) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: estructuras locales.
    unsafe {
        GetLocalTime(&mut t);
        GetSystemTime(&mut utc);
    }
    let minutes = |t: &SYSTEMTIME| i32::from(t.wHour) * 60 + i32::from(t.wMinute);
    let day = |t: &SYSTEMTIME| (t.wYear, t.wMonth, t.wDay);
    let days = i32::from(day(&t) > day(&utc)) - i32::from(day(&t) < day(&utc));
    // Entre las dos consultas puede cambiar el minuto: los husos van de cuarto en cuarto de hora.
    let offset = ((minutes(&t) - minutes(&utc) + days * 1440) as f64 / 15.0).round() as i32 * 15;
    format!(
        "D:{}{:02}{:02}{:02}{:02}{:02}{}{:02}'{:02}'",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        if offset < 0 { '-' } else { '+' },
        offset.abs() / 60,
        offset.abs() % 60
    )
}

/// Fecha y hora locales como `2026-12-27 09:05:01`.
fn now() -> String {
    let mut t = SYSTEMTIME::default();
    // SAFETY: estructura local.
    unsafe { GetLocalTime(&mut t) };
    format!("{}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Quita lo que va entre comillas (nombres de archivos o textos) y las rutas.
fn anonymous(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '«' => {
                depth += 1;
                out.push_str("«…");
            }
            '»' if depth > 0 => {
                depth -= 1;
                out.push('»');
            }
            '\r' | '\n' => out.push(' '),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let is_path = |w: &str| w.contains(":\\") || w.contains("\\\\") || w.contains('@');
    match out.split(' ').position(is_path) {
        // Una ruta puede llevar espacios: se descarta todo lo que sigue.
        Some(i) => out.split(' ').take(i).chain(["(ruta omitida)"]).collect::<Vec<_>>().join(" "),
        None => out,
    }
}

fn append(file: &Path, kind: &str, text: &str) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    if fs::metadata(file).is_ok_and(|m| m.len() > MAX_SIZE) {
        fs::rename(file, file.with_file_name("registro.anterior.txt"))?;
    }
    let line = format!("{} v{} [{kind}] {}\r\n", now(), env!("CARGO_PKG_VERSION"), anonymous(text));
    OpenOptions::new().create(true).append(true).open(file)?.write_all(line.as_bytes())
}

/// Anota un error. Si no se puede escribir, se sigue sin avisar.
pub fn error(kind: &str, text: &str) {
    if !cfg!(test)
        && let Some(file) = file()
    {
        let _ = append(&file, kind, text);
    }
}

/// Anota también los cierres inesperados, propios o de una biblioteca.
pub fn install() {
    // El mensaje de un pánico puede contener texto del documento: solo se anota dónde ocurrió.
    panic::set_hook(Box::new(|info| {
        let place =
            info.location().map_or_else(String::new, |l| format!("{}:{}", l.file().replace('\\', "/"), l.line()));
        error("cierre", &format!("fallo interno en {place}"));
    }));
    // SAFETY: la función registrada vive todo el proceso.
    unsafe { SetUnhandledExceptionFilter(Some(on_crash)) };
}

/// # Safety
/// Solo la llama Windows, con la información de la excepción.
unsafe extern "system" fn on_crash(info: *const EXCEPTION_POINTERS) -> i32 {
    /// Deja que Windows termine el proceso como siempre.
    const CONTINUE_SEARCH: i32 = 0;
    // SAFETY: Windows entrega punteros válidos; se comprueban los nulos.
    unsafe {
        let Some(record) = info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) else { return CONTINUE_SEARCH };
        let mut module = std::ptr::null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        let mut name = [0u16; 260];
        if GetModuleHandleExW(flags, record.ExceptionAddress.cast(), &mut module) != 0 {
            GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32);
        }
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let path = String::from_utf16_lossy(&name[..end]);
        let module_name = path.rsplit('\\').next().unwrap_or_default();
        let offset = (record.ExceptionAddress as usize).wrapping_sub(module as usize);
        error("cierre", &format!("excepción 0x{:08X} en {module_name}+0x{offset:X}", record.ExceptionCode));
    }
    CONTINUE_SEARCH
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_documents_private_and_rotates() {
        assert_eq!(
            anonymous("No se pudo guardar «D:\\x\\Juan Pérez.pdf»: acceso denegado"),
            "No se pudo guardar «…»: acceso denegado"
        );
        assert_eq!(anonymous("falló C:\\Users\\Juan Pérez\\a.pdf ya"), "falló (ruta omitida)");
        let file = env::temp_dir().join(format!("rustpdf-registro-{}", std::process::id())).join("registro.txt");
        append(&file, "prueba", "uno").expect("se crea la carpeta y el archivo");
        append(&file, "prueba", "dos").expect("se añade");
        let text = fs::read_to_string(&file).expect("se lee");
        assert!(text.lines().count() == 2 && text.contains("[prueba] dos"), "{text}");
        fs::write(&file, vec![b'x'; MAX_SIZE as usize + 1]).expect("se llena");
        append(&file, "prueba", "tres").expect("se añade");
        assert!(fs::metadata(&file).expect("existe").len() < 200);
        fs::remove_dir_all(file.parent().expect("tiene carpeta")).expect("se limpia");
    }
}
