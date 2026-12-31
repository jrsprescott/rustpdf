//! Dibujo de la ventana.

use windows_sys::Win32::Graphics::Gdi::HDC;

use super::form::Look;
use super::input::SIGNATURE_INK;
use super::*;
use crate::gfx::{Align, Canvas, contains, inset};
use crate::i18n::tr;
use crate::pdfium::Markup;
use crate::ribbon::Icon;
use crate::signature::{Integrity, Revocation, Trust, Verdict};
use crate::theme::{Color, Hue, mix};

const HIT: Color = 0xFF_D700;
const CURRENT_HIT: Color = 0xFF_7800;
pub(super) const PAPER: Color = 0xFF_FFFF;

pub(super) fn rgb(c: Rgb) -> Color {
    u32::from(c.0) << 16 | u32::from(c.1) << 8 | u32::from(c.2)
}

impl App {
    /// Dibuja la ventana. Fuera de `zone` no cambia nada, y así cuesta mucho menos.
    pub fn paint(&self, target: HDC, zone: RECT) {
        let (w, h) = self.client();
        if w <= 0 || h <= 0 {
            return;
        }
        let c = Canvas::within(target, (w, h), zone);
        let area = self.area();
        c.fill(rect(0, 0, w, h), if self.is_presenting() { 0 } else { self.theme.canvas });
        if self.is_ready() {
            c.clipped(area, || self.paint_pages(&c));
            self.paint_scroll_bar(&c);
        } else {
            self.paint_start(&c, area);
        }
        if !self.full_screen {
            self.paint_bars(&c, w, h);
            if let Some(release) = update::shown() {
                self.paint_update(&c, &release);
            }
            if self.has_side() {
                self.paint_side(&c);
            }
            if self.has_elements() {
                self.paint_elements(&c);
            }
            if self.has_chat() {
                self.paint_chat(&c);
            }
        }
        for hot in &self.hots {
            self.paint_hot(&c, hot);
        }
        self.paint_bar(&c);
        self.paint_toast(&c);
        self.paint_notice(&c, area);
        if self.modal.is_some() {
            self.paint_modal(&c, w, h);
        } else {
            self.paint_hint(&c, w, h);
        }
        if let Some(hot) = self.all_hots().iter().rev().find(|h| self.focused == Some(h.item)) {
            let is_switch = matches!((&self.modal, hot.item), (Some(Modal::Form(f)), Item::Choice(row, _))
                if f.rows.get(row).is_some_and(|r| r.look == Look::Switch));
            // El rótulo de un interruptor llega hasta el borde: el anillo va por fuera.
            let (dx, dy) = if is_switch { (self.px(8), 0) } else { (-self.px(1), -self.px(1)) };
            let r = hot.rect;
            let r = RECT { left: r.left - dx, top: r.top - dy, right: r.right + dx, bottom: r.bottom + dy };
            let on_strip = matches!(hot.item, Item::UpdateNotes | Item::UpdateClose);
            let color = if on_strip { self.theme.on_accent } else { self.theme.text };
            c.ring(r, self.px(8), color, 2.0 * self.dpi as f32 / 96.0);
        }
        c.present();
    }

    // ---- Barras ----

    fn paint_bars(&self, c: &Canvas, w: i32, h: i32) {
        let t = &self.theme;
        let (title, ribbon) = (self.px(TITLE_H), self.px(RIBBON_H));
        c.fill(rect(0, 0, w, title + ribbon), t.surface);
        c.fill(rect(0, title + ribbon - 1, w, 1), t.border);
        // Fondo común de las pestañas, como un control segmentado.
        let tabs = self.hots.iter().filter(|h| matches!(h.item, Item::Tab(_) | Item::MoreTabs)).map(|h| h.rect);
        if let Some(all) = tabs.reduce(|a, b| RECT { right: b.right, ..a }) {
            c.round(inset(all, -self.px(3)), self.px(11), Some(mix(t.canvas, t.surface, 60)), None);
        }
        let groups = self.ribbon_groups(w);
        for (i, group) in groups.iter().enumerate() {
            let r = group.rect;
            c.text(
                self.fonts.small,
                group.name,
                RECT { top: r.bottom - self.px(GROUP_H), ..r },
                t.muted,
                Align::Center,
            );
            if i > 0 {
                c.fill(rect(r.left - self.px(7), r.top + self.px(4), 1, r.bottom - r.top - self.px(8)), t.border);
            }
        }
        if self.docs_height() > 0 {
            let strip = rect(0, title + ribbon, w, self.px(DOCS_H));
            c.fill(strip, t.canvas);
            c.fill(rect(0, strip.bottom - 1, w, 1), t.border);
        }
        let bar = rect(0, h - self.px(STATUS_H), w, self.px(STATUS_H));
        c.fill(bar, t.surface);
        c.fill(rect(0, bar.top, w, 1), t.border);
        if !self.is_ready() {
            return;
        }
        let s = self.search_box;
        c.round(s, self.px(8), Some(t.raised), Some(t.border));
        let lens = RECT { right: s.left + self.px(28), ..s };
        c.text(self.fonts.icons, "\u{E721}", lens, t.muted, Align::Center);
        c.text(self.fonts.small, &self.hits_text(), self.hits_label, t.muted, Align::Center);
        let page = RECT {
            left: self.count_label.left - self.px(48),
            right: self.count_label.left - self.px(4),
            ..self.count_label
        };
        c.round(page, self.px(6), Some(t.raised), Some(t.border));
        let count = format!("de {}", self.layout.len());
        c.text(self.fonts.small, &count, self.count_label, t.muted, Align::Left);
        let zoom = format!("{:.0} %", self.layout.zoom() * 100.0);
        c.text(self.fonts.small, &zoom, self.zoom_label, t.text, Align::Center);
        let middle = RECT { left: w / 4, right: w * 3 / 4, ..bar };
        let text = match (&self.progress, self.marked.len()) {
            (Some(p), _) => p.clone(),
            (None, n) if n > 1 => format!("{n} páginas marcadas"),
            _ => String::new(),
        };
        c.text(
            self.fonts.small,
            &text,
            middle,
            if self.progress.is_some() { t.accent } else { t.muted },
            Align::Center,
        );
    }

    pub(super) fn paint_hot(&self, c: &Canvas, hot: &Hot) {
        let t = &self.theme;
        let (r, hovered, enabled) = (hot.rect, self.hover == Some(hot.item), self.is_enabled(hot.item));
        let ink = if enabled { t.text } else { mix(t.muted, t.surface, 130) };
        match hot.item {
            Item::Small(b) => {
                if self.is_active(b.cmd) {
                    c.round(r, self.px(7), Some(mix(t.surface, t.accent, 40)), None);
                } else if hovered && enabled {
                    c.round(r, self.px(7), Some(t.hover), None);
                }
                let Icon::Glyph(g) = b.icon else { return };
                // En la barra de título cada botón lleva el color de su familia; la de estado es discreta.
                let is_top = r.bottom <= self.px(TITLE_H) && !matches!(b.cmd, Cmd::PrevHit | Cmd::NextHit);
                if !is_top {
                    c.text(self.fonts.icons, g, r, ink, Align::Center);
                    return;
                }
                let hue = b.cmd.hue();
                let tile = inset(r, self.px(1));
                if enabled {
                    let back = if hovered { mix(t.surface, t.hue(hue), 70) } else { t.soft(hue) };
                    c.round(tile, self.px(9), Some(back), None);
                }
                c.text(self.fonts.icons, g, r, if enabled { t.hue(hue) } else { ink }, Align::Center);
                if b.cmd == Cmd::Save && self.is_dirty() {
                    // Quedan cambios sin guardar.
                    let k = self.px(9);
                    let dot = rect(r.right - k, r.top, k, k);
                    c.ellipse(dot, Some(t.hue(Hue::Amber)), Some((t.surface, 1.5)));
                }
            }
            Item::Ribbon(b) => self.paint_ribbon_button(c, b, r, hovered && enabled, ink),
            Item::Tab(tab) => {
                let label = ribbon::TABS.iter().find(|(x, _)| *x == tab).map_or("", |(_, l)| l);
                if self.tab == tab {
                    c.shadow(r, self.px(8), self.px(3), 22);
                    c.round(r, self.px(8), Some(if t.is_dark { t.hover } else { t.surface }), None);
                } else if hovered {
                    c.round(r, self.px(8), Some(mix(t.canvas, t.surface, 150)), None);
                }
                let color = if self.tab == tab {
                    t.accent
                } else if hovered {
                    t.text
                } else {
                    t.muted
                };
                c.text(self.fonts.bold, label, r, color, Align::Center);
            }
            Item::MoreTabs => {
                if hovered {
                    c.round(r, self.px(8), Some(mix(t.canvas, t.surface, 150)), None);
                }
                c.text(self.fonts.icons, "\u{E712}", r, if hovered { t.text } else { t.muted }, Align::Center);
            }
            Item::Color(color) => {
                let current = if self.uses_highlight() { self.highlight } else { self.color };
                // Siempre redondo, aunque la celda sea más alta que ancha.
                let side = (r.right - r.left).min(r.bottom - r.top);
                let dot = rect((r.left + r.right - side) / 2, (r.top + r.bottom - side) / 2, side, side);
                if current == color {
                    c.ellipse(inset(dot, self.px(2)), None, Some((t.accent, 1.8)));
                }
                let grown = if hovered && current != color { 4 } else { 5 };
                c.ellipse(inset(dot, self.px(grown)), Some(rgb(color)), Some((t.border, 1.0)));
            }
            Item::Width(v) => {
                if self.width == v {
                    c.round(r, self.px(6), Some(mix(t.surface, t.accent, 40)), None);
                } else if hovered {
                    c.round(r, self.px(6), Some(t.hover), None);
                }
                let y = (r.top + r.bottom) as f32 / 2.0;
                let (a, b) = (r.left as f32 + self.px(6) as f32, r.right as f32 - self.px(6) as f32);
                c.line(&[(a, y), (b, y)], t.text, v * self.dpi as f32 / 96.0);
            }
            Item::Font | Item::Size => {
                let r =
                    RECT { top: r.top + self.px(1), right: r.right - self.px(3), bottom: r.bottom - self.px(1), ..r };
                c.round(r, self.px(6), Some(if hovered { t.hover } else { t.raised }), Some(t.border));
                let arrow = RECT { left: r.right - self.px(17), ..r };
                c.text(self.fonts.mini, "\u{E70D}", arrow, t.muted, Align::Center);
                let inner = RECT { left: r.left + self.px(7), right: arrow.left, ..r };
                let text = if hot.item == Item::Font { self.font.clone() } else { elements::points(self.text_size) };
                c.plain(self.fonts.small, &text, inner, t.text, Align::Left);
            }
            Item::Bold | Item::Italic => {
                let is_on = if hot.item == Item::Bold { self.bold } else { self.italic };
                if is_on {
                    c.round(r, self.px(6), Some(mix(t.surface, t.accent, 50)), None);
                } else if hovered {
                    c.round(r, self.px(6), Some(t.hover), None);
                }
                let glyph = if hot.item == Item::Bold { "\u{E8DD}" } else { "\u{E8DB}" };
                c.text(self.fonts.icons, glyph, r, if is_on { t.accent } else { t.text }, Align::Center);
            }
            Item::EditPicked | Item::DeletePicked => {
                if hovered {
                    c.round(r, self.px(6), Some(t.hover), None);
                }
                let has_label = r.right - r.left > self.px(40);
                let icon = if has_label { RECT { right: r.left + self.px(32), ..r } } else { r };
                let glyph = match hot.item {
                    Item::DeletePicked => "\u{E74D}",
                    _ if has_label && !self.is_text_picked => "\u{E771}",
                    _ => "\u{E70F}",
                };
                c.text(self.fonts.icons, glyph, icon, t.text, Align::Center);
                if has_label {
                    c.text(self.fonts.text, self.edit_label(), RECT { left: icon.right, ..r }, t.text, Align::Left);
                }
            }
            Item::Side(side) => {
                let label = match side {
                    Side::Thumbs => "Páginas",
                    Side::Outline => "Índice",
                    Side::Signatures => "Firmas",
                };
                let color = if self.side == side { t.accent } else { t.muted };
                let pill = inset(r, self.px(2));
                if self.side == side {
                    c.shadow(pill, self.px(7), self.px(2), 18);
                    c.round(pill, self.px(7), Some(if t.is_dark { t.hover } else { t.surface }), None);
                } else if hovered {
                    c.round(pill, self.px(7), Some(mix(t.raised, t.hover, 200)), None);
                }
                c.text(self.fonts.note, label, pill, color, Align::Center);
            }
            Item::OpenBig => {
                c.round(r, self.px(12), Some(if hovered { mix(t.accent, t.text, 40) } else { t.accent }), None);
                let icon = RECT { left: r.left + self.px(12), right: r.left + self.px(38), ..r };
                c.text(self.fonts.icons, "\u{E8E5}", icon, t.on_accent, Align::Center);
                let text = RECT { left: icon.right + self.px(4), ..r };
                c.text(self.fonts.bold, "Abrir PDF", text, t.on_accent, Align::Left);
            }
            Item::Card(b) => {
                if hovered {
                    c.shadow(r, self.px(14), self.px(10), 40);
                }
                c.round(r, self.px(14), Some(t.surface), Some(if hovered { t.accent } else { t.border }));
                let size = self.px(40);
                let back = rect((r.left + r.right - size) / 2, r.top + self.px(12), size, size);
                if matches!(b.icon, Icon::Glyph(_)) {
                    c.round(back, self.px(12), Some(t.soft(b.cmd.hue())), None);
                }
                self.paint_icon(c, b.icon, back, t.hue(b.cmd.hue()));
                let label =
                    RECT { left: r.left + self.px(4), right: r.right - self.px(4), top: back.bottom + self.px(4), ..r };
                c.text(self.fonts.note, b.label, label, t.text, Align::Center);
            }
            Item::Recent(i) => self.paint_recent(c, i, r, hovered),
            Item::ElementsClose => {
                if hovered {
                    c.round(r, self.px(8), Some(t.hover), None);
                }
                c.text(self.fonts.icons, "\u{E711}", r, t.muted, Align::Center);
            }
            Item::Reopen => {
                c.round(r, self.px(9), Some(if hovered { t.hover } else { t.surface }), Some(t.border));
                let icon = RECT { left: r.left + self.px(8), right: r.left + self.px(32), ..r };
                c.text(self.fonts.icons, "\u{E81C}", icon, t.accent, Align::Center);
                let text = RECT { left: icon.right + self.px(4), ..r };
                c.text(self.fonts.text, "Reabrir lo último", text, t.text, Align::Left);
            }
            Item::Banner => self.paint_banner(c, r),
            Item::Danger => self.paint_danger(c, r),
            Item::Update => {
                let fill = if hovered { mix(t.on_accent, t.accent, 40) } else { t.on_accent };
                c.round(r, self.px(8), Some(fill), None);
                c.text(self.fonts.bold, "Actualizar", r, t.accent, Align::Center);
            }
            Item::UpdateNotes | Item::UpdateClose => {
                let line = (hovered || hot.item == Item::UpdateNotes).then_some(t.on_accent);
                c.round(r, self.px(8), None, line);
                let (font, text) = match hot.item {
                    Item::UpdateNotes => (self.fonts.bold, "Ver novedades"),
                    _ => (self.fonts.icons, "\u{E711}"),
                };
                c.text(font, text, r, t.on_accent, Align::Center);
            }
            Item::ToastOpen | Item::ToastShow | Item::ToastClose => {}
            Item::Doc(i) => {
                let is_current = self.doc_at == i;
                let back =
                    if is_current { t.surface } else { mix(t.canvas, t.surface, if hovered { 160 } else { 70 }) };
                c.round(r, self.px(7), Some(back), Some(t.border));
                let color = if is_current { t.accent } else { t.text };
                let text = RECT { left: r.left + self.px(12), right: r.right - self.px(30), ..r };
                let name = self.docs.get(i).map_or("", String::as_str);
                c.plain(if is_current { self.fonts.bold } else { self.fonts.text }, name, text, color, Align::Left);
            }
            Item::DocClose(_) | Item::DangerClose => {
                if hovered {
                    c.round(r, self.px(6), Some(t.hover), None);
                }
                c.text(self.fonts.icons, "\u{E711}", r, t.muted, Align::Center);
            }
            Item::ChatClose
            | Item::ChatClear
            | Item::ChatSend
            | Item::ChatStop
            | Item::ChatSummary
            | Item::ChatQuestions
            | Item::ChatSaved(_)
            | Item::ChatCopy(_)
            | Item::ChatPage(..)
            | Item::ChatModel(_)
            | Item::ChatImport => self.paint_chat_item(c, hot, hovered),
            // Se dibujan con su cuadro.
            _ => {}
        }
    }

    fn paint_ribbon_button(&self, c: &Canvas, b: &Button, r: RECT, hovered: bool, ink: Color) {
        let t = &self.theme;
        let active = self.is_active(b.cmd);
        let (color, enabled) = (t.hue(b.cmd.hue()), self.can_run(b.cmd));
        if active {
            c.round(r, self.px(10), Some(mix(t.surface, color, 30)), None);
        } else if hovered {
            c.round(r, self.px(10), Some(mix(t.surface, color, 16)), None);
        }
        let compact = r.right - r.left < self.px(50);
        let icon = if compact { r } else { RECT { bottom: r.top + self.px(38), top: r.top + self.px(2), ..r } };
        if enabled && matches!(b.icon, Icon::Glyph(_) | Icon::Line) {
            // Ficha del color de su familia: llena si es lo que se está usando.
            let k = self.px(32);
            let (x, y) = ((icon.left + icon.right - k) / 2, (icon.top + icon.bottom - k) / 2);
            let tile = rect(x, y, k, k);
            let back = match (active, hovered) {
                (true, _) => color,
                (_, true) => mix(t.surface, color, 72),
                _ => t.soft(b.cmd.hue()),
            };
            c.round(tile, self.px(10), Some(back), None);
            self.paint_icon(c, b.icon, icon, if active { t.on_accent } else { color });
        } else {
            self.paint_icon(c, b.icon, icon, ink);
        }
        if !compact {
            let ink = if active { color } else { ink };
            c.text(self.fonts.small, b.label, RECT { top: r.top + self.px(38), ..r }, ink, Align::Center);
        }
    }

    fn paint_icon(&self, c: &Canvas, icon: Icon, r: RECT, ink: Color) {
        let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let at = |x: i32, y: i32| ((cx + self.px(x)) as f32, (cy + self.px(y)) as f32);
        let thick = self.dpi as f32 / 96.0;
        match icon {
            Icon::Glyph(g) => c.text(self.fonts.ribbon, g, r, ink, Align::Center),
            Icon::Badge(letter, color) => {
                let size = self.px(24);
                let b = rect(cx - size / 2, cy - size / 2, size, size);
                c.round(b, self.px(5), Some(color), None);
                c.text(self.fonts.bold, letter, b, PAPER, Align::Center);
            }
            Icon::Line => c.line(&[at(-9, 8), at(9, -8)], ink, 1.6 * thick),
            Icon::Mark(kind) => {
                let color = rgb(if kind == Markup::Highlight { self.highlight } else { self.color });
                if kind == Markup::Highlight {
                    let b = rect(cx - self.px(12), cy - self.px(11), self.px(24), self.px(23));
                    c.round(b, self.px(4), Some(color), None);
                    c.text(self.fonts.mark, "A", r, 0x1C_2333, Align::Center);
                    return;
                }
                c.text(self.fonts.mark, "A", r, ink, Align::Center);
                match kind {
                    Markup::StrikeOut => c.line(&[at(-11, 1), at(11, 1)], color, 2.0 * thick),
                    Markup::Underline => c.line(&[at(-10, 13), at(10, 13)], color, 2.0 * thick),
                    _ => {
                        let wave: Vec<_> = (-5..=5).map(|i| at(i * 2, if i % 2 == 0 { 15 } else { 12 })).collect();
                        c.line(&wave, color, 1.4 * thick);
                    }
                }
            }
        }
    }

    pub(super) fn paint_button(&self, c: &Canvas, r: RECT, label: &str, primary: bool, hovered: bool) {
        let t = &self.theme;
        if primary {
            let fill = if hovered { mix(t.accent, t.text, 40) } else { t.accent };
            c.round(r, self.px(8), Some(fill), None);
            c.text(self.fonts.bold, label, r, t.on_accent, Align::Center);
        } else {
            c.round(r, self.px(8), Some(if hovered { t.hover } else { t.raised }), Some(t.border));
            c.text(self.fonts.text, label, r, t.text, Align::Center);
        }
    }

    // ---- Firmas ----

    /// Color y resumen del estado de las firmas.
    pub(super) fn signature_summary(&self) -> (Color, String) {
        let t = &self.theme;
        let total = self.signatures.len();
        let Some(last) = self.signatures.last() else { return (t.muted, "Comprobando la firma digital…".into()) };
        if self.signatures.iter().any(|s| s.integrity == Integrity::Broken) {
            return (t.error, "Firma digital NO VÁLIDA: el documento cambió después de firmarse".into());
        }
        if self.signatures.iter().any(|s| s.revocation == Revocation::Revoked) {
            return (
                t.error,
                format!("El certificado de la firma fue REVOCADO por su entidad emisora · {}", last.signer),
            );
        }
        // Lo añadido después de la última firma no lo firmó nadie, aunque se vea igual.
        if last.extended_later {
            return (
                t.warn,
                format!(
                    "Se añadió contenido después de la firma de {}: lo que ves puede no ser lo firmado",
                    last.signer
                ),
            );
        }
        let who = if total == 1 {
            last.signer.clone()
        } else {
            tr(&format!("{total} firmas · {}", last.signer)).into_owned()
        };
        if self.signatures.iter().any(|s| s.trust != Trust::Trusted) {
            return (
                t.warn,
                format!(
                    "Firmado por {who} · sin cambios, pero no se pudo confirmar el certificado. Mira el panel Firmas"
                ),
            );
        }
        let note = if self.signatures.iter().any(|s| s.revocation == Revocation::Pending) {
            " · consultando si el certificado sigue vigente…"
        } else if self.signatures.iter().any(|s| s.revocation == Revocation::Unavailable) {
            " · no se pudo consultar si fue revocado"
        } else {
            ""
        };
        (t.ok, tr(&format!("Firma digital válida · {who}")).into_owned() + &tr(note))
    }

    fn paint_banner(&self, c: &Canvas, r: RECT) {
        let t = &self.theme;
        let (color, text) = self.signature_summary();
        c.fill(r, mix(t.surface, color, 28));
        c.fill(RECT { top: r.bottom - 1, ..r }, mix(t.surface, color, 90));
        let icon = RECT { left: r.left + self.px(10), right: r.left + self.px(36), ..r };
        c.text(self.fonts.icons, "\u{E72E}", icon, color, Align::Center);
        let note = "Solo lectura";
        let end = c.measure(self.fonts.bold, note) + self.px(24);
        c.text(
            self.fonts.text,
            &text,
            RECT { left: r.left + self.px(42), right: r.right - end, ..r },
            t.text,
            Align::Left,
        );
        c.text(self.fonts.bold, note, RECT { left: r.right - end, ..r }, color, Align::Center);
    }

    /// Franja de versión nueva. Va en el color de acento entero para que no pase desapercibida.
    fn paint_update(&self, c: &Canvas, release: &Release) {
        let (t, r) = (&self.theme, self.update_rect());
        c.fill(r, t.accent);
        let icon = RECT { left: r.left + self.px(12), right: r.left + self.px(40), ..r };
        c.text(self.fonts.icons, "\u{E896}", icon, t.on_accent, Align::Center);
        let first = self.hots.iter().find(|h| h.item == Item::UpdateNotes);
        let right = first.map_or(r.right, |h| h.rect.left) - self.px(12);
        let text = RECT { left: icon.right + self.px(6), right, ..r };
        c.text(self.fonts.bold, &update::headline(release), text, t.on_accent, Align::Left);
    }

    /// Aviso de contenido peligroso.
    fn paint_danger(&self, c: &Canvas, r: RECT) {
        let t = &self.theme;
        c.fill(r, mix(t.surface, t.warn, 30));
        c.fill(RECT { top: r.bottom - 1, ..r }, mix(t.surface, t.warn, 90));
        let icon = RECT { left: r.left + self.px(10), right: r.left + self.px(36), ..r };
        c.text(self.fonts.icons, "\u{E7BA}", icon, t.warn, Align::Center);
        let note = "Ver detalles";
        let end = r.right - self.px(48);
        let start = end - c.measure(self.fonts.bold, note);
        let text = RECT { left: r.left + self.px(42), right: start - self.px(12), ..r };
        c.text(self.fonts.text, &crate::threats::summary(&self.threats), text, t.text, Align::Left);
        c.text(self.fonts.bold, note, RECT { left: start, right: end + self.px(4), ..r }, t.warn, Align::Left);
    }

    fn paint_signatures(&self, c: &Canvas, a: RECT) {
        let t = &self.theme;
        let mut y = a.top + self.px(8) - self.side_scroll;
        for s in &self.signatures {
            let card = rect(a.left + self.px(8), y, a.right - a.left - self.px(16), self.px(CARD_H));
            let (verdict, state) = s.verdict();
            let color = match verdict {
                Verdict::Good => t.ok,
                Verdict::Doubtful => t.warn,
                Verdict::Bad => t.error,
            };
            c.round(card, self.px(10), Some(t.raised), Some(t.border));
            let r = inset(card, self.px(10));
            c.text(self.fonts.bold, state, RECT { bottom: r.top + self.px(20), ..r }, color, Align::Left);
            let date = if s.date.is_empty() { "Sin fecha declarada" } else { &s.date };
            let mut detail = format!("{}\n{date} · {}\nEmisor: {}", s.signer, tr(&s.clock_text()), s.issuer);
            if s.is_accredited {
                detail.push_str("\nEntidad acreditada por el Indecopi.");
            }
            let revocation = s.revocation_text();
            if !revocation.is_empty() {
                detail.push_str(&format!("\n{revocation}"));
            }
            if !s.reason.is_empty() {
                detail.push_str(&format!("\nMotivo: {}", s.reason));
            }
            if s.extended_later {
                detail.push_str("\nDespués se añadió contenido (por ejemplo, otra firma).");
            }
            c.text(self.fonts.small, &detail, RECT { top: r.top + self.px(24), ..r }, t.text, Align::Wrap);
            y += self.px(CARD_H + 8);
        }
    }

    // ---- Panel lateral ----

    fn paint_side(&self, c: &Canvas) {
        let (t, area, list) = (&self.theme, self.area(), self.side_area());
        c.fill(RECT { left: 0, right: area.left, ..area }, t.surface);
        c.fill(RECT { left: area.left - 1, right: area.left, ..area }, t.border);
        let tabs = rect(self.px(6), area.top + self.px(4), area.left - self.px(12), self.px(32));
        c.round(tabs, self.px(9), Some(mix(t.raised, t.border, 120)), None);
        c.clipped(RECT { right: list.right - 1, ..list }, || match self.side {
            Side::Thumbs => self.paint_thumbs(c, list),
            Side::Outline => self.paint_outline(c, list),
            Side::Signatures => self.paint_signatures(c, list),
        });
    }

    fn paint_thumbs(&self, c: &Canvas, a: RECT) {
        let (t, tops, current) = (&self.theme, self.thumb_tops(), self.current_page());
        for page in self.visible_thumbs() {
            let (w, h) = self.thumb_size(page);
            let r = rect((a.left + a.right - w) / 2, a.top + tops[page] - self.side_scroll, w, h);
            let is_marked = self.marked.contains(&page);
            if is_marked {
                c.round(inset(r, -self.px(7)), self.px(8), Some(mix(t.surface, t.accent, 50)), None);
            }
            self.paint_sheet_shadow(c, r, if is_marked { mix(t.surface, t.accent, 50) } else { t.surface });
            c.fill(r, PAPER);
            if let Some((region, pixels)) = self.thumbs.get(&page) {
                c.image(pixels, (region.w, region.h), r, true);
            }
            let border = if page == current { (t.accent, 2.0) } else { (t.border, 1.0) };
            c.outline(r, border.0, border.1);
            let label = rect(a.left, r.bottom + self.px(4), a.right - a.left, self.px(18));
            let color = if page == current { t.accent } else { t.muted };
            c.text(self.fonts.small, &(page + 1).to_string(), label, color, Align::Center);
        }
        // Dónde quedaría lo que se arrastra.
        if let Drag::Pages { pages, before: Some(before), .. } = &self.drag {
            let y = a.top + tops[*before] - self.side_scroll - self.px(6);
            let line = rect(a.left + self.px(10), y - self.px(2), a.right - a.left - self.px(20), self.px(3));
            c.round(line, self.px(2), Some(t.accent), None);
            if pages.len() > 1 {
                let badge = rect(a.right - self.px(44), y - self.px(11), self.px(28), self.px(21));
                c.round(badge, self.px(10), Some(t.accent), None);
                c.text(self.fonts.small, &pages.len().to_string(), badge, t.on_accent, Align::Center);
            }
        }
    }

    /// Relieve de una hoja, con rellenos lisos: es lo que más se repite al desplazarse.
    fn paint_sheet_shadow(&self, c: &Canvas, r: RECT, back: Color) {
        for (d, strength) in [(4, 12), (3, 18), (2, 26), (1, 40)] {
            let d = self.px(d);
            let layer = RECT { left: r.left - d, top: r.top - d / 2, right: r.right + d, bottom: r.bottom + d + d / 2 };
            c.fill(layer, mix(back, 0x0A_1020, if self.theme.is_dark { strength * 2 } else { strength }));
        }
    }

    fn paint_outline(&self, c: &Canvas, a: RECT) {
        let t = &self.theme;
        if self.outline.is_empty() {
            let r = inset(a, self.px(14));
            c.text(self.fonts.small, "Este documento no tiene índice.", r, t.muted, Align::Wrap);
        }
        let row = self.px(28);
        for (i, (level, title, target)) in self.outline.iter().enumerate() {
            let y = a.top + self.px(6) + row * i as i32 - self.side_scroll;
            if y + row < a.top || y > a.bottom {
                continue;
            }
            let left = a.left + self.px(12) + self.px(12) * (*level).min(5) as i32;
            let color = if target.is_some() { t.text } else { t.muted };
            if self.outline_at == Some(i) {
                let back = rect(a.left + self.px(6), y, a.right - a.left - self.px(12), row);
                c.round(back, self.px(6), Some(mix(t.canvas, t.accent, 50)), None);
            }
            c.plain(self.fonts.small, title, rect(left, y, a.right - left - self.px(8), row), color, Align::Left);
        }
    }

    // ---- Páginas ----

    fn paint_pages(&self, c: &Canvas) {
        let (t, turns) = (&self.theme, self.layout.rotation());
        let paper = match self.tint {
            Tint::Dark => 0x14_1B29,
            Tint::Sepia => 0xF6_E8CD,
            Tint::None => PAPER,
        };
        for page in self.visible_pages() {
            let Some(r) = self.layout.rect(page).map(|r| self.on_screen(r)) else { continue };
            let sheet = to_rect(r);
            if !self.is_presenting() {
                self.paint_sheet_shadow(c, sheet, t.canvas);
            }
            c.fill(sheet, paper);
            if let Some(b) = self.bitmaps.get(&page).filter(|b| b.region.rotation == turns) {
                // Con otro zoom se estira la imagen anterior hasta que llega la nueva.
                let (sx, sy) = (r.w / f64::from(b.region.full.0), r.h / f64::from(b.region.full.1));
                let dest = to_rect(PxRect {
                    x: r.x + f64::from(b.region.x) * sx,
                    y: r.y + f64::from(b.region.y) * sy,
                    w: f64::from(b.region.w) * sx,
                    h: f64::from(b.region.h) * sy,
                });
                c.image(&b.pixels, (b.region.w, b.region.h), dest, false);
            }
            if self.is_presenting() {
                continue;
            }
            for (i, hit) in self.hits.pages.get(&page).into_iter().flatten().enumerate() {
                let color = if self.hits.current == Some((page, i)) { CURRENT_HIT } else { HIT };
                for line in hit {
                    c.tint(to_rect(within(*line, r, turns)), color, 110);
                }
            }
            if self.tool == Tool::Link {
                for link in self.pages.get(&page).into_iter().flat_map(|p| &p.links) {
                    c.outline(to_rect(within(link.rect, r, turns)), LIGHT.accent, 1.5);
                }
            }
            for (_, mark) in self.censor.iter().filter(|m| m.0 == page) {
                let zone = to_rect(within(*mark, r, turns));
                c.tint(zone, LIGHT.error, 70);
                c.outline(zone, LIGHT.error, 1.5);
            }
            for line in self.selection_rects(page) {
                c.tint(to_rect(within(line, r, turns)), LIGHT.accent, 80);
            }
        }
        self.paint_drag(c);
        let moving = match &self.drag {
            Drag::Object { page, rect, .. } => Some((*page, *rect)),
            _ => self.picked.map(|(p, _, r)| (p, r)),
        };
        if let Some(r) = moving.and_then(|(p, r)| self.rect_on_screen(p, r)) {
            let k = self.px(5);
            if let Some((page, m)) = self.measure_shown() {
                // Una medida se ajusta por sus puntos.
                let on_screen = |p: &Point| self.rect_on_screen(page, Rect { x0: p.0, y0: p.1, x1: p.0, y1: p.1 });
                let mut points: Vec<RECT> = m.points.iter().filter_map(on_screen).collect();
                if matches!(self.drag, Drag::Object { .. }) {
                    points.extend(points.first().copied().filter(|_| m.is_area));
                    let line: Vec<_> = points.iter().map(|p| (p.left as f32, p.top as f32)).collect();
                    c.line(&line, rgb(m.drawn.color), (f64::from(m.drawn.width) * self.scale()).max(1.0) as f32);
                }
                for p in points {
                    let spot = rect(p.left - k, p.top - k, k * 2, k * 2);
                    c.ellipse(spot, Some(PAPER), Some((LIGHT.accent, 2.0)));
                }
                return;
            }
            // Algo separado, para no tapar el borde de lo elegido.
            let r = inset(r, -self.px(4));
            c.outline(r, LIGHT.accent, 1.5);
            let k = self.px(4);
            let corners = [(r.left, r.top), (r.right, r.top), (r.left, r.bottom), (r.right, r.bottom)];
            for (x, y) in corners.into_iter().filter(|_| self.can_move_picked()) {
                c.ellipse(rect(x - k, y - k, k * 2, k * 2), Some(PAPER), Some((LIGHT.accent, 1.5)));
            }
        }
        if let (Some(i), None) = (&self.inline, &self.modal) {
            // Recuadro del campo donde se escribe.
            if let Some(r) = self.inline_rect(i) {
                let r = inset(r, -self.px(4));
                c.ring(r, self.px(3), LIGHT.accent, 1.5);
                if self.inline_edge().is_some() {
                    // Tirador para cambiar el ancho.
                    let (w, h) = (self.px(8), self.px(18).min(r.bottom - r.top));
                    let grip = rect(r.right - w / 2, (r.top + r.bottom - h) / 2, w, h);
                    c.round(grip, w / 2, Some(PAPER), Some(LIGHT.accent));
                }
            }
        }
    }

    /// Vista previa de lo que se está dibujando.
    fn paint_drag(&self, c: &Canvas) {
        let width = (f64::from(self.width) * self.scale()).max(1.0) as f32;
        let color = rgb(self.color);
        let line = |page: usize, points: &[Point]| {
            let Some(r) = self.layout.rect(page).map(|r| self.on_screen(r)) else { return };
            let turns = self.layout.rotation();
            let points: Vec<_> = points
                .iter()
                .map(|p| {
                    let q = within(Rect { x0: p.0, y0: p.1, x1: p.0, y1: p.1 }, r, turns);
                    (q.x as f32, q.y as f32)
                })
                .collect();
            c.line(&points, color, width);
        };
        match &self.drag {
            Drag::Stroke { page, points } => line(*page, &smooth(points)),
            Drag::Shape { page, from, to } => {
                let all =
                    Rect { x0: from.0.min(to.0), y0: from.1.min(to.1), x1: from.0.max(to.0), y1: from.1.max(to.1) };
                match (self.tool, self.rect_on_screen(*page, all)) {
                    (Tool::Rectangle, Some(r)) => c.outline(r, color, width),
                    (Tool::Redact, Some(r)) => c.outline(r, LIGHT.error, 2.0),
                    (Tool::Ellipse, Some(r)) => c.ellipse(r, None, Some((color, width))),
                    (Tool::Arrow, _) => arrow(*from, *to, self.aspect(*page)).iter().for_each(|s| line(*page, s)),
                    (Tool::Link | Tool::Snapshot | Tool::Field, Some(r)) => c.outline(r, LIGHT.accent, 2.0),
                    (Tool::Distance, _) => {
                        line(*page, &[*from, *to]);
                        self.paint_measure(c, *page, *to, &self.scale_used().distance(*from, *to, self.paper(*page)));
                    }
                    (Tool::Callout, _) => arrow(*to, *from, self.aspect(*page)).iter().for_each(|s| line(*page, s)),
                    _ => line(*page, &[*from, *to]),
                }
            }
            _ => {}
        }
        if let Some((page, points, to)) = &self.outline_drawn {
            let mut all = points.clone();
            all.push(*to);
            all.push(points[0]);
            line(*page, &all);
            if points.len() > 1 {
                all.pop();
                self.paint_measure(c, *page, *to, &self.scale_used().area(&all, self.paper(*page)));
            }
        }
    }

    /// Resultado de una medida mientras se dibuja, junto al ratón.
    fn paint_measure(&self, c: &Canvas, page: usize, at: Point, text: &str) {
        let Some(r) = self.rect_on_screen(page, Rect { x0: at.0, y0: at.1, x1: at.0, y1: at.1 }) else { return };
        let (w, h) = (gfx::text_width(self.fonts.note, text) + self.px(16), self.px(24));
        let area = self.area();
        let x = (r.left + self.px(14)).min(area.right - w);
        let tag = rect(x, (r.top - h - self.px(6)).max(area.top), w, h);
        c.round(tag, self.px(6), Some(self.theme.surface), Some(self.theme.border));
        c.text(self.fonts.note, text, tag, self.theme.text, Align::Center);
    }

    fn paint_scroll_bar(&self, c: &Canvas) {
        if let Some((_, thumb)) = self.scroll_bar() {
            let active = matches!(self.drag, Drag::ScrollBar { .. });
            let t = &self.theme;
            let color = if active { t.accent } else { mix(t.canvas, t.muted, 140) };
            let r = RECT { left: thumb.left + self.px(3), right: thumb.right - self.px(3), ..thumb };
            c.round(r, self.px(3), Some(color), None);
        }
    }

    // ---- Pantalla inicial ----

    /// Mensaje de la pantalla sin documento.
    pub(super) fn start_message(&self) -> String {
        match &self.state {
            State::Loading => "Abriendo…".into(),
            State::Password { wrong: false } => "Este PDF está protegido. Escribe la contraseña y pulsa Intro.".into(),
            State::Password { wrong: true } => "Contraseña incorrecta. Inténtalo de nuevo.".into(),
            State::Failed(e) => e.clone(),
            _ => "Lee, firma, comenta, edita y convierte. También puedes arrastrar un PDF aquí.".into(),
        }
    }

    fn paint_start(&self, c: &Canvas, area: RECT) {
        let t = &self.theme;
        match &self.state {
            State::Loading | State::Password { .. } => {}
            _ => {
                let hero = self.hero();
                c.shadow(hero, self.px(18), self.px(10), 12);
                c.round(hero, self.px(18), Some(t.surface), Some(t.border));
                let badge = rect(hero.left + self.px(28), hero.top + self.px(30), self.px(56), self.px(56));
                c.logo(badge);
                let open = self.hots.iter().find(|h| h.item == Item::OpenBig).map_or(hero.right, |h| h.rect.left);
                let text = RECT { left: badge.right + self.px(20), right: open - self.px(20), ..hero };
                let first = RECT { top: hero.top + self.px(22), bottom: hero.top + self.px(58), ..text };
                c.text(self.fonts.title, "RustPDF", first, t.text, Align::Left);
                let color = if matches!(self.state, State::Failed(_)) { t.error } else { t.muted };
                let second = RECT { top: first.bottom + self.px(2), bottom: hero.bottom - self.px(8), ..text };
                c.text(self.fonts.text, &self.start_message(), second, color, Align::Wrap);
                let line = |top: i32| rect(hero.left, hero.bottom + top, hero.right - hero.left, self.px(24));
                c.text(self.fonts.heading, "Crear un PDF", line(self.px(16)), t.text, Align::Left);
                if !self.settings.borrow().recent.is_empty() {
                    c.text(self.fonts.heading, "Recientes", line(self.px(156)), t.text, Align::Left);
                }
                let foot = RECT { top: area.bottom - self.px(30), ..area };
                c.plain(self.fonts.small, concat!("RustPDF ", env!("CARGO_PKG_VERSION")), foot, t.muted, Align::Center);
                return;
            }
        }
        let middle = (area.top + area.bottom) / 2;
        let r = RECT { top: middle - self.px(20), bottom: middle + self.px(20), ..area };
        c.text(self.fonts.text, &self.start_message(), r, t.text, Align::Center);
        if matches!(self.state, State::Password { .. }) {
            let (w, h) = self.client();
            let field = rect((w - self.px(284)) / 2, h / 2 + self.px(22), self.px(284), self.px(34));
            c.round(field, self.px(8), Some(t.surface), Some(t.border));
        }
    }

    fn paint_recent(&self, c: &Canvas, i: usize, r: RECT, hovered: bool) {
        let t = &self.theme;
        let settings = self.settings.borrow();
        let Some(recent) = settings.recent.get(i) else { return };
        c.round(r, self.px(11), Some(if hovered { t.hover } else { t.surface }), Some(t.border));
        let icon = RECT { left: r.left + self.px(6), right: r.left + self.px(44), ..r };
        c.text(self.fonts.ribbon, "\u{EA90}", icon, t.hue(Hue::Red), Align::Center);
        let name = recent.path.file_name().unwrap_or_default().to_string_lossy();
        let folder = recent.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let half = (r.top + r.bottom) / 2;
        let text = RECT { left: r.left + self.px(50), right: r.right - self.px(12), ..r };
        c.plain(
            self.fonts.text,
            &name,
            RECT { top: r.top + self.px(5), bottom: half + self.px(2), ..text },
            t.text,
            Align::Left,
        );
        c.plain(
            self.fonts.small,
            &folder,
            RECT { top: half, bottom: r.bottom - self.px(4), ..text },
            t.muted,
            Align::Left,
        );
    }

    // ---- Avisos y cuadros ----

    fn paint_toast(&self, c: &Canvas) {
        let Some(toast) = &self.toast else { return };
        let (t, r) = (&self.theme, self.toast_rect());
        c.shadow(r, self.px(14), self.px(16), 60);
        c.round(r, self.px(14), Some(t.popover), Some(t.border));
        let icon = rect(r.left + self.px(12), r.top + self.px(10), self.px(24), self.px(24));
        c.ellipse(icon, Some(mix(t.popover, t.ok, 40)), None);
        c.text(self.fonts.icons, "\u{E73E}", icon, t.ok, Align::Center);
        let text = rect(r.left + self.px(42), r.top + self.px(8), r.right - r.left - self.px(82), self.px(28));
        c.text(self.fonts.bold, &toast.text, text, t.text, Align::Left);
        for hot in &self.hots {
            let hovered = self.hover == Some(hot.item);
            match hot.item {
                Item::ToastOpen => self.paint_button(c, hot.rect, "Abrir", true, hovered),
                Item::ToastShow => self.paint_button(c, hot.rect, "Mostrar en carpeta", false, hovered),
                Item::ToastClose => c.text(self.fonts.icons, "\u{E711}", hot.rect, t.muted, Align::Center),
                _ => {}
            }
        }
    }

    fn paint_notice(&self, c: &Canvas, area: RECT) {
        let Some((text, is_warning)) = &self.notice else { return };
        let t = &self.theme;
        let bottom = if self.toast.is_some() { self.toast_rect().top + self.px(4) } else { area.bottom };
        let width = (c.measure(self.fonts.text, text) + self.px(62)).min(area.right - area.left - self.px(20));
        let mut r = rect((area.left + area.right - width) / 2, bottom - self.px(56), width, self.px(40));
        // Si taparía la barra, su desplegable o lo que se escribe, va arriba.
        let bar = self.bar();
        let taken = [
            bar.as_ref().map(|b| b.frame),
            bar.as_ref().and_then(|b| b.panel.as_ref().map(|p| p.0)),
            self.inline.as_ref().and_then(|i| self.inline_rect(i)),
        ];
        let meets = |o: &RECT| r.left < o.right && o.left < r.right && r.top < o.bottom && o.top < r.bottom;
        if taken.iter().flatten().any(meets) {
            r = rect(r.left, area.top + self.px(16), width, self.px(40));
        }
        let color = if *is_warning { t.warn } else { t.accent };
        c.shadow(r, self.px(12), self.px(12), 50);
        c.round(r, self.px(12), Some(t.popover), Some(mix(t.popover, color, 120)));
        let icon = RECT { left: r.left + self.px(10), right: r.left + self.px(38), ..r };
        c.text(self.fonts.icons, if *is_warning { "\u{E7BA}" } else { "\u{E946}" }, icon, color, Align::Center);
        let inner = RECT { left: icon.right + self.px(6), right: r.right - self.px(10), ..r };
        c.text(self.fonts.text, text, inner, t.text, Align::Left);
    }

    /// Ayuda del botón bajo el ratón, o contenido de una nota.
    fn paint_hint(&self, c: &Canvas, w: i32, h: i32) {
        if let Some((text, (x, y))) = &self.hover_note {
            let (width, lines) = (self.px(260), text.lines().map(|l| 1 + l.chars().count() / 38).sum::<usize>());
            let height = self.px(16 * lines.min(12) as i32 + 20);
            let left = (x + self.px(14)).min(w - width - self.px(8));
            let r = rect(left, (y + self.px(14)).min(h - height - self.px(8)), width, height);
            c.shadow(r, self.px(10), self.px(10), 50);
            c.round(r, self.px(10), Some(0xFF_F6CC), Some(0xE5_D48A));
            c.plain(self.fonts.small, text, inset(r, self.px(10)), 0x3A_3216, Align::Wrap);
            return;
        }
        // La ayuda sirve igual para quien usa el teclado.
        let target = self.hover.or(self.focused);
        // Con su desplegable abierto, la ayuda lo taparía.
        if self.dropped.is_some() && matches!(target, Some(Item::Drop(_))) {
            return;
        }
        let hot = self.all_hots().into_iter().rev().find(|x| target == Some(x.item));
        let Some(hot) = hot else { return };
        let hint = match hot.item {
            Item::Ribbon(b) | Item::Small(b) | Item::Card(b) => b.hint.to_owned(),
            Item::MoreTabs
            | Item::Font
            | Item::Size
            | Item::Bold
            | Item::Italic
            | Item::Underline
            | Item::Strike
            | Item::Flush(_)
            | Item::List(_)
            | Item::EditPicked
            | Item::DeletePicked
            | Item::Drop(_)
            | Item::Dash(_)
            | Item::Ends(_)
            | Item::Above(_)
            | Item::Accept
            | Item::CornerBack
            | Item::ElementsClose
            | Item::ElementEdit(_)
            | Item::ElementDelete(_) => self.item_name(hot.item),
            _ => return,
        };
        let t = &self.theme;
        let (width, height) = (c.measure(self.fonts.small, &hint) + self.px(18), self.px(26));
        let left =
            ((hot.rect.left + hot.rect.right - width) / 2).clamp(self.px(4), (w - width - self.px(4)).max(self.px(4)));
        let below = hot.rect.bottom + self.px(6);
        // La de un botón de la barra va por encima de ella: debajo taparía la otra fila o lo elegido.
        let bar = self.bar().map(|b| b.frame).filter(|f| contains(f, hot.rect.left, hot.rect.top));
        let top = match bar {
            Some(f) if f.top - height - self.px(6) >= self.area().top => f.top - height - self.px(6),
            Some(f) => f.bottom + self.px(6),
            None if below + height > h => hot.rect.top - height - self.px(6),
            None => below,
        };
        let r = rect(left, top, width, height);
        c.round(r, self.px(8), Some(t.text), None);
        c.text(self.fonts.small, &hint, r, t.surface, Align::Center);
    }

    /// Casilla para guardar la firma y las que ya están guardadas.
    pub(super) fn paint_saved(&self, c: &Canvas, saved: &[(Saved, Preview)], keep: bool) {
        let t = &self.theme;
        for hot in &self.hots {
            let (r, hovered) = (hot.rect, self.hover == Some(hot.item));
            match hot.item {
                Item::ModalKeep => {
                    let size = self.px(18);
                    let check = rect(r.left, (r.top + r.bottom - size) / 2, size, size);
                    self.paint_check(c, check, keep);
                    let text = RECT { left: check.right + self.px(8), ..r };
                    c.text(self.fonts.text, "Guardar para reutilizarla (solo tu usuario)", text, t.text, Align::Left);
                }
                Item::Saved(i) => {
                    let border = if hovered { t.accent } else { t.border };
                    c.round(r, self.px(8), Some(PAPER), Some(border));
                    let Some((s, preview)) = saved.get(i) else { continue };
                    let inner = inset(r, self.px(8));
                    let (iw, ih) = ((inner.right - inner.left) as f32, (inner.bottom - inner.top) as f32);
                    // Encaja la firma sin deformarla.
                    let fit = |aspect: f32| {
                        let (w, h) = if iw / ih > aspect { (ih * aspect, ih) } else { (iw, iw / aspect) };
                        (inner.left as f32 + (iw - w) / 2.0, inner.top as f32 + (ih - h) / 2.0, w, h)
                    };
                    match (&s.stamp, preview) {
                        (Stamp::Ink(strokes, aspect), _) => {
                            let (x, y, w, h) = fit(*aspect);
                            for s in strokes {
                                let points: Vec<_> = s.iter().map(|p| (x + p.0 * w, y + p.1 * h)).collect();
                                c.line(&points, rgb(SIGNATURE_INK), 1.4 * self.dpi as f32 / 96.0);
                            }
                        }
                        (Stamp::Image(_), Some((pixels, pw, ph))) => {
                            let (x, y, w, h) = fit(*pw as f32 / (*ph).max(1) as f32);
                            c.image(pixels, (*pw, *ph), rect(x as i32, y as i32, w as i32, h as i32), true);
                        }
                        _ => {}
                    }
                }
                Item::Forget(_) => {
                    let fill = mix(PAPER, LIGHT.error, if hovered { 60 } else { 20 });
                    c.round(inset(r, self.px(2)), self.px(5), Some(fill), None);
                    c.text(self.fonts.small, "✕", r, LIGHT.error, Align::Center);
                }
                _ => {}
            }
        }
    }
}
