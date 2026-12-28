//! Descargas por HTTPS con el proxy configurado en Windows.

use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};

use crate::convert::Temporary;
use crate::crypt::Sha256;
use crate::wide;

const HTTPS_PORT: u16 = 443;
const TIMEOUT_MS: i32 = 15_000;

struct Http(*mut c_void);

impl Drop for Http {
    fn drop(&mut self) {
        // SAFETY: identificador de WinHTTP propio; `check` no deja crear uno nulo.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn check(handle: *mut c_void) -> Result<Http, Failure> {
    if handle.is_null() { Err(Failure::Connection) } else { Ok(Http(handle)) }
}

/// Por qué no se completó una petición.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// No hay red o se cortó a la mitad: se puede volver a intentar.
    Connection,
    Status(u32),
    Stopped(String),
}

/// Pide `url` desde el byte `from` y entrega lo que llega por partes.
fn stream(url: &str, from: u64, take: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), Failure> {
    let (host, path) = url.strip_prefix("https://").and_then(|u| u.split_once('/')).ok_or(Failure::Connection)?;
    let (agent, host, path, get) = (wide("RustPDF"), wide(host), wide(&format!("/{path}")), wide("GET"));
    let range: Vec<u16> = if from > 0 { format!("Range: bytes={from}-").encode_utf16().collect() } else { Vec::new() };
    let headers = if range.is_empty() { ptr::null() } else { range.as_ptr() };
    // SAFETY: cadenas terminadas en NUL o acompañadas de su longitud; los identificadores se cierran en orden
    // inverso al salir. Windows sigue las redirecciones solo si siguen siendo HTTPS.
    unsafe {
        let session =
            check(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, ptr::null(), ptr::null(), 0))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS);
        let connection = check(WinHttpConnect(session.0, host.as_ptr(), HTTPS_PORT, 0))?;
        let request = check(WinHttpOpenRequest(
            connection.0,
            get.as_ptr(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        if WinHttpSendRequest(request.0, headers, range.len() as u32, ptr::null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, ptr::null_mut()) == 0
        {
            return Err(Failure::Connection);
        }
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&raw mut status).cast(),
            &mut size,
            ptr::null_mut(),
        );
        // Si el servidor ignora el punto de partida, lo que envía no continúa lo que ya se tiene.
        if status != if from > 0 { 206 } else { 200 } {
            return Err(Failure::Status(status));
        }
        let mut chunk = vec![0u8; 256 << 10];
        loop {
            let mut read = 0;
            if WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read) == 0 {
                return Err(Failure::Connection);
            }
            if read == 0 {
                return Ok(());
            }
            take(&chunk[..read as usize]).map_err(Failure::Stopped)?;
        }
    }
}

/// Contenido completo de una dirección, hasta `max` bytes.
///
/// # Errors
///
/// Si no se puede conectar, no existe o es demasiado grande.
pub fn bytes(url: &str, max: usize) -> Result<Vec<u8>, Failure> {
    let mut data = Vec::new();
    stream(url, 0, &mut |part| {
        data.extend_from_slice(part);
        if data.len() > max { Err("La descarga es demasiado grande.".into()) } else { Ok(()) }
    })?;
    Ok(data)
}

/// Descarga un archivo conocido y solo lo deja en su sitio si es exactamente el esperado.
///
/// Si se corta la conexión, continúa donde iba. `report` recibe los bytes hechos y puede cancelar.
///
/// # Errors
///
/// Si no se completa o la huella no coincide; en ese caso no queda nada en el disco.
pub fn to_file(
    url: &str,
    size: u64,
    sha256: &str,
    output: &Path,
    report: &dyn Fn(u64) -> Result<(), String>,
) -> Result<(), String> {
    const TRIES: u32 = 6;
    let disk = |e: std::io::Error| format!("No se pudo guardar la descarga: {e}");
    fs::create_dir_all(output.parent().ok_or("La carpeta no es válida.")?).map_err(disk)?;
    let partial = Temporary(output.with_extension(format!("{}.parcial", std::process::id())));
    let mut file = BufWriter::new(File::create(&partial.0).map_err(disk)?);
    let (mut hash, mut done, mut tries) = (Sha256::new()?, 0u64, 0);
    while done < size {
        let before = done;
        let result = stream(url, done, &mut |part| {
            done += part.len() as u64;
            if done > size {
                return Err("La descarga no es la esperada.".into());
            }
            hash.update(part)?;
            file.write_all(part).map_err(disk)?;
            report(done)
        });
        match result {
            Err(Failure::Stopped(e)) => return Err(e),
            Err(Failure::Status(code)) => return Err(format!("El servidor no entregó el archivo (código {code}).")),
            Ok(()) if done == size => break,
            // Con cada avance se vuelven a tener todos los intentos.
            Ok(()) | Err(Failure::Connection) => {
                tries = if done > before { 1 } else { tries + 1 };
                if tries >= TRIES {
                    return Err("No se pudo conectar. Revisa la conexión a Internet e inténtalo de nuevo.".into());
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
                report(done)?;
            }
        }
    }
    file.flush().map_err(disk)?;
    drop(file);
    if hash.finish()? != sha256 {
        return Err("El archivo descargado no coincide con el original, así que se descartó.".into());
    }
    fs::rename(&partial.0, output).map_err(disk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "usa Internet"]
    fn downloads_verify_and_resume() {
        // Licencia de Tesseract en una versión fija.
        let url = "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/\
                   87416418657359cb625c412a48b6e1d6d41c29bd/LICENSE";
        let all = bytes(url, 1 << 20).expect("se descarga");
        let mut rest = Vec::new();
        stream(url, 100, &mut |p| {
            rest.extend_from_slice(p);
            Ok(())
        })
        .expect("continúa");
        assert_eq!(rest, all[100..]);
        let mut hash = Sha256::new().expect("hay cifrado");
        hash.update(&all).expect("resume");
        let hash = hash.finish().expect("termina");
        let output = std::env::temp_dir().join(format!("rustpdf-descarga-{}.txt", std::process::id()));
        let keep = Temporary(output.clone());
        to_file(url, all.len() as u64, &hash, &output, &|_| Ok(())).expect("se guarda");
        assert_eq!(fs::read(&output).expect("existe"), all);
        fs::remove_file(&output).expect("se borra");
        let wrong = to_file(url, all.len() as u64, &"0".repeat(64), &output, &|_| Ok(()));
        assert!(wrong.is_err() && !output.exists(), "no debe quedar un archivo sin comprobar");
        drop(keep);
    }
}
