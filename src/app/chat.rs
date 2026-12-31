//! Panel del asistente: preguntas y respuestas sobre el documento abierto.

use super::*;
use crate::assistant::{self, MODELS, Question};
use crate::convert::megabytes;
use crate::gfx::{Align, Canvas, inset, plain_height, text_height, text_width};
use crate::theme::mix;

pub(super) const CHAT_W: i32 = 348;
const HEAD: i32 = 48;
/// Botón de resumir, campo de texto y advertencia.
const FOOT: i32 = 146;
/// Preguntas que se proponen al empezar.
const PROPOSED: [&str; 5] = [
    "Resume este oficio en cinco líneas",
    "¿Quién lo envía y a quién va dirigido?",
    "¿Qué se solicita o se ordena?",
    "¿Qué plazos y fechas menciona?",
    "¿Qué montos menciona y por qué conceptos?",
];
/// Preguntas guardadas que se muestran en un chat vacío; las demás están en su cuadro.
const MAX_SHOWN: usize = 6;
const HINT: &str = "Pregunta algo sobre el documento, por ejemplo «¿Cuál es el plazo de entrega?», o pide un resumen.";
/// Páginas citadas que se muestran como botones.
const MAX_CITED: usize = 5;

pub(super) struct Message {
    is_mine: bool,
    is_error: bool,
    text: String,
    pages: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Chat {
    pub is_open: bool,
    messages: Vec<Message>,
    scroll: i32,
    pub is_asking: bool,
    has_model: bool,
}

impl Chat {
    /// Olvida la conversación, que pertenece al documento anterior.
    pub fn clear(&mut self) {
        self.messages.clear();
        (self.scroll, self.is_asking) = (0, false);
    }
}

/// Cabecera, zona de mensajes y pie del panel.
struct Parts {
    all: RECT,
    list: RECT,
    foot: RECT,
}

impl App {
    pub(super) fn has_chat(&self) -> bool {
        self.chat.is_open && self.is_ready() && !self.full_screen
    }

    fn chat_parts(&self) -> Parts {
        let (area, w) = (self.area(), self.client().0);
        let all = RECT { left: w - self.px(CHAT_W), right: w, ..area };
        let foot = RECT { top: all.bottom - self.px(FOOT), ..all };
        let foot = if self.chat.has_model { foot } else { RECT { top: all.bottom, ..all } };
        Parts { all, foot, list: RECT { top: all.top + self.px(HEAD), bottom: foot.top, ..all } }
    }

    pub(super) fn toggle_chat(&mut self) {
        self.chat.is_open = !self.chat.is_open;
        self.chat.has_model = assistant::is_ready();
        self.resize();
        if self.has_chat() && self.chat.has_model {
            self.focus(self.controls.ask);
        } else {
            self.focus_document();
        }
    }

    /// Vuelve a mirar si el modelo está instalado.
    pub(super) fn refresh_model(&mut self) {
        self.chat.has_model = self.chat.is_open && assistant::is_ready();
        self.place();
    }

    /// Recuadro de cada mensaje, ya desplazado, y alto de todos.
    fn bubbles(&self, list: RECT) -> (Vec<RECT>, i32) {
        let (pad, inner) = (self.px(12), self.px(11));
        let width = list.right - list.left - pad * 2;
        let mut y = pad;
        let rects = self.chat.messages.iter().map(|m| {
            let indent = if m.is_mine { self.px(44) } else { 0 };
            let room = width - indent - inner * 2;
            let height = if m.is_error {
                text_height(self.fonts.text, &m.text, room)
            } else {
                plain_height(self.fonts.text, &m.text, room)
            };
            let extra = if m.is_mine || m.is_error || m.text.is_empty() { 0 } else { self.px(36) };
            let size = height.max(self.px(20)) + inner * 2 + extra;
            let r = rect(list.left + pad + indent, list.top + y - self.chat.scroll, width - indent, size);
            y += size + self.px(10);
            r
        });
        (rects.collect(), y)
    }

    pub(super) fn scroll_chat(&mut self, delta: i32) {
        let list = self.chat_parts().list;
        let hidden = (self.bubbles(list).1 - (list.bottom - list.top)).max(0);
        self.chat.scroll = self.chat.scroll.saturating_add(delta).clamp(0, hidden);
        self.place();
        self.redraw();
    }

    /// Zonas sensibles del panel. Devuelve dónde va el campo de texto.
    pub(super) fn place_chat(&self, hots: &mut Vec<Hot>) -> Option<RECT> {
        if !self.has_chat() {
            return None;
        }
        let Parts { all, list, foot } = self.chat_parts();
        let size = self.px(30);
        let top = all.top + self.px(9);
        hots.push(Hot { rect: rect(all.right - size - self.px(8), top, size, size), item: Item::ChatClose });
        if !self.chat.messages.is_empty() && !self.chat.is_asking {
            let r = rect(all.right - size * 2 - self.px(10), top, size, size);
            hots.push(Hot { rect: r, item: Item::ChatClear });
        }
        if !self.chat.has_model {
            let (left, width) = (all.left + self.px(16), all.right - all.left - self.px(32));
            let mut y = list.top + self.setup_text_height(width) + self.px(30);
            for i in 0..MODELS.len() {
                hots.push(Hot { rect: rect(left, y, width, self.px(82)), item: Item::ChatModel(i) });
                y += self.px(92);
            }
            hots.push(Hot { rect: rect(left, y + self.px(4), width, self.px(36)), item: Item::ChatImport });
            return None;
        }
        if self.chat.messages.is_empty() {
            let (left, width) = (list.left + self.px(16), list.right - list.left - self.px(32));
            let mut y = list.top + self.px(34) + text_height(self.fonts.text, HINT, width - self.px(8));
            for i in 0..self.questions().len().min(MAX_SHOWN) {
                let r = rect(left, y, width, self.px(32));
                if r.bottom <= list.bottom {
                    hots.push(Hot { rect: r, item: Item::ChatSaved(i) });
                }
                y += self.px(38);
            }
        }
        for (i, (m, r)) in self.chat.messages.iter().zip(self.bubbles(list).0).enumerate() {
            if m.is_mine || m.is_error || m.text.is_empty() {
                continue;
            }
            let (y, h) = (r.bottom - self.px(36), self.px(26));
            let mut add = |r: RECT, item| {
                if r.top >= list.top && r.bottom <= list.bottom {
                    hots.push(Hot { rect: r, item });
                }
            };
            add(rect(r.right - self.px(38), y, self.px(28), h), Item::ChatCopy(i));
            let mut x = r.left + self.px(10);
            for &page in m.pages.iter().take(MAX_CITED) {
                let w = text_width(self.fonts.small, &format!("Pág. {}", page + 1)) + self.px(16);
                if x + w > r.right - self.px(44) {
                    break;
                }
                add(rect(x, y, w, h), Item::ChatPage(i, page));
                x += w + self.px(6);
            }
        }
        let (left, right) = (foot.left + self.px(12), foot.right - self.px(12));
        let (label, item) =
            if self.chat.is_asking { ("Detener", Item::ChatStop) } else { ("Resumir el documento", Item::ChatSummary) };
        let width = text_width(self.fonts.text, label) + self.px(46);
        hots.push(Hot { rect: rect(left, foot.top + self.px(6), width, self.px(30)), item });
        if !self.chat.is_asking {
            let x = left + width + self.px(6);
            let width = (text_width(self.fonts.text, "Preguntas") + self.px(46)).min(right - x);
            hots.push(Hot { rect: rect(x, foot.top + self.px(6), width, self.px(30)), item: Item::ChatQuestions });
        }
        let field = self.ask_box();
        if !self.chat.is_asking {
            let size = self.px(34);
            let r = rect(right - size - self.px(6), field.bottom - size - self.px(6), size, size);
            hots.push(Hot { rect: r, item: Item::ChatSend });
        }
        Some(RECT {
            left: field.left + self.px(10),
            top: field.top + self.px(8),
            right: field.right - self.px(46),
            bottom: field.bottom - self.px(6),
        })
    }

    fn ask_box(&self) -> RECT {
        let foot = self.chat_parts().foot;
        let top = foot.top + self.px(42);
        RECT { left: foot.left + self.px(12), top, right: foot.right - self.px(12), bottom: top + self.px(60) }
    }

    // ---- Conversación ----

    /// Envía la pregunta escrita.
    pub fn send_question(&mut self) {
        let text = get_text(self.controls.ask).trim().replace("\r\n", "\n");
        if !text.is_empty() && self.consult(Some(text)) {
            self.put(self.controls.ask, "");
        }
    }

    /// Preguntas guardadas o, si nunca se cambiaron, las que propone el programa.
    pub(super) fn questions(&self) -> Vec<String> {
        let own = self.settings.borrow().questions.clone();
        own.unwrap_or_else(|| PROPOSED.iter().map(|q| crate::i18n::tr(q).into_owned()).collect())
    }

    /// Hace una pregunta guardada.
    pub(super) fn ask_saved(&mut self, at: usize) {
        if let Some(text) = self.questions().get(at) {
            self.consult(Some(text.clone()));
        }
    }

    /// Lo escrito en el campo del asistente, para poder guardarlo.
    pub(super) fn draft_question(&self) -> String {
        if self.is_shown { get_text(self.controls.ask).trim().replace("\r\n", " ") } else { String::new() }
    }

    /// Pregunta algo o, sin texto, pide un resumen. Devuelve si se envió.
    fn consult(&mut self, text: Option<String>) -> bool {
        if self.chat.is_asking || !self.chat.has_model {
            return false;
        }
        if self.worker.is_busy() {
            self.warn("Espera a que termine el trabajo en curso");
            return false;
        }
        let mine = |text: String| Message { is_mine: true, is_error: false, text, pages: Vec::new() };
        let question = match text {
            Some(text) => {
                let previous = self.chat.messages.iter().rev().find(|m| m.is_mine).map(|m| m.text.clone());
                self.chat.messages.push(mine(text.clone()));
                Question::Ask { text, previous: previous.unwrap_or_default() }
            }
            None => {
                self.chat.messages.push(mine(crate::i18n::tr("Resumir el documento").into_owned()));
                Question::Summary
            }
        };
        self.chat.messages.push(Message { is_mine: false, is_error: false, text: String::new(), pages: Vec::new() });
        self.chat.is_asking = true;
        self.progress = Some("Preparando el asistente… · Esc cancela".into());
        self.worker.order(Order::Consult(question));
        self.scroll_chat(i32::MAX);
        true
    }

    pub(super) fn on_answer(&mut self, text: &str) {
        let Some(last) = self.chat.messages.last_mut().filter(|m| !m.is_mine) else { return };
        // El modelo insiste a veces en las negritas de Markdown.
        last.text.push_str(&text.replace("**", ""));
        if last.text.starts_with(char::is_whitespace) {
            last.text = last.text.trim_start().to_owned();
        }
        self.progress = Some("Respondiendo… · Esc cancela".into());
        if self.has_chat() {
            self.scroll_chat(i32::MAX);
        }
    }

    pub(super) fn on_answered(&mut self, result: Result<(), String>) {
        self.chat.is_asking = false;
        self.progress = None;
        let count = self.layout.len();
        if let Some(last) = self.chat.messages.last_mut().filter(|m| !m.is_mine) {
            last.text.truncate(last.text.trim_end().len());
            last.pages = assistant::cited(&last.text, count);
            if let Err(e) = result {
                if last.text.is_empty() {
                    (last.text, last.is_error) = (e, true);
                } else {
                    last.text.push_str(" […]");
                }
            }
        }
        if self.has_chat() {
            self.scroll_chat(i32::MAX);
        }
    }

    pub(super) fn click_chat(&mut self, item: Item) -> Option<Action> {
        match item {
            Item::ChatClose => self.toggle_chat(),
            Item::ChatClear => {
                self.chat.clear();
                self.place();
            }
            Item::ChatSend => self.send_question(),
            Item::ChatStop => self.worker.cancel(),
            Item::ChatSummary => {
                self.consult(None);
            }
            Item::ChatSaved(i) => self.ask_saved(i),
            Item::ChatQuestions => self.open_form(FormKind::Questions),
            Item::ChatCopy(i) => {
                self.tell("Respuesta copiada");
                return self.chat.messages.get(i).map(|m| Action::Copy(m.text.replace('\n', "\r\n")));
            }
            Item::ChatPage(_, page) => self.go_to(page),
            Item::ChatModel(_) | Item::ChatImport if self.worker.is_busy() => {
                self.warn("Espera a que termine el trabajo en curso");
            }
            Item::ChatModel(at) => {
                self.progress = Some("Conectando…".into());
                self.worker.install_model(Ok(at));
            }
            Item::ChatImport => return Some(Action::ChooseModel),
            _ => {}
        }
        self.redraw();
        None
    }

    /// Nombre de cada parte para quien no la ve.
    pub(super) fn chat_name(&self, item: Item) -> String {
        match item {
            Item::ChatClose => "Cerrar el asistente".into(),
            Item::ChatClear => "Borrar la conversación".into(),
            Item::ChatSend => "Enviar la pregunta".into(),
            Item::ChatStop => "Detener".into(),
            Item::ChatSummary => "Resumir el documento".into(),
            Item::ChatQuestions => "Preguntas guardadas".into(),
            Item::ChatSaved(i) => self.questions().get(i).cloned().unwrap_or_default(),
            Item::ChatCopy(_) => "Copiar la respuesta".into(),
            Item::ChatPage(_, page) => format!("Ir a la página {}", page + 1),
            Item::ChatModel(i) => MODELS
                .get(i)
                .map_or_else(String::new, |m| format!("Descargar el modelo {} · {}", m.name, megabytes(m.size))),
            Item::ChatImport => "Usar un modelo ya descargado".into(),
            _ => String::new(),
        }
    }

    /// Última respuesta terminada, para que la lea un lector de pantalla.
    pub(super) fn spoken_answer(&self) -> String {
        let last = self.chat.messages.last().filter(|m| self.has_chat() && !self.chat.is_asking && !m.is_mine);
        last.map(|m| m.text.clone()).unwrap_or_default()
    }

    // ---- Dibujo ----

    const SETUP: &'static str = "Resume el documento y responde preguntas sobre él, siempre con la página de donde sale \
                                 cada dato.\n\nTodo ocurre en esta PC: el documento no se envía a ningún sitio. Solo \
                                 hace falta descargar una vez un modelo; después funciona sin Internet.";

    fn setup_text_height(&self, width: i32) -> i32 {
        text_height(self.fonts.text, Self::SETUP, width)
    }

    pub(super) fn paint_chat(&self, c: &Canvas) {
        let (t, Parts { all, list, foot }) = (&self.theme, self.chat_parts());
        c.fill(all, t.surface);
        c.fill(RECT { right: all.left + 1, ..all }, t.border);
        let badge = rect(all.left + self.px(12), all.top + self.px(9), self.px(30), self.px(30));
        c.round(badge, self.px(9), Some(mix(t.surface, t.accent, 34)), None);
        c.text(self.fonts.icons, "\u{E99A}", badge, t.accent, Align::Center);
        let title = RECT { left: badge.right + self.px(10), right: all.right - self.px(80), ..badge };
        c.text(self.fonts.heading, "Asistente", title, t.text, Align::Left);
        c.fill(rect(all.left, list.top - 1, all.right - all.left, 1), t.border);
        if !self.chat.has_model {
            let r = RECT {
                left: all.left + self.px(16),
                right: all.right - self.px(16),
                top: list.top + self.px(16),
                ..list
            };
            c.text(self.fonts.text, Self::SETUP, r, t.text, Align::Wrap);
        } else {
            c.clipped(RECT { left: list.left + 1, ..list }, || self.paint_messages(c, list));
            c.fill(rect(foot.left, foot.top, foot.right - foot.left, 1), t.border);
            c.round(self.ask_box(), self.px(12), Some(t.raised), Some(mix(t.border, t.muted, 150)));
            let note = RECT {
                left: foot.left + self.px(16),
                right: foot.right - self.px(16),
                top: self.ask_box().bottom + self.px(6),
                bottom: foot.bottom - self.px(2),
            };
            let text = "Puede equivocarse: comprueba lo importante en la página citada.";
            c.text(self.fonts.small, text, note, t.muted, Align::Wrap);
        }
    }

    fn paint_messages(&self, c: &Canvas, list: RECT) {
        let t = &self.theme;
        if self.chat.messages.is_empty() {
            let r = inset(list, self.px(20));
            c.text(self.fonts.text, HINT, r, t.muted, Align::Wrap);
        }
        for (m, r) in self.chat.messages.iter().zip(self.bubbles(list).0) {
            if r.bottom < list.top || r.top > list.bottom {
                continue;
            }
            let fill = if m.is_mine { mix(t.surface, t.accent, 40) } else { t.raised };
            c.round(r, self.px(12), Some(fill), if m.is_mine { None } else { Some(t.border) });
            let inner = inset(r, self.px(11));
            if m.is_error {
                c.text(self.fonts.text, &m.text, inner, t.error, Align::Wrap);
            } else if m.text.is_empty() {
                let text = self.progress.as_deref().unwrap_or("…");
                c.text(self.fonts.text, text, inner, t.muted, Align::Left);
            } else {
                c.plain(self.fonts.text, &m.text, inner, t.text, Align::Wrap);
            }
        }
    }

    pub(super) fn paint_chat_item(&self, c: &Canvas, hot: &Hot, hovered: bool) {
        let (t, r) = (&self.theme, hot.rect);
        let icon = |glyph: &str| {
            if hovered {
                c.round(r, self.px(8), Some(t.hover), None);
            }
            c.text(self.fonts.icons, glyph, r, t.muted, Align::Center);
        };
        let chip = |glyph: &str, label: &str| {
            c.round(r, self.px(15), Some(if hovered { t.hover } else { t.raised }), Some(t.border));
            let mark = RECT { left: r.left + self.px(8), right: r.left + self.px(30), ..r };
            c.text(self.fonts.icons, glyph, mark, t.accent, Align::Center);
            c.text(self.fonts.text, label, RECT { left: mark.right + self.px(4), ..r }, t.text, Align::Left);
        };
        match hot.item {
            Item::ChatClose => icon("\u{E711}"),
            Item::ChatClear => icon("\u{E74D}"),
            Item::ChatCopy(_) => icon("\u{E8C8}"),
            Item::ChatStop => chip("\u{E71A}", "Detener"),
            Item::ChatSummary => chip("\u{E8FD}", "Resumir el documento"),
            Item::ChatQuestions => chip("\u{E734}", "Preguntas"),
            Item::ChatSaved(i) => {
                c.round(r, self.px(10), Some(if hovered { t.hover } else { t.raised }), Some(t.border));
                if let Some(text) = self.questions().get(i) {
                    let inner = RECT { left: r.left + self.px(10), right: r.right - self.px(10), ..r };
                    c.plain(self.fonts.text, text, inner, t.text, Align::Left);
                }
            }
            Item::ChatSend => {
                c.round(r, self.px(10), Some(if hovered { mix(t.accent, t.text, 40) } else { t.accent }), None);
                c.text(self.fonts.icons, "\u{E724}", r, t.on_accent, Align::Center);
            }
            Item::ChatPage(_, page) => {
                c.round(r, self.px(13), Some(mix(t.raised, t.accent, if hovered { 70 } else { 30 })), None);
                c.text(self.fonts.small, &format!("Pág. {}", page + 1), r, t.accent, Align::Center);
            }
            Item::ChatModel(i) => {
                let Some(m) = MODELS.get(i) else { return };
                c.round(r, self.px(12), Some(if hovered { t.hover } else { t.raised }), Some(t.border));
                let mark = RECT { right: r.left + self.px(46), ..r };
                c.text(self.fonts.ribbon, "\u{E896}", mark, t.accent, Align::Center);
                let text = RECT { left: mark.right, right: r.right - self.px(12), ..r };
                let first = RECT { top: r.top + self.px(9), bottom: r.top + self.px(31), ..text };
                c.text(self.fonts.bold, m.name, first, t.text, Align::Left);
                let size = megabytes(m.size);
                let width = text_width(self.fonts.small, &size);
                c.text(self.fonts.small, &size, RECT { left: text.right - width, ..first }, t.muted, Align::Left);
                c.text(self.fonts.note, m.about, RECT { top: first.bottom + self.px(2), ..text }, t.muted, Align::Wrap);
            }
            Item::ChatImport => self.paint_button(c, r, "Usar un modelo ya descargado", false, hovered),
            _ => {}
        }
    }
}
