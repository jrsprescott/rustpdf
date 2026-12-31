//! Distribución y dibujo de los cuadros de diálogo: cabecera con icono, contenido y pie con botones.

use super::form::{FormKind, Look, Row};
use super::functions::MAX_FUNCTIONS;
use super::input::SIGNATURE_INK;
use super::paint::{PAPER, rgb};
use super::*;
use crate::gfx::{Align, Canvas, inset, text_height, text_width};
use crate::seals::{self, Seal};
use crate::theme::{Hue, mix};

/// Margen interior de todos los cuadros.
pub(super) const PAD: i32 = 24;
const WIDTH: i32 = 600;
const FOOTER: i32 = 66;
/// Cabecera sin explicación.
pub(super) const HEADER: i32 = 78;
/// Lado del icono de la cabecera.
const BADGE: i32 = 40;
const LABEL_W: i32 = 124;
const LINE: i32 = 36;
const RADIUS: i32 = 16;

/// Cómo se reparte una fila en el espacio que hay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    /// Opciones unidas en una sola pieza.
    Segments,
    /// Botones del mismo ancho en columnas.
    Tiles,
    Switch,
    Cards,
    List,
    Checks,
    Facts,
}

pub(super) struct RowLayout {
    pub shape: Shape,
    pub label: RECT,
    /// Pieza que une las opciones.
    pub group: RECT,
    pub options: Vec<RECT>,
}

/// Posición de cada parte del cuadro, ya desplazada.
#[derive(Default)]
pub(super) struct FormLayout {
    pub all: RECT,
    pub note: RECT,
    /// Parte visible del contenido.
    pub body: RECT,
    /// Alto de todo el contenido.
    pub content: i32,
    /// Nombre y recuadro de cada campo.
    pub fields: Vec<(RECT, RECT)>,
    pub rows: Vec<RowLayout>,
    pub preview: Option<RECT>,
}

fn intersect(a: RECT, b: RECT) -> RECT {
    let (left, top) = (a.left.max(b.left), a.top.max(b.top));
    RECT { left, top, right: a.right.min(b.right).max(left), bottom: a.bottom.min(b.bottom).max(top) }
}

fn moved(r: RECT, dx: i32, dy: i32) -> RECT {
    RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy }
}

impl App {
    /// Reparte una fila a partir de `y`. Devuelve también dónde termina.
    fn row_layout(&self, row: &Row, inner: i32, mut y: i32) -> (RowLayout, i32) {
        let (line, gap) = (self.px(LINE), self.px(8));
        let count = row.options.len().max(1) as i32;
        let font = self.fonts.text;
        let widest = row.options.iter().map(|o| text_width(font, &o.title)).max().unwrap_or(0) + self.px(26);
        let label_w = if row.label.is_empty() { 0 } else { self.px(LABEL_W) };
        let shape = match row.look {
            Look::Switch => Shape::Switch,
            Look::Cards => Shape::Cards,
            Look::List => Shape::List,
            Look::Checks => Shape::Checks,
            Look::Facts => Shape::Facts,
            Look::Auto if widest * count <= inner => Shape::Segments,
            Look::Auto => Shape::Tiles,
        };
        let is_beside = shape == Shape::Switch || (shape == Shape::Segments && widest * count <= inner - label_w);
        let mut label = rect(0, y, if shape == Shape::Switch { inner - self.px(60) } else { label_w }, line);
        if !is_beside && !row.label.is_empty() {
            label = rect(0, y, inner, self.px(22));
            y += self.px(28);
        }
        let (left, room) = if is_beside { (label_w, inner - label_w) } else { (0, inner) };
        let mut group = RECT::default();
        let options = match shape {
            Shape::Switch => vec![rect(inner - self.px(44), y + (line - self.px(24)) / 2, self.px(44), self.px(24))],
            Shape::Segments => {
                group = rect(left, y, room, line);
                let edge = |i: i32| left + room * i / count;
                (0..count).map(|i| RECT { left: edge(i), top: y, right: edge(i + 1), bottom: y + line }).collect()
            }
            Shape::Tiles | Shape::Checks => {
                let fits = ((room + gap) / (widest + gap)).clamp(1, 4);
                let columns = match shape {
                    Shape::Checks => 3,
                    // Mejor dos filas iguales que una opción suelta.
                    _ if count == 4 && fits == 3 => 2,
                    _ => fits,
                };
                let width = (room - gap * (columns - 1)) / columns;
                let place =
                    |i: i32| rect(left + (width + gap) * (i % columns), y + (line + gap) * (i / columns), width, line);
                (0..count).map(place).collect()
            }
            Shape::Cards | Shape::Facts => {
                let height = self.px(58);
                (0..count).map(|i| rect(left, y + (height + gap) * i, room, height)).collect::<Vec<_>>()
            }
            Shape::List => (0..count).map(|i| rect(left, y + (line + self.px(4)) * i, room, line)).collect::<Vec<_>>(),
        };
        let end = options.last().map_or(y + line, |r| r.bottom.max(y + line));
        (RowLayout { shape, label, group, options }, end + self.px(if shape == Shape::Switch { 4 } else { 14 }))
    }

    pub(super) fn form_layout(&self, form: &Form) -> FormLayout {
        let (w, h) = self.client();
        let (width, pad) = (self.px(WIDTH).min(w - self.px(24)), self.px(PAD));
        let inner = width - pad * 2;
        let note_left = pad + self.px(BADGE + 14);
        let note_w = width - note_left - pad;
        let note_h = text_height(self.fonts.note, &form.message(), note_w);
        let header = (self.px(46) + note_h + self.px(18)).max(self.px(HEADER));

        let mut l = FormLayout::default();
        // Primero se mide desde cero; después se lleva todo a su sitio.
        let mut y = 0;
        if let Some(height) = form.preview_height() {
            l.preview = Some(rect(0, y, inner, self.px(height)));
            y += self.px(height + 14);
        }
        for _ in &form.fields {
            let label_w = self.px(LABEL_W);
            let line = self.px(LINE);
            l.fields.push((rect(0, y, label_w, line), rect(label_w, y, inner - label_w, line)));
            y += line + self.px(10);
        }
        if !form.fields.is_empty() && !form.rows.is_empty() {
            y += self.px(4);
        }
        for row in &form.rows {
            let (row, end) = self.row_layout(row, inner, y);
            l.rows.push(row);
            y = end;
        }
        if form.is_finder() {
            // Siempre el mismo alto: el cuadro no debe saltar mientras se escribe.
            y = self.px(LINE + 14 + 66 * MAX_FUNCTIONS as i32);
        }
        l.content = y;
        let room = (h - self.px(24) - header - self.px(FOOTER)).max(self.px(60));
        let body_h = y.min(room);
        let height = header + body_h + self.px(FOOTER) + if y > 0 { self.px(6) } else { 0 };
        let (left, top) = ((w - width) / 2, ((h - height) / 2).max(0));
        l.all = rect(left, top, width, height);
        l.note = rect(left + note_left, top + self.px(46), note_w, note_h);
        l.body = rect(left + pad - self.px(4), top + header, inner + self.px(8), body_h);
        let (dx, dy) = (left + pad, top + header - form.scroll.clamp(0, (y - body_h).max(0)));
        l.preview = l.preview.map(|r| moved(r, dx, dy));
        for (a, b) in &mut l.fields {
            (*a, *b) = (moved(*a, dx, dy), moved(*b, dx, dy));
        }
        for row in &mut l.rows {
            (row.label, row.group) = (moved(row.label, dx, dy), moved(row.group, dx, dy));
            row.options.iter_mut().for_each(|r| *r = moved(*r, dx, dy));
        }
        l
    }

    /// Desplaza el contenido de un cuadro que no cabe entero.
    pub(super) fn scroll_form(&mut self, delta: i32) {
        let Some(Modal::Form(form)) = &self.modal else { return };
        let l = self.form_layout(form);
        let to = (form.scroll + delta).clamp(0, (l.content - (l.body.bottom - l.body.top)).max(0));
        if let Some(Modal::Form(form)) = &mut self.modal {
            form.scroll = to;
        }
        self.place();
        self.redraw();
    }

    /// Deja a la vista una parte del cuadro.
    pub(super) fn reveal_in_form(&mut self, item: Item) {
        let Some(Modal::Form(form)) = &self.modal else { return };
        let l = self.form_layout(form);
        let r = match item {
            Item::Field(i) => l.fields.get(i).map(|f| f.1),
            Item::Choice(row, option) => l.rows.get(row).and_then(|r| r.options.get(option)).copied(),
            _ => None,
        };
        if let Some(r) = r {
            let delta = (r.bottom - l.body.bottom).max(0) + (r.top - l.body.top).min(0);
            if delta != 0 {
                self.scroll_form(delta);
            }
        }
    }

    pub(super) fn modal_rect(&self) -> RECT {
        let (w, h) = self.client();
        let (mw, mh) = match &self.modal {
            Some(Modal::Form(f)) => return self.form_layout(f).all,
            Some(Modal::Text { purpose: Prompt::Watermark, .. }) => (480, HEADER + LINE + 20 + FOOTER),
            Some(Modal::Text { purpose: Prompt::Result, .. }) => (620, 440),
            Some(Modal::Text { .. }) => (480, 340),
            Some(Modal::Signature { saved, .. }) if !saved.is_empty() => (640, 512),
            _ => (640, 428),
        };
        let (mw, mh) = (self.px(mw), self.px(mh));
        rect((w - mw) / 2, (h - mh) / 2, mw, mh)
    }

    /// Recuadro de texto de los cuadros con un solo campo.
    pub(super) fn modal_field(&self) -> RECT {
        let (m, pad) = (self.modal_rect(), self.px(PAD));
        RECT {
            left: m.left + pad,
            top: m.top + self.px(HEADER),
            right: m.right - pad,
            bottom: m.bottom - self.px(FOOTER + 20),
        }
    }

    /// Zona donde se dibuja la firma.
    pub(super) fn pad(&self) -> RECT {
        let (m, pad) = (self.modal_rect(), self.px(PAD));
        let top = m.top + self.px(HEADER);
        RECT { left: m.left + pad, top, right: m.right - pad, bottom: top + self.px(236) }
    }

    /// Botones y demás zonas sensibles del cuadro abierto.
    pub(super) fn place_modal(&self, hots: &mut Vec<Hot>) {
        let Some(modal) = &self.modal else { return };
        let (m, pad, bh) = (self.modal_rect(), self.px(PAD), self.px(36));
        let top = m.bottom - (self.px(FOOTER) + bh) / 2;
        let size = |label: &str| (text_width(self.fonts.bold, label) + self.px(36)).max(self.px(104));
        let ok = size(self.accept_label());
        hots.push(Hot { rect: rect(m.right - pad - ok, top, ok, bh), item: Item::ModalOk });
        if let Some(label) = self.cancel_label() {
            let cancel = size(label);
            let left = m.right - pad - ok - self.px(10) - cancel;
            hots.push(Hot { rect: rect(left, top, cancel, bh), item: Item::ModalCancel });
        }
        let close = self.px(32);
        let r = rect(m.right - close - self.px(12), m.top + self.px(12), close, close);
        hots.push(Hot { rect: r, item: Item::ModalClose });
        match modal {
            Modal::Signature { saved, .. } => {
                let (left, zone) = (m.left + pad, self.pad());
                hots.push(Hot { rect: rect(left, top, size("Limpiar"), bh), item: Item::ModalClear });
                let keep = rect(left, zone.bottom + self.px(10), self.px(330), self.px(26));
                hots.push(Hot { rect: keep, item: Item::ModalKeep });
                for i in 0..saved.len() {
                    let x = left + self.px(149) * i as i32;
                    let r = rect(x, zone.bottom + self.px(46), self.px(141), self.px(70));
                    hots.push(Hot { rect: r, item: Item::Saved(i) });
                    let size = self.px(24);
                    hots.push(Hot { rect: rect(r.right - size, r.top, size, size), item: Item::Forget(i) });
                }
            }
            Modal::Form(form) => {
                let l = self.form_layout(form);
                for (i, &(_, r)) in l.fields.iter().enumerate().filter(|(i, _)| *i != form.active) {
                    hots.push(Hot { rect: intersect(r, l.body), item: Item::Field(i) });
                }
                for (row, data) in l.rows.iter().enumerate().filter(|(_, r)| r.shape != Shape::Facts) {
                    for (option, &r) in data.options.iter().enumerate() {
                        // El interruptor responde en toda su línea.
                        let r = if data.shape == Shape::Switch { RECT { right: r.right, ..data.label } } else { r };
                        hots.push(Hot { rect: intersect(r, l.body), item: Item::Choice(row, option) });
                    }
                }
            }
            Modal::Text { .. } => {}
        }
    }

    /// Campo de texto del cuadro que se está escribiendo, si está a la vista.
    pub(super) fn form_input(&self, form: &Form) -> Option<RECT> {
        let l = self.form_layout(form);
        let r = l.fields.get(form.active)?.1;
        let r = RECT {
            left: r.left + self.px(10),
            top: r.top + self.px(9),
            right: r.right - self.px(10),
            bottom: r.bottom - self.px(5),
        };
        (r.top >= l.body.top && r.bottom <= l.body.bottom).then_some(r)
    }

    // ---- Dibujo ----

    pub(super) fn paint_modal(&self, c: &Canvas, w: i32, h: i32) {
        let (t, m, pad) = (&self.theme, self.modal_rect(), self.px(PAD));
        c.tint(rect(0, 0, w, h), if t.is_dark { 0x04_070D } else { 0x0F_172A }, if t.is_dark { 150 } else { 96 });
        c.shadow(m, self.px(RADIUS), self.px(22), 70);
        c.round(m, self.px(RADIUS), Some(t.popover), Some(t.border));
        // El pie se distingue con un tono y una línea.
        let foot = RECT { left: m.left + 1, top: m.bottom - self.px(FOOTER), right: m.right - 1, bottom: m.bottom - 1 };
        c.clipped(foot, || {
            let below = RECT { top: foot.top - self.px(RADIUS * 2), ..foot };
            c.round(below, self.px(RADIUS), Some(mix(t.popover, t.raised, 170)), None);
        });
        c.fill(RECT { bottom: foot.top + 1, ..foot }, t.border);

        let (icon, name) = match &self.modal {
            Some(Modal::Text { title, purpose: Prompt::Watermark }) => ("\u{EB42}", *title),
            Some(Modal::Text { title: "Letra manuscrita", .. }) => ("\u{EE56}", "Letra manuscrita"),
            Some(Modal::Text { title, purpose: Prompt::Result }) => ("\u{F2B7}", *title),
            Some(Modal::Text { title, .. }) => ("\u{E70B}", *title),
            Some(Modal::Form(form)) => (form.icon(), form.title),
            _ => ("\u{EE56}", "Dibuja tu firma"),
        };
        let is_warning = matches!(&self.modal, Some(Modal::Form(f)) if f.is_warning());
        let color = if is_warning { t.warn } else { t.accent };
        let badge = rect(m.left + pad, m.top + self.px(20), self.px(BADGE), self.px(BADGE));
        c.round(badge, self.px(11), Some(mix(t.popover, color, 34)), None);
        c.text(self.fonts.ribbon, icon, badge, color, Align::Center);
        let left = badge.right + self.px(14);
        let has_note = matches!(&self.modal, Some(Modal::Form(f)) if !f.message().is_empty());
        let title = if has_note {
            rect(left, m.top + self.px(17), m.right - left - self.px(56), self.px(26))
        } else {
            RECT { left, right: m.right - self.px(56), ..badge }
        };
        c.text(self.fonts.heading, name, title, t.text, Align::Left);

        match &self.modal {
            Some(Modal::Form(form)) => self.paint_form(c, form),
            Some(Modal::Signature { strokes, saved, keep }) => {
                let pad = self.pad();
                c.round(pad, self.px(10), Some(PAPER), Some(t.border));
                let y = pad.bottom - self.px(50);
                c.fill(rect(pad.left + self.px(40), y, pad.right - pad.left - self.px(80), 1), 0xC4_CCDA);
                let (pw, ph) = ((pad.right - pad.left) as f32, (pad.bottom - pad.top) as f32);
                for s in strokes {
                    let points: Vec<_> =
                        smooth(s).iter().map(|p| (pad.left as f32 + p.0 * pw, pad.top as f32 + p.1 * ph)).collect();
                    c.line(&points, rgb(SIGNATURE_INK), 2.4 * self.dpi as f32 / 96.0);
                }
                self.paint_saved(c, saved, *keep);
            }
            _ => {
                let field = self.modal_field();
                c.round(field, self.px(9), Some(t.raised), Some(t.accent));
            }
        }
        for hot in &self.hots {
            let hovered = self.hover == Some(hot.item);
            match hot.item {
                Item::ModalOk => self.paint_button(c, hot.rect, self.accept_label(), true, hovered),
                Item::ModalCancel => {
                    self.paint_button(c, hot.rect, self.cancel_label().unwrap_or_default(), false, hovered);
                }
                Item::ModalClear => self.paint_button(c, hot.rect, "Limpiar", false, hovered),
                Item::ModalClose => {
                    if hovered {
                        c.round(hot.rect, self.px(9), Some(t.hover), None);
                    }
                    c.text(self.fonts.icons, "\u{E711}", hot.rect, t.muted, Align::Center);
                }
                _ => {}
            }
        }
    }

    fn paint_form(&self, c: &Canvas, form: &Form) {
        let (t, l) = (&self.theme, self.form_layout(form));
        let color = if form.error.is_some() { t.error } else { t.muted };
        c.text(self.fonts.note, &form.message(), l.note, color, Align::Wrap);
        c.clipped(l.body, || {
            if let Some(r) = l.preview {
                match &form.kind {
                    FormKind::Image(task) => self.paint_picture(c, &task.preview, r),
                    _ => self.paint_seal_preview(c, &self.seal_preview(form), r),
                }
            }
            for (i, (field, (label, r))) in form.fields.iter().zip(&l.fields).enumerate() {
                let is_active = i == form.active;
                c.text(self.fonts.text, field.label, *label, t.text, Align::Left);
                let border = if is_active { t.accent } else { mix(t.border, t.muted, 150) };
                c.round(*r, self.px(9), Some(t.raised), Some(border));
                if !is_active || form.scroll > 0 && self.form_input(form).is_none() {
                    let inner = RECT { left: r.left + self.px(11), right: r.right - self.px(10), ..*r };
                    c.plain(self.fonts.text, &field.text, inner, t.text, Align::Left);
                }
            }
            for (at, (row, place)) in form.rows.iter().zip(&l.rows).enumerate() {
                self.paint_row(c, at, row, place);
            }
        });
        let shown = l.body.bottom - l.body.top;
        if l.content > shown {
            let track = rect(l.all.right - self.px(12), l.body.top, self.px(4), shown);
            let size = (shown * shown / l.content).max(self.px(24));
            let scroll = form.scroll.clamp(0, l.content - shown);
            let y = track.top + (shown - size) * scroll / (l.content - shown);
            c.round(rect(track.left, y, self.px(4), size), self.px(2), Some(mix(t.popover, t.muted, 150)), None);
        }
    }

    fn paint_row(&self, c: &Canvas, at: usize, row: &Row, l: &RowLayout) {
        let t = &self.theme;
        let above = l.options.first().is_some_and(|o| o.top > l.label.top);
        let font = if above { self.fonts.bold } else { self.fonts.text };
        c.text(font, row.label, l.label, t.text, Align::Left);
        if l.shape == Shape::Segments {
            c.round(l.group, self.px(10), Some(mix(t.raised, t.border, 120)), None);
        }
        let selected = mix(t.popover, t.accent, 26);
        for (i, (option, &r)) in row.options.iter().zip(&l.options).enumerate() {
            let hovered = self.hover == Some(Item::Choice(at, i));
            let is_on = if row.look == Look::Checks { row.is_marked(i) } else { row.chosen == i };
            // Lo elegido no se distingue solo por el color: cambia también la letra, el punto o la marca.
            match l.shape {
                Shape::Switch => {
                    let is_on = row.chosen == 0;
                    let track = if is_on { t.accent } else { mix(t.raised, t.muted, 150) };
                    c.round(r, self.px(12), Some(if hovered { mix(track, t.text, 30) } else { track }), None);
                    let knob = self.px(18);
                    let x = if is_on { r.right - knob - self.px(3) } else { r.left + self.px(3) };
                    let fill = if is_on { t.on_accent } else { t.popover };
                    c.ellipse(rect(x, r.top + self.px(3), knob, knob), Some(fill), None);
                }
                Shape::Segments => {
                    let pill = inset(r, self.px(3));
                    if is_on {
                        c.shadow(pill, self.px(8), self.px(3), 24);
                        let fill = if t.is_dark { mix(t.hover, t.accent, 60) } else { t.surface };
                        c.round(pill, self.px(8), Some(fill), None);
                    } else if hovered {
                        c.round(pill, self.px(8), Some(mix(t.raised, t.hover, 200)), None);
                    }
                    let font = if is_on { self.fonts.bold } else { self.fonts.text };
                    let color = if is_on && !t.is_dark { t.accent } else { t.text };
                    c.text(font, &option.title, pill, color, Align::Center);
                }
                Shape::Tiles => {
                    let border = if is_on { t.accent } else { mix(t.border, t.muted, 60) };
                    let fill = if is_on {
                        selected
                    } else if hovered {
                        t.hover
                    } else {
                        t.raised
                    };
                    c.round(r, self.px(9), Some(fill), Some(border));
                    let font = if is_on { self.fonts.bold } else { self.fonts.text };
                    let color = if is_on && !t.is_dark { t.accent } else { t.text };
                    let inner = inset(r, self.px(4));
                    if option.is_literal {
                        c.plain(font, &option.title, inner, color, Align::Center);
                    } else {
                        c.text(font, &option.title, inner, color, Align::Center);
                    }
                }
                Shape::Facts => {
                    c.round(r, self.px(10), Some(t.raised), Some(t.border));
                    let icon = rect(r.left + self.px(6), r.top, self.px(36), r.bottom - r.top);
                    let is_about = matches!(&self.modal, Some(Modal::Form(f)) if matches!(f.kind, FormKind::About));
                    if is_about {
                        const ICONS: [(&str, Hue); 4] = [
                            ("\u{E8EC}", Hue::Blue),
                            ("\u{E8D7}", Hue::Green),
                            ("\u{E950}", Hue::Violet),
                            ("\u{E774}", Hue::Teal),
                        ];
                        let (glyph, hue) = ICONS[i.min(3)];
                        c.text(self.fonts.icons, glyph, icon, t.hue(hue), Align::Center);
                    } else {
                        c.text(self.fonts.icons, "\u{E7BA}", icon, t.warn, Align::Center);
                    }
                    let half = (r.top + r.bottom) / 2;
                    let text = RECT { left: icon.right + self.px(6), right: r.right - self.px(12), ..r };
                    let first = RECT { top: r.top + self.px(8), bottom: half + self.px(2), ..text };
                    c.text(self.fonts.bold, &option.title, first, t.text, Align::Left);
                    let second = RECT { top: half, bottom: r.bottom - self.px(7), ..text };
                    c.text(self.fonts.note, &option.detail, second, t.muted, Align::Left);
                }
                Shape::Cards | Shape::List => {
                    let border = if is_on { t.accent } else { t.border };
                    let fill = if is_on {
                        selected
                    } else if hovered {
                        t.hover
                    } else {
                        t.popover
                    };
                    c.round(r, self.px(10), Some(fill), Some(border));
                    let size = self.px(18);
                    let dot = rect(r.left + self.px(14), (r.top + r.bottom - size) / 2, size, size);
                    let thick = self.dpi as f32 / 96.0 * 1.5;
                    c.ellipse(dot, Some(t.popover), Some((if is_on { t.accent } else { t.muted }, thick)));
                    if is_on {
                        c.ellipse(inset(dot, self.px(5)), Some(t.accent), None);
                    }
                    let tag_w = text_width(self.fonts.bold, &option.tag);
                    let tag = RECT { left: r.right - self.px(14) - tag_w, ..r };
                    c.text(self.fonts.bold, &option.tag, tag, if is_on { t.accent } else { t.text }, Align::Left);
                    let text = RECT { left: dot.right + self.px(12), right: tag.left - self.px(12), ..r };
                    if option.is_literal {
                        c.plain(self.fonts.text, &option.title, text, t.text, Align::Left);
                    } else if option.detail.is_empty() {
                        c.text(self.fonts.text, &option.title, text, t.text, Align::Left);
                    } else {
                        let half = (r.top + r.bottom) / 2 + self.px(2);
                        let first = RECT { top: r.top + self.px(8), bottom: half, ..text };
                        c.text(self.fonts.bold, &option.title, first, t.text, Align::Left);
                        let second = RECT { top: half - self.px(2), bottom: r.bottom - self.px(7), ..text };
                        c.text(self.fonts.note, &option.detail, second, t.muted, Align::Left);
                    }
                }
                Shape::Checks => {
                    if hovered || is_on {
                        c.round(r, self.px(9), Some(if is_on { selected } else { t.hover }), None);
                    }
                    let size = self.px(18);
                    let check = rect(r.left + self.px(9), (r.top + r.bottom - size) / 2, size, size);
                    self.paint_check(c, check, is_on);
                    let tag_w = text_width(self.fonts.small, &option.tag);
                    let tag = RECT { left: r.right - self.px(8) - tag_w, ..r };
                    c.text(self.fonts.small, &option.tag, tag, t.muted, Align::Left);
                    let text = RECT { left: check.right + self.px(9), right: tag.left - self.px(4), ..r };
                    c.text(self.fonts.text, &option.title, text, t.text, Align::Left);
                }
            }
        }
    }

    pub(super) fn paint_check(&self, c: &Canvas, r: RECT, is_on: bool) {
        let t = &self.theme;
        let (fill, border) = if is_on { (t.accent, t.accent) } else { (t.popover, t.muted) };
        c.round(r, self.px(5), Some(fill), Some(border));
        if is_on {
            let at = |x: i32, y: i32| ((r.left + self.px(x)) as f32, (r.top + self.px(y)) as f32);
            c.line(&[at(4, 9), at(8, 13), at(14, 5)], t.on_accent, 1.8 * self.dpi as f32 / 96.0);
        }
    }

    /// Muestra de una imagen, entera y sin deformar.
    fn paint_picture(&self, c: &Canvas, preview: &Preview, r: RECT) {
        let t = &self.theme;
        c.round(r, self.px(10), Some(t.raised), Some(t.border));
        let Some((pixels, w, h)) = preview else { return };
        let room = inset(r, self.px(8));
        let (rw, rh) = (f64::from(room.right - room.left), f64::from(room.bottom - room.top));
        let k = (rw / f64::from(*w)).min(rh / f64::from(*h)).min(3.0);
        let (sw, sh) = (((f64::from(*w) * k) as i32).max(1), ((f64::from(*h) * k) as i32).max(1));
        c.image(pixels, (*w, *h), rect((r.left + r.right - sw) / 2, (r.top + r.bottom - sh) / 2, sw, sh), true);
    }

    /// El sello a tamaño reducido, si hace falta, sobre un papel.
    fn paint_seal_preview(&self, c: &Canvas, seal: &Seal, r: RECT) {
        let t = &self.theme;
        c.round(r, self.px(10), Some(PAPER), Some(t.border));
        let lines = || {
            std::iter::once((&seal.title, seals::TITLE_SIZE, 600))
                .chain(seal.lines.iter().map(|l| (l, seals::LINE_SIZE, 400)))
        };
        let room = (f64::from(r.right - r.left - self.px(24)), f64::from(r.bottom - r.top - self.px(16)));
        // Escala de puntos a píxeles: algo mayor que en la página al 100 %.
        let mut scale = f64::from(self.dpi) / 72.0 * 1.15;
        let color = rgb(seal.color);
        for _ in 0..2 {
            let size = |points: f32| (f64::from(points) * scale).round().max(5.0) as i32;
            let fonts: Vec<HFONT> = lines().map(|(_, s, weight)| gfx::font("Arial", size(s), weight)).collect();
            let widest = lines().zip(&fonts).map(|((l, ..), f)| gfx::plain_width(*f, l)).max().unwrap_or(0);
            let pad = (seals::PADDING * scale) as i32;
            let tall: i32 = lines().map(|(_, s, _)| (f64::from(s) * 1.32 * scale) as i32).sum();
            let (w, h) = (widest + pad * 2, tall + pad * 2);
            let fits = (room.0 / f64::from(w)).min(room.1 / f64::from(h));
            if fits >= 1.0 {
                let all = rect((r.left + r.right - w) / 2, (r.top + r.bottom - h) / 2, w, h);
                c.outline(all, color, (1.6 * scale) as f32);
                c.outline(inset(all, (3.6 * scale) as i32), color, (0.6 * scale) as f32);
                let mut y = all.top + pad;
                for ((line, s, _), font) in lines().zip(&fonts) {
                    let height = (f64::from(s) * 1.32 * scale) as i32;
                    c.plain(*font, line, RECT { top: y, bottom: y + height, ..all }, color, Align::Center);
                    y += height;
                }
            }
            for font in fonts {
                // SAFETY: fuente propia, ya sin seleccionar.
                unsafe { DeleteObject(font) };
            }
            if fits >= 1.0 {
                break;
            }
            scale *= fits * 0.96;
        }
    }
}
