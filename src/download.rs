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
const HTTP_PORT: u16 = 80;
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

/// Servidor, puerto, ruta y si va cifrada.
fn split(url: &str) -> Option<(&str, u16, String, bool)> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let is_secure = scheme.eq_ignore_ascii_case("https");
    if !is_secure && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let (server, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match server.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (server, if is_secure { HTTPS_PORT } else { HTTP_PORT }),
    };
    (!host.is_empty() && !host.contains('@')).then(|| (host, port, format!("/{path}"), is_secure))
}

/// Pide `url` desde el byte `from` y entrega lo que llega por partes. Solo por HTTPS.
fn stream(url: &str, from: u64, take: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), Failure> {
    if !url.starts_with("https://") {
        return Err(Failure::Connection);
    }
    // Si el servidor ignora el punto de partida, lo que envía no continúa lo que ya se tiene.
    let (range, expected) = if from > 0 { (format!("Range: bytes={from}-"), 206) } else { (String::new(), 200) };
    exchange(url, &range, None, expected, take)
}

/// Hace una petición y entrega la respuesta por partes. Con `body`, se lo envía.
fn exchange(
    url: &str,
    headers: &str,
    body: Option<&[u8]>,
    expected: u32,
    take: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), Failure> {
    let (host, port, path, is_secure) = split(url).ok_or(Failure::Connection)?;
    let verb = wide(if body.is_some() { "POST" } else { "GET" });
    let (agent, host, path) = (wide("RustPDF"), wide(host), wide(&path));
    let headers: Vec<u16> = headers.encode_utf16().collect();
    let headers_at = if headers.is_empty() { ptr::null() } else { headers.as_ptr() };
    let body = body.unwrap_or_default();
    let len = u32::try_from(body.len()).map_err(|_| Failure::Connection)?;
    // SAFETY: cadenas terminadas en NUL o acompañadas de su longitud; los identificadores se cierran en orden
    // inverso al salir. Windows sigue las redirecciones solo si siguen siendo HTTPS.
    unsafe {
        let session =
            check(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, ptr::null(), ptr::null(), 0))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS);
        let connection = check(WinHttpConnect(session.0, host.as_ptr(), port, 0))?;
        let request = check(WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            if is_secure { WINHTTP_FLAG_SECURE } else { 0 },
        ))?;
        if WinHttpSendRequest(request.0, headers_at, headers.len() as u32, body.as_ptr().cast(), len, len, 0) == 0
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
        if status != expected {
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
    stream(url, 0, &mut gather(&mut data, max))?;
    Ok(data)
}

/// Junta lo que llega, hasta un límite.
fn gather(data: &mut Vec<u8>, max: usize) -> impl FnMut(&[u8]) -> Result<(), String> {
    move |part| {
        data.extend_from_slice(part);
        if data.len() > max { Err("La descarga es demasiado grande.".into()) } else { Ok(()) }
    }
}

/// Envía `body` y devuelve la respuesta. Cada cabecera termina en `\r\n`.
///
/// Admite direcciones sin cifrar: quien llama debe poder comprobar la respuesta por sí mismo.
///
/// # Errors
///
/// Si no se puede conectar, el servidor responde con un error o la respuesta pasa de `max` bytes.
pub fn send(url: &str, headers: &str, body: &[u8], max: usize) -> Result<Vec<u8>, Failure> {
    let mut data = Vec::new();
    exchange(url, headers, Some(body), 200, &mut gather(&mut data, max))?;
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
