//! Lectura en voz alta: lee la selección, o el documento desde la página actual.

use super::*;
use crate::i18n;
use crate::text::guess_language;
use crate::voice::{self, Spoken};

/// Lectura en marcha.
pub(super) struct Narration {
    /// `None` mientras se espera el texto de la página.
    voice: Option<voice::Reading>,
    id: u32,
    page: usize,
    /// Solo lee lo seleccionado; no sigue con la página siguiente.
    is_selection: bool,
    /// Ya leyó algo: si no, es que el documento no tiene texto.
    has_read: bool,
}

impl App {
    pub(super) fn toggle_narration(&mut self) {
        if self.stop_narration() {
            return;
        }
        let text = self.selected_text();
        let is_selection = text.is_some();
        let page = self.current_page();
        self.narration = Some(Narration { voice: None, id: 0, page, is_selection, has_read: is_selection });
        match text {
            Some(text) => self.speak(&text),
            None => self.narrate(),
        }
    }

    /// Calla. Devuelve si estaba leyendo.
    pub(super) fn stop_narration(&mut self) -> bool {
        let was_reading = self.narration.take().is_some();
        if was_reading {
            self.progress = None;
            self.tell("Lectura detenida");
        }
        was_reading
    }

    fn speak(&mut self, text: &str) {
        self.narrated += 1;
        let Some(n) = &mut self.narration else { return };
        let language = guess_language(text).unwrap_or(i18n::LANGUAGES[i18n::current()].0);
        n.id = self.narrated;
        n.has_read = true;
        n.voice = Some(self.worker.speak(text, language, n.id));
        self.progress = Some(if n.is_selection {
            "Leyendo la selección en voz alta · Esc la detiene".to_owned()
        } else {
            format!("Leyendo en voz alta la página {} · Esc la detiene", n.page + 1)
        });
    }

    /// Lee la página que toca, en cuanto se conozca su texto. Las que no tienen se saltan.
    pub(super) fn narrate(&mut self) {
        loop {
            let Some(n) = &mut self.narration else { return };
            if n.voice.is_some() {
                return;
            }
            if n.page >= self.layout.len() {
                let has_read = n.has_read;
                self.narration = None;
                self.progress = None;
                if has_read {
                    self.tell("Terminó la lectura en voz alta");
                } else {
                    self.warn("No hay texto que leer. Si es un escaneo, usa antes «Reconocer texto»");
                }
                return;
            }
            let page = n.page;
            let Some(info) = self.pages.get(&page) else {
                // Al llegar a ella se pide su texto, y `Event::Text` vuelve aquí.
                if !self.near_pages().contains(&page) {
                    self.go_to(page);
                }
                return;
            };
            let text = info.text.slice(0, info.text.chars.len());
            if text.chars().any(char::is_alphanumeric) {
                if !self.visible_pages().contains(&page) {
                    self.go_to(page);
                }
                self.speak(&text);
                return;
            }
            n.page += 1;
        }
    }

    pub(super) fn on_spoken(&mut self, id: u32, result: Result<Spoken, String>) {
        let Some(n) = self.narration.as_mut().filter(|n| n.id == id) else { return };
        match result {
            Ok(Spoken::WrongVoice) => {
                self.warn("Windows no tiene una voz de este idioma. Agrégala en Configuración, Hora e idioma, Voz");
            }
            Ok(Spoken::Finished) if n.is_selection => {
                self.narration = None;
                self.progress = None;
            }
            Ok(Spoken::Finished) => {
                n.voice = None;
                n.page += 1;
                self.narrate();
            }
            Err(e) => {
                self.narration = None;
                self.progress = None;
                self.warn(&e);
            }
        }
        self.redraw();
    }
}
