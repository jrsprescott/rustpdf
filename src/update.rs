//! Aviso de versiones nuevas. Solo se instalan si la persona lo pide.
//!
//! La versión publicada se describe en un archivo firmado: sin la clave privada, que no está en GitHub, nadie puede
//! hacer que el programa ofrezca otro instalador.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::convert::megabytes;
use crate::crypt::{self, Sha256};
use crate::download::{self, Failure};
use crate::{log, wide};

const PROJECT: &str = "https://github.com/jrsprescott/rustpdf/releases";
/// Parte pública (X e Y, curva P-256) de la clave con la que `instalador/firmar.py` firma cada versión.
const PUBLIC_KEY: &str = "67e123f172cf290a7b22334f2528f0f3cee66cda5d95234332fb103bf70b093f\
                          beff6cbc3591714d5668c3b44fc66a56d096635b9a51ba9d29425dfaf53c8f96";
/// Cada cuánto se pregunta, como mucho.
const PERIOD: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_NOTE: usize = 4 << 10;
/// Ningún instalador se acerca a este tamaño.
const MAX_INSTALLER: u64 = 1 << 30;

type Version = [u32; 3];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    version: Version,
    pub size: u64,
    sha256: String,
}

static FOUND: Mutex<Option<Release>> = Mutex::new(None);

/// Versión nueva que se conoce, si la hay.
pub fn found() -> Option<Release> {
    FOUND.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// La franja se ocultó; volverá a salir la próxima vez que se abra el programa.
static HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn hide() {
    HIDDEN.store(true, Ordering::Relaxed);
}

/// Versión nueva que hay que anunciar en la ventana.
pub fn shown() -> Option<Release> {
    if HIDDEN.load(Ordering::Relaxed) { None } else { found() }
}

pub fn headline(release: &Release) -> String {
    format!("Hay una versión nueva de RustPDF: {}", release.name())
}

/// Texto del cuadro de actualizaciones.
pub fn explanation(release: Option<&Release>) -> String {
    match release {
        Some(r) => format!(
            "La versión {} ocupa {}. Tras descargarla, el programa se cerrará para instalarla y Windows pedirá permiso.",
            r.name(),
            megabytes(r.size)
        ),
        None => format!(
            "Tienes la versión {}. Al buscar otra no se envía ningún dato tuyo ni de tus documentos.",
            env!("CARGO_PKG_VERSION")
        ),
    }
}

fn version(text: &str) -> Option<Version> {
    let numbers: Option<Vec<u32>> = text.split('.').map(|n| n.parse().ok()).collect();
    numbers?.try_into().ok()
}

fn bytes_from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let mut out = [0; N];
    for (byte, pair) in out.iter_mut().zip(text.as_chunks::<2>().0) {
        let digit = |c: u8| char::from(c).to_digit(16);
        *byte = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
    }
    Some(out)
}

impl Release {
    /// Lee la descripción de una versión. Lo que no lleve una firma válida se descarta entero.
    fn read(note: &str, key: &str) -> Option<Self> {
        let (signed, signature) = note.split_once("firma=")?;
        if !crypt::is_signed(signed.as_bytes(), &bytes_from_hex(signature.trim())?, &bytes_from_hex(key)?) {
            return None;
        }
        let value = |name: &str| signed.lines().filter_map(|l| l.split_once('=')).find(|l| l.0 == name).map(|l| l.1);
        let sha256 = value("sha256")?.to_owned();
        bytes_from_hex::<32>(&sha256)?;
        let size = value("bytes")?.parse().ok().filter(|n| (1..MAX_INSTALLER).contains(n))?;
        Some(Self { version: version(value("version")?)?, size, sha256 })
    }

    /// Número de versión, como `1.4.0`.
    pub fn name(&self) -> String {
        self.version.map(|n| n.to_string()).join(".")
    }

    /// Página con las novedades.
    pub fn page(&self) -> String {
        format!("{PROJECT}/tag/v{}", self.name())
    }

    fn url(&self) -> String {
        let name = self.name();
        format!("{PROJECT}/download/v{name}/RustPDF-{name}-x64.msi")
    }

    /// Descarga el instalador y comprueba que sea el publicado.
    ///
    /// # Errors
    ///
    /// Si no se completa, se cancela o no coincide con lo firmado.
    pub fn download(&self, report: &dyn Fn(u64, u64) -> Result<(), String>) -> Result<Installer, String> {
        let folder = log::folder().ok_or("No se encontró la carpeta del usuario.")?;
        let path = folder.join(format!("RustPDF-{}-x64.msi", self.name()));
        let installer = Installer { path, sha256: self.sha256.clone() };
        if installer.check().is_err() {
            download::to_file(&self.url(), self.size, &self.sha256, &installer.path, &|done| report(done, self.size))?;
        }
        Ok(installer)
    }
}

/// Instalador ya descargado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    path: PathBuf,
    sha256: String,
}

impl Installer {
    /// Comprueba el archivo y lo devuelve abierto, para que nadie lo cambie mientras tanto.
    fn check(&self) -> Result<File, String> {
        let open = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&self.path);
        let mut file = open.map_err(|e| format!("No se pudo abrir el instalador: {e}"))?;
        let (mut hash, mut part) = (Sha256::new()?, vec![0; 256 << 10]);
        loop {
            match file.read(&mut part).map_err(|e| format!("No se pudo abrir el instalador: {e}"))? {
                0 => break,
                n => hash.update(&part[..n])?,
            }
        }
        if hash.finish()? == self.sha256 {
            Ok(file)
        } else {
            Err("El instalador cambió, así que se descartó.".into())
        }
    }

    /// Lo ejecuta; Windows pide permiso. El programa debe terminar justo después para poder reemplazarse.
    ///
    /// # Errors
    ///
    /// Si el archivo ya no es el descargado o no se dio permiso.
    pub fn run(&self, windows: &Path) -> Result<(), String> {
        let _held = self.check()?;
        let program = wide(&windows.join("System32").join("msiexec.exe").to_string_lossy());
        let arguments = wide(&format!("/i \"{}\" /passive /norestart", self.path.display()));
        // SAFETY: cadenas terminadas en NUL, vivas durante la llamada.
        let result = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                wide("runas").as_ptr(),
                program.as_ptr(),
                arguments.as_ptr(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // Los valores hasta 32 son errores.
        if result as usize > 32 { Ok(()) } else { Err("No se inició el instalador.".into()) }
    }
}

/// Quien administra el equipo puede quitar el aviso al instalar, con `ACTUALIZAR=0`.
pub fn is_allowed() -> bool {
    let mut value = [0u16; 4];
    let mut size = size_of_val(&value) as u32;
    // SAFETY: búfer local con su tamaño en bytes; Windows garantiza el NUL final.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide("SOFTWARE\\RustPDF").as_ptr(),
            wide("Actualizar").as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    };
    status != 0 || value[..2] != [u16::from(b'0'), 0]
}

/// Mira si hay una versión nueva. Sin `is_asked` se pregunta como mucho una vez al día.
///
/// # Errors
///
/// Si no se pudo preguntar.
pub fn check(is_asked: bool) -> Result<bool, String> {
    let kept = log::folder().ok_or("No se encontró la carpeta del usuario.")?.join("actualizacion.txt");
    let age =
        fs::metadata(&kept).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
    let recent = age.filter(|a| !is_asked && *a < PERIOD).and_then(|_| fs::read_to_string(&kept).ok());
    let note = match recent {
        Some(note) => note,
        None => {
            let note = match download::bytes(&format!("{PROJECT}/latest/download/actualizacion.txt"), MAX_NOTE) {
                Ok(data) => String::from_utf8(data).unwrap_or_default(),
                // La versión publicada no trae descripción: no hay nada que ofrecer.
                Err(Failure::Status(404)) => String::new(),
                Err(_) => return Err("No se pudo comprobar si hay una versión nueva. Revisa la conexión.".into()),
            };
            // Si no se puede guardar, solo se volverá a preguntar la próxima vez.
            let _ = kept.parent().map(fs::create_dir_all);
            let _ = fs::write(&kept, &note);
            note
        }
    };
    let now = version(env!("CARGO_PKG_VERSION"));
    let new = Release::read(&note, PUBLIC_KEY).filter(|r| Some(r.version) > now);
    if new.is_none() {
        remove_installers();
    }
    let is_new = new.is_some();
    *FOUND.lock().unwrap_or_else(PoisonError::into_inner) = new;
    Ok(is_new)
}

/// Borra los instaladores ya usados.
fn remove_installers() {
    let Some(files) = log::folder().and_then(|f| fs::read_dir(f).ok()) else { return };
    for file in files.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if name.strip_prefix("RustPDF-").and_then(|n| n.strip_suffix("-x64.msi")).and_then(version).is_some() {
            let _ = fs::remove_file(file.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clave y firma creadas solo para esta prueba; la privada no se guardó.
    const KEY: &str = "3fc14f3c4f8a7058701ac62757c74e7bc38b3141f83bb712f77d0992b6c531ed\
                       b78a655707fd41d09c43323949024bab2371fed6c8f99d8f03d699815b9047bb";
    const NOTE: &str = "version=9.10.2\nbytes=25776128\nsha256=40ed58d8aec486e4a298bce58d72d05c12c1f7fc4e30f3c79218832fb0533e48\nfirma=46cac107262aff00e003b2cafa0fba33e9f285e1c990e41d9f281a0db61243e3afb70737cf8d528cb8c88f580922765bd09a8b643e554f1f2696922313a1abd6\n";

    #[test]
    fn only_accepts_what_is_signed() {
        let r = Release::read(NOTE, KEY).expect("la firma es válida");
        assert_eq!((r.name().as_str(), r.size), ("9.10.2", 25_776_128));
        assert!(r.url().ends_with("/download/v9.10.2/RustPDF-9.10.2-x64.msi"));
        assert!(r.version > [9, 9, 9], "se compara por números, no por letras");
        assert_eq!(Release::read(NOTE, PUBLIC_KEY), None, "otra clave");
        assert_eq!(Release::read(&NOTE.replace("9.10.2", "9.10.3"), KEY), None, "contenido cambiado");
        assert_eq!(Release::read(NOTE.split("firma=").next().unwrap_or_default(), KEY), None, "sin firma");
        assert_eq!(Release::read(&NOTE.replace("firma=", "firma=é"), KEY), None);
        assert_eq!(Release::read("", KEY), None);
    }

    #[test]
    fn reads_versions() {
        assert_eq!(version("1.4.0"), Some([1, 4, 0]));
        assert_eq!([version("1.4"), version("1.4.0.1"), version("1.4.x"), version("")], [None; 4]);
        assert!(version(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn detects_a_changed_installer() {
        let path = std::env::temp_dir().join(format!("rustpdf-instalador-{}.bin", std::process::id()));
        fs::write(&path, "abc").expect("se escribe");
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned();
        let installer = Installer { path: path.clone(), sha256 };
        let held = installer.check().expect("coincide");
        assert!(fs::write(&path, "abd").is_err(), "no se puede cambiar mientras se usa");
        drop(held);
        fs::write(&path, "abd").expect("se escribe");
        assert!(installer.check().is_err());
        fs::remove_file(&path).expect("se borra");
    }

    /// Usa la 1.3.0 publicada, que no cambia.
    #[test]
    #[ignore = "usa Internet"]
    fn finds_the_published_installer() {
        let sha256 = "8610ba2477e098f3217d4f2749db753dde1e9407b66622856843d0153aaaf69e".to_owned();
        let r = Release { version: [1, 3, 0], size: 25_776_128, sha256 };
        let enough = || Err("suficiente".to_owned());
        let stop = download::to_file(&r.url(), r.size, &r.sha256, &std::env::temp_dir().join("rustpdf-x.msi"), &|n| {
            if n > 1 << 20 { enough() } else { Ok(()) }
        });
        assert_eq!(stop, enough(), "la dirección existe y entrega datos");
        assert!(check(true).is_ok(), "GitHub responde, haya o no versión nueva");
    }
}
