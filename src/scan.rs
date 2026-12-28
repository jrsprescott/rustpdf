//! Digitalización con los escáneres que Windows reconoce (WIA), usando sus propias ventanas.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{env, fs, process, thread};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Elige escáner y ajustes una vez; después lee todas las hojas del alimentador, o pregunta entre
/// hoja y hoja si es de cama plana. Códigos: 0 correcto, 2 cancelado, 3 sin escáner, 4 interrumpido con
/// hojas ya leídas, 1 error.
const SCRIPT: &str = r"
$ErrorActionPreference='Stop'
$out=$env:RUSTPDF_OUT
$n=0
$jpeg='{B96B3CAE-0728-11D3-9D7B-0000F81EF32E}'
function Code($e) { if ($e.Exception.InnerException) { $e.Exception.InnerException.HResult } else { $e.Exception.HResult } }
try {
  Add-Type -AssemblyName System.Windows.Forms
  $manager=New-Object -ComObject WIA.DeviceManager
  if (@($manager.DeviceInfos | Where-Object { $_.Type -eq 1 }).Count -eq 0) { exit 3 }
  $dialog=New-Object -ComObject WIA.CommonDialog
  $device=$dialog.ShowSelectDevice(1,$false,$false)
  if ($null -eq $device) { exit 2 }
  $items=$dialog.ShowSelectItems($device,0,131072,$true,$true,$false)
  if ($null -eq $items) { exit 2 }
  $item=$items.Item(1)
  # 3088 es la bandeja elegida: el bit 1 indica alimentador automatico.
  $feeder=$false
  foreach ($p in $device.Properties) { if ($p.PropertyID -eq 3088) { $feeder=($p.Value -band 1) -ne 0 } }
  while ($n -lt 2000) {
    try { $image=$dialog.ShowTransfer($item,$jpeg,$false) }
    catch {
      # 0x80210003: no queda papel.
      if ((Code $_) -eq -2145320957 -and $n -gt 0) { break }
      throw
    }
    if ($null -eq $image) { break }
    $n++
    $image.SaveFile([IO.Path]::Combine($out,('{0:D4}.jpg' -f $n)))
    if (-not $feeder) {
      $owner=New-Object System.Windows.Forms.Form -Property @{TopMost=$true}
      $text='Hojas digitalizadas: '+$n+[Environment]::NewLine+[Environment]::NewLine+'Coloca la siguiente y pulsa S'+[char]0xED+', o No para terminar.'
      $answer=[System.Windows.Forms.MessageBox]::Show($owner,$text,'RustPDF','YesNo','Question')
      if ($answer -ne 'Yes') { break }
    }
  }
  if ($n -eq 0) { exit 2 }
} catch {
  $code=Code $_
  if ($n -gt 0 -and $code -eq -2145320860) { exit 4 }
  # 0x80210064 y 0x80210015: cancelado y sin dispositivo.
  if ($code -eq -2145320860) { exit 2 }
  if ($code -eq -2145320939) { exit 3 }
  [Console]::Error.WriteLine($_.Exception.Message)
  if ($n -gt 0) { exit 4 }
  exit 1
}
";

/// Carpeta temporal con las hojas; al soltarla se borran.
#[derive(Debug)]
pub struct Sheets {
    folder: PathBuf,
    pub files: Vec<PathBuf>,
    /// Se interrumpió: pueden faltar hojas.
    pub is_partial: bool,
}

impl Drop for Sheets {
    fn drop(&mut self) {
        // La carpeta es nuestra y solo contiene las hojas.
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn collect(folder: PathBuf) -> std::io::Result<Sheets> {
    let mut files: Vec<PathBuf> = fs::read_dir(&folder)?
        .flatten()
        // Una interrupción puede dejar vacía la última.
        .filter(|e| e.metadata().is_ok_and(|m| m.len() > 0))
        .map(|e| e.path())
        .collect();
    files.sort();
    Ok(Sheets { folder, files, is_partial: false })
}

/// Digitaliza. `None` si la persona canceló. Bloquea mientras dura, así que va en otro hilo.
pub fn scan(cancel: &AtomicBool) -> Result<Option<Sheets>, String> {
    let started = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis());
    let folder = env::temp_dir().join(format!("rustpdf-escaneo-{}-{started}", process::id()));
    fs::create_dir_all(&folder).map_err(|e| format!("No se pudo preparar la digitalización: {e}"))?;
    let result = run(&folder, cancel);
    let mut sheets = collect(folder).map_err(|e| e.to_string())?;
    match result? {
        0 if !sheets.files.is_empty() => Ok(Some(sheets)),
        // Lo ya digitalizado se conserva aunque el escáner se atasque o se cancele a mitad.
        4 if !sheets.files.is_empty() => {
            sheets.is_partial = true;
            Ok(Some(sheets))
        }
        0 | 2 | 4 => Ok(None),
        3 => {
            Err("No se encontró ningún escáner. Comprueba que esté encendido, conectado e instalado en Windows.".into())
        }
        _ => Err("El escáner no respondió o dio un error. Comprueba que funcione con «Escáner de Windows».".into()),
    }
}

fn run(folder: &Path, cancel: &AtomicBool) -> Result<i32, String> {
    let mut child = Command::new(crate::office::powershell())
        .args(["-NoProfile", "-NonInteractive", "-STA", "-ExecutionPolicy", "Bypass", "-EncodedCommand"])
        .arg(crate::office::encoded_script(SCRIPT))
        // La ruta va por una variable de entorno para que no se interprete como código.
        .env("RUSTPDF_OUT", folder)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // El mensaje es corto: cabe en la tubería aunque se lea al final.
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if cancel.load(Ordering::Relaxed) {
            // Es el proceso que se acaba de crear aquí; un controlador colgado no atiende otra cosa.
            let _ = child.kill();
            let _ = child.wait();
            return Ok(4);
        }
        thread::sleep(Duration::from_millis(100));
    };
    let mut message = String::new();
    if let Some(mut stderr) = child.stderr.take()
        && stderr.read_to_string(&mut message).is_ok()
        && !message.trim().is_empty()
    {
        crate::log::error("escáner", &message);
    }
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheets_are_sorted_and_deleted() {
        let folder = env::temp_dir().join(format!("rustpdf-hojas-{}", process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        for n in ["0002.jpg", "0001.jpg"] {
            fs::write(folder.join(n), b"x").expect("se escribe");
        }
        let sheets = collect(folder.clone()).expect("se leen");
        assert!(sheets.files[0].ends_with("0001.jpg") && sheets.files.len() == 2);
        drop(sheets);
        assert!(!folder.exists());
    }

    /// Sin escáner debe terminar con su aviso, no con un error de sintaxis ni una ventana.
    #[test]
    #[ignore = "solo en un equipo sin escáner"]
    fn reports_missing_scanner() {
        assert!(scan(&AtomicBool::new(false)).expect_err("no hay escáner").contains("ningún escáner"));
    }
}
