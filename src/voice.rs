//! Lectura en voz alta con las voces instaladas en Windows, sin Internet.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use windows::Win32::Media::Speech::{
    ISpObjectToken, ISpObjectTokenCategory, ISpVoice, SPCAT_VOICES, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK,
    SPRS_DONE, SPVOICESTATUS, SpObjectTokenCategory, SpVoice,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

/// Voces modernas de Windows 10, que el catálogo clásico no incluye.
const MODERN: PCWSTR = w!("HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech_OneCore\\Voices");

/// Código de cada idioma de [`crate::i18n::LANGUAGES`] en Windows.
const PRIMARY: [(&str, u32); 6] = [("es", 0x0A), ("en", 0x09), ("pt", 0x16), ("fr", 0x0C), ("de", 0x07), ("it", 0x10)];

/// Lo que ocurre durante una lectura.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spoken {
    /// Va a leer con la voz de otro idioma: no hay ninguna del que hace falta.
    WrongVoice,
    Finished,
}

/// Lectura en curso. Se calla al soltarla.
#[derive(Debug)]
pub struct Reading {
    /// Al cerrarse el canal, el hilo se detiene.
    _stop: Sender<()>,
}

/// Lee un texto y avisa al acabar; si se suelta antes, no avisa.
///
/// `language` es el código de uno de los idiomas de la interfaz.
pub fn read(
    text: &str,
    language: &'static str,
    tell: impl Fn(std::result::Result<Spoken, String>) + Send + 'static,
) -> Reading {
    let (stop, stopped) = mpsc::channel::<()>();
    let text = flowing(text);
    thread::spawn(move || {
        // SAFETY: se cierra en este mismo hilo si se pudo abrir.
        let is_open = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let is_stopped = || match stopped.recv_timeout(Duration::from_millis(80)) {
            Err(RecvTimeoutError::Disconnected) | Ok(()) => true,
            Err(RecvTimeoutError::Timeout) => false,
        };
        let result = speak(&text, language, &is_stopped, &|| tell(Ok(Spoken::WrongVoice)));
        if is_open {
            // SAFETY: empareja la apertura; `speak` ya soltó sus objetos.
            unsafe { CoUninitialize() };
        }
        match result {
            Ok(false) => {}
            Ok(true) => tell(Ok(Spoken::Finished)),
            Err(e) => tell(Err(format!("No se pudo leer en voz alta: {}", e.message()))),
        }
    });
    Reading { _stop: stop }
}

/// Devuelve si leyó hasta el final, sin que lo detuvieran.
fn speak(text: &str, language: &str, is_stopped: &dyn Fn() -> bool, warn: &dyn Fn()) -> Result<bool> {
    let text = HSTRING::from(text);
    // SAFETY: objetos COM creados y usados en este hilo; el texto vive hasta que la voz termina o se purga.
    unsafe {
        let voice: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL)?;
        if !find_voice(language).is_some_and(|token| voice.SetVoice(&token).is_ok()) {
            warn();
        }
        voice.Speak(&text, (SPF_ASYNC.0 | SPF_IS_NOT_XML.0) as u32, None)?;
        loop {
            if is_stopped() {
                let _ = voice.Speak(PCWSTR::null(), SPF_PURGEBEFORESPEAK.0 as u32, None);
                return Ok(false);
            }
            let mut status = SPVOICESTATUS::default();
            voice.GetStatus(&mut status, std::ptr::null_mut())?;
            if status.dwRunningState & SPRS_DONE.0 as u32 != 0 {
                return Ok(true);
            }
        }
    }
}

/// Primera voz instalada de un idioma, sea del país que sea.
///
/// # Safety
/// COM debe estar abierto en este hilo.
unsafe fn find_voice(language: &str) -> Option<ISpObjectToken> {
    let wanted = PRIMARY.iter().find(|p| p.0 == language)?.1;
    [MODERN, SPCAT_VOICES].into_iter().find_map(|place| {
        // SAFETY: lo garantiza quien llama; `Next` recibe un hueco local.
        unsafe {
            let category: ISpObjectTokenCategory = CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL).ok()?;
            category.SetId(place, false).ok()?;
            let tokens = category.EnumTokens(PCWSTR::null(), PCWSTR::null()).ok()?;
            loop {
                let mut token = None;
                tokens.Next(1, &mut token, None).ok()?;
                let token = token?;
                if voice_language(&token).is_some_and(|l| l & 0x3FF == wanted) {
                    return Some(token);
                }
            }
        }
    })
}

/// # Safety
/// COM debe estar abierto en este hilo.
unsafe fn voice_language(token: &ISpObjectToken) -> Option<u32> {
    // SAFETY: lo garantiza quien llama; la cadena la reserva COM y se libera una vez.
    unsafe {
        let value = token.OpenKey(w!("Attributes")).ok()?.GetStringValue(w!("Language")).ok()?;
        let text = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast_const().cast()));
        // Puede traer varios códigos, como `40A;C0A`.
        u32::from_str_radix(text?.split(';').next()?.trim(), 16).ok()
    }
}

/// Une las líneas de un párrafo: la voz hace una pausa en cada salto.
fn flowing(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(cut) = out.strip_suffix('-').filter(|o| o.ends_with(char::is_alphabetic)) {
            // Palabra partida al final de la línea.
            out.truncate(cut.len());
        } else if out.ends_with(['.', ':', ';', '?', '!']) {
            out.push('\n');
        } else if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_lines_and_split_words() {
        assert_eq!(
            flowing("Una línea que si-\r\ngue aquí\r\n\r\ny acaba.\r\nOtra"),
            "Una línea que sigue aquí y acaba.\nOtra"
        );
        assert_eq!(flowing(""), "");
    }

    #[test]
    fn every_interface_language_has_a_code() {
        assert!(crate::i18n::LANGUAGES.iter().all(|l| PRIMARY.iter().any(|p| p.0 == l.0)));
    }

    #[test]
    fn stops_when_dropped() {
        let (send, receive) = mpsc::channel();
        drop(read("hola", "es", move |r| drop(send.send(r))));
        // No avisa: el emisor se suelta sin enviar nada.
        assert!(receive.recv_timeout(Duration::from_secs(10)).is_err());
    }
}
