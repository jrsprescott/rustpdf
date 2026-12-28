//! Dibujo de la ventana.

use windows_sys::Win32::Graphics::Gdi::HDC;

use super::input::SIGNATURE_INK;
use super::*;
use crate::gfx::{Align, Canvas, inset};
use crate::pdfium::Markup;
use crate::ribbon::Icon;
use crate::signature::{Integrity, Revocation, Trust};
use crate::theme::{Color, mix};

const HIT: Color = 0xFF_D700;
const CURRENT_HIT: Color = 0xFF_7800;
const PAPER: Color = 0xFF_FFFF;

fn rgb(c: Rgb) -> Color {
    u32::from(c.0) << 16 | u32::from(c.1) << 8 | u32::from(c.2)
}

impl App {
    pub fn paint(&self, target: HDC) {
        let (w, h) = self.client();
        if w <= 0 || h <= 0 {
            return;
        }
        let c = Canvas::new(target, w, h);
        let area = self.area();
        c.fill(rect(0, 0, w, h), self.theme.canvas);
        if self.is_ready() {
            c.clipped(area, || self.paint_pages(&c));
            self.paint_scroll_bar(&c);
        } else {
            self.paint_start(&c, area);
        }
        if !self.full_screen {
            self.paint_bars(&c, w, h);
            if self.has_side() {
                self.paint_side(&c);
            }
        }
        for hot in &self.hots {
            self.paint_hot(&c, hot);
        }
        self.paint_toast(&c);
        self.paint_notice(&c, area);
        if self.modal.is_some() {
            self.paint_modal(&c, w, h);
        } else {
            self.paint_hint(&c, w, h);
        }
        if let Some(hot) = self.hots.iter().find(|h| self.focused == Some(h.item)) {
            c.outline(inset(hot.rect, self.px(1)), self.theme.text, 2.0 * self.dpi as f32 / 96.0);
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
        let tabs = self.hots.iter().filter(|h| matches!(h.item, Item::Tab(_))).map(|h| h.rect);
        if let Some(all) = tabs.reduce(|a, b| RECT { right: b.right, ..a }) {
            c.round(inset(all, -self.px(2)), self.px(9), Some(t.canvas), None);
        }
        let mut x = self.px(8);
        for cell in ribbon::cells(self.tab) {
            // Los separadores se dibujan entre los botones ya colocados.
            if let Cell::Button(b) = cell
                && let Some(hot) = self.hots.iter().find(|h| h.item == Item::Ribbon(b))
            {
                if hot.rect.left > x + self.px(4) {
                    let middle = (x + hot.rect.left) / 2;
                    c.fill(rect(middle, title + self.px(14), 1, ribbon - self.px(28)), t.border);
                }
                x = hot.rect.right;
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

    fn paint_hot(&self, c: &Canvas, hot: &Hot) {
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
                if let Icon::Glyph(g) = b.icon {
                    c.text(self.fonts.icons, g, r, ink, Align::Center);
                }
            }
            Item::Ribbon(b) => self.paint_ribbon_button(c, b, r, hovered && enabled, ink),
            Item::Tab(tab) => {
                let label = ribbon::TABS.iter().find(|(x, _)| *x == tab).map_or("", |(_, l)| l);
                if self.tab == tab {
                    c.round(r, self.px(7), Some(if t.is_dark { t.hover } else { t.surface }), Some(t.border));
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
            Item::Color(color) => {
                let current = if self.uses_highlight() { self.highlight } else { self.color };
                if current == color {
                    c.ellipse(inset(r, self.px(1)), None, Some((t.accent, 2.0)));
                }
                c.ellipse(inset(r, self.px(5)), Some(rgb(color)), Some((t.border, 1.0)));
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
            Item::Size(v) => {
                if self.text_size == v {
                    c.round(r, self.px(6), Some(mix(t.surface, t.accent, 40)), None);
                } else if hovered {
                    c.round(r, self.px(6), Some(t.hover), None);
                }
                c.text(self.fonts.small, &format!("{v:.0}"), r, t.text, Align::Center);
            }
            Item::Side(side) => {
                let label = match side {
                    Side::Thumbs => "Páginas",
                    Side::Outline => "Índice",
                    Side::Signatures => "Firmas",
                };
                let color = if self.side == side { t.accent } else { t.muted };
                if hovered && self.side != side {
                    c.round(r, self.px(6), Some(t.hover), None);
                }
                c.text(self.fonts.small, label, r, color, Align::Center);
                if self.side == side {
                    c.fill(
                        rect(r.left + self.px(12), r.bottom - self.px(2), r.right - r.left - self.px(24), self.px(2)),
                        t.accent,
                    );
                }
            }
            Item::OpenBig => self.paint_button(c, r, "Abrir PDF", true, hovered),
            Item::Card(b) => {
                c.round(r, self.px(12), Some(if hovered { t.hover } else { t.surface }), Some(t.border));
                let icon = RECT { bottom: r.top + self.px(54), top: r.top + self.px(8), ..r };
                self.paint_icon(c, b.icon, icon, t.accent);
                c.text(self.fonts.small, b.label, RECT { top: r.top + self.px(52), ..r }, t.text, Align::Center);
            }
            Item::Recent(i) => self.paint_recent(c, i, r, hovered),
            Item::Banner => self.paint_banner(c, r),
            Item::ToastOpen | Item::ToastShow | Item::ToastClose => {}
            Item::Doc(i) => {
                let is_current = self.doc_at == i;
                let back =
                    if is_current { t.surface } else { mix(t.canvas, t.surface, if hovered { 160 } else { 70 }) };
                c.round(r, self.px(7), Some(back), Some(t.border));
                let color = if is_current { t.accent } else { t.text };
                let text = RECT { left: r.left + self.px(12), right: r.right - self.px(30), ..r };
                let name = self.docs.get(i).map_or("", String::as_str);
                c.text(if is_current { self.fonts.bold } else { self.fonts.text }, name, text, color, Align::Left);
            }
            Item::DocClose(_) => {
                if hovered {
                    c.round(r, self.px(6), Some(t.hover), None);
                }
                c.text(self.fonts.icons, "\u{E711}", r, t.muted, Align::Center);
            }
            // Se dibujan con su cuadro.
            _ => {}
        }
    }

    fn paint_ribbon_button(&self, c: &Canvas, b: &Button, r: RECT, hovered: bool, ink: Color) {
        let t = &self.theme;
        let active = self.is_active(b.cmd);
        if active {
            c.round(r, self.px(9), Some(mix(t.surface, t.accent, 36)), None);
        } else if hovered {
            c.round(r, self.px(9), Some(t.hover), None);
        }
        let ink = if active { t.accent } else { ink };
        let compact = r.right - r.left < self.px(50);
        let icon = if compact { r } else { RECT { bottom: r.top + self.px(38), top: r.top + self.px(2), ..r } };
        self.paint_icon(c, b.icon, icon, ink);
        if !compact {
            c.text(self.fonts.small, b.label, RECT { top: r.top + self.px(36), ..r }, ink, Align::Center);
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

    fn paint_button(&self, c: &Canvas, r: RECT, label: &str, primary: bool, hovered: bool) {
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
        let who = if total == 1 { last.signer.clone() } else { format!("{total} firmas · {}", last.signer) };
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
        (t.ok, format!("Firma digital válida · {who}{note}"))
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

    fn paint_signatures(&self, c: &Canvas, a: RECT) {
        let t = &self.theme;
        let mut y = a.top + self.px(8) - self.side_scroll;
        for s in &self.signatures {
            let card = rect(a.left + self.px(8), y, a.right - a.left - self.px(16), self.px(CARD_H));
            let (color, state) = match (s.integrity, s.trust) {
                (Integrity::Broken, _) => (t.error, "No válida"),
                _ if s.revocation == Revocation::Revoked => (t.error, "Certificado revocado"),
                (_, Trust::Trusted) if s.extended_later => (t.ok, "Válida hasta su firma"),
                (_, Trust::Trusted) => (t.ok, "Válida"),
                (_, Trust::Unsuitable) => (t.warn, "No apto para firmar"),
                (_, Trust::Expired) => (t.warn, "Certificado no vigente"),
                (_, Trust::UnknownIssuer) => (t.warn, "Emisor no reconocido"),
            };
            c.round(card, self.px(10), Some(t.raised), Some(t.border));
            let r = inset(card, self.px(10));
            c.text(self.fonts.bold, state, RECT { bottom: r.top + self.px(20), ..r }, color, Align::Left);
            let date = if s.date.is_empty() { "Sin fecha declarada" } else { &s.date };
            let mut detail = format!("{}\n{date}\nEmisor: {}", s.signer, s.issuer);
            detail.push_str(match s.revocation {
                Revocation::Pending => "\nRevocación: consultando…",
                Revocation::Good => "\nRevocación: no figura como revocado.",
                Revocation::Revoked => "\nRevocación: REVOCADO.",
                Revocation::RevokedLater => "\nRevocación: revocado después de la fecha declarada de la firma.",
                Revocation::Unavailable => "\nRevocación: no se pudo consultar.",
                Revocation::Skipped => "",
            });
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
            c.text(self.fonts.small, title, rect(left, y, a.right - left - self.px(8), row), color, Align::Left);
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
            c.outline(sheet, mix(t.canvas, t.muted, 90), 1.0);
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
            for (i, hit) in self.hits.pages.get(&page).into_iter().flatten().enumerate() {
                let color = if self.hits.current == Some((page, i)) { CURRENT_HIT } else { HIT };
                for line in hit {
                    c.tint(to_rect(within(*line, r, turns)), color, 110);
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
            c.outline(r, LIGHT.accent, 1.5);
            let k = self.px(4);
            for (x, y) in [(r.left, r.top), (r.right, r.top), (r.left, r.bottom), (r.right, r.bottom)] {
                c.ellipse(rect(x - k, y - k, k * 2, k * 2), Some(PAPER), Some((LIGHT.accent, 1.5)));
            }
        }
        if let (Some(i), None) = (&self.inline, &self.modal) {
            // Recuadro del campo donde se escribe.
            let page = self.layout.rect(i.page).map(|r| self.on_screen(r));
            if let Some(r) = page {
                let (x, y) = ((r.x + f64::from(i.at.0) * r.w) as f32, (r.y + f64::from(i.at.1) * r.h) as f32);
                c.line(&[(x - 3.0, y - 3.0), (x + 60.0, y - 3.0)], LIGHT.accent, 2.0);
                c.line(&[(x - 3.0, y - 3.0), (x - 3.0, y + 20.0)], LIGHT.accent, 2.0);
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
            Drag::Stroke { page, points } => line(*page, points),
            Drag::Shape { page, from, to } => {
                let all =
                    Rect { x0: from.0.min(to.0), y0: from.1.min(to.1), x1: from.0.max(to.0), y1: from.1.max(to.1) };
                match (self.tool, self.rect_on_screen(*page, all)) {
                    (Tool::Rectangle, Some(r)) => c.outline(r, color, width),
                    (Tool::Redact, Some(r)) => c.outline(r, LIGHT.error, 2.0),
                    (Tool::Ellipse, Some(r)) => c.ellipse(r, None, Some((color, width))),
                    (Tool::Arrow, _) => arrow(*from, *to, self.aspect(*page)).iter().for_each(|s| line(*page, s)),
                    (Tool::Callout, _) => arrow(*to, *from, self.aspect(*page)).iter().for_each(|s| line(*page, s)),
                    _ => line(*page, &[*from, *to]),
                }
            }
            _ => {}
        }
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
                let Some(open) = self.hots.iter().find(|h| h.item == Item::OpenBig).map(|h| h.rect) else { return };
                let line = |top: i32, height: i32| rect(open.left, open.top + top, area.right - open.left, height);
                c.text(self.fonts.title, "RustPDF", line(self.px(-78), self.px(36)), t.text, Align::Left);
                let color = if matches!(self.state, State::Failed(_)) { t.error } else { t.muted };
                c.text(self.fonts.text, &self.start_message(), line(self.px(-40), self.px(24)), color, Align::Left);
                c.text(self.fonts.bold, "Crear un PDF", line(self.px(58), self.px(24)), t.text, Align::Left);
                if !self.settings.borrow().recent.is_empty() {
                    c.text(self.fonts.bold, "Recientes", line(self.px(186), self.px(24)), t.text, Align::Left);
                }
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
        if hovered {
            c.round(r, self.px(8), Some(t.hover), None);
        }
        let icon = RECT { right: r.left + self.px(40), ..r };
        c.text(self.fonts.ribbon, "\u{EA90}", icon, t.accent, Align::Center);
        let name = recent.path.file_name().unwrap_or_default().to_string_lossy();
        let folder = recent.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let half = (r.top + r.bottom) / 2;
        let text = RECT { left: r.left + self.px(46), right: r.right - self.px(10), ..r };
        c.text(
            self.fonts.text,
            &name,
            RECT { top: r.top + self.px(3), bottom: half + self.px(2), ..text },
            t.text,
            Align::Left,
        );
        c.text(
            self.fonts.small,
            &folder,
            RECT { top: half, bottom: r.bottom - self.px(2), ..text },
            t.muted,
            Align::Left,
        );
    }

    // ---- Avisos y cuadros ----

    fn paint_toast(&self, c: &Canvas) {
        let Some(toast) = &self.toast else { return };
        let (t, r) = (&self.theme, self.toast_rect());
        c.round(r, self.px(12), Some(t.popover), Some(t.border));
        let icon = rect(r.left + self.px(10), r.top + self.px(8), self.px(28), self.px(28));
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
        let width = (c.measure(self.fonts.text, text) + self.px(32)).min(area.right - area.left - self.px(20));
        let r = rect((area.left + area.right - width) / 2, bottom - self.px(48), width, self.px(34));
        let color = if *is_warning { t.warn } else { t.accent };
        c.round(r, self.px(10), Some(mix(t.popover, color, 24)), Some(mix(t.popover, color, 130)));
        c.text(self.fonts.text, text, inset(r, self.px(6)), t.text, Align::Center);
    }

    /// Ayuda del botón bajo el ratón, o contenido de una nota.
    fn paint_hint(&self, c: &Canvas, w: i32, h: i32) {
        if let Some((text, (x, y))) = &self.hover_note {
            let (width, lines) = (self.px(260), text.lines().map(|l| 1 + l.chars().count() / 38).sum::<usize>());
            let height = self.px(16 * lines.min(12) as i32 + 20);
            let left = (x + self.px(14)).min(w - width - self.px(8));
            let r = rect(left, (y + self.px(14)).min(h - height - self.px(8)), width, height);
            c.round(r, self.px(8), Some(0xFF_F6CC), Some(0xE5_D48A));
            c.text(self.fonts.small, text, inset(r, self.px(10)), 0x3A_3216, Align::Wrap);
            return;
        }
        // La ayuda sirve igual para quien usa el teclado.
        let target = self.hover.or(self.focused);
        let hot = self.hots.iter().rev().find(|x| target == Some(x.item));
        let Some(hot) = hot else { return };
        let (Item::Ribbon(b) | Item::Small(b) | Item::Card(b)) = hot.item else { return };
        let t = &self.theme;
        let (width, height) = (c.measure(self.fonts.small, b.hint) + self.px(18), self.px(26));
        let left =
            ((hot.rect.left + hot.rect.right - width) / 2).clamp(self.px(4), (w - width - self.px(4)).max(self.px(4)));
        let below = hot.rect.bottom + self.px(6);
        let top = if below + height > h { hot.rect.top - height - self.px(6) } else { below };
        let r = rect(left, top, width, height);
        c.round(r, self.px(6), Some(t.text), None);
        c.text(self.fonts.small, b.hint, r, t.surface, Align::Center);
    }

    fn paint_modal(&self, c: &Canvas, w: i32, h: i32) {
        let (t, m) = (&self.theme, self.modal_rect());
        c.tint(rect(0, 0, w, h), 0x00_0000, 90);
        c.round(m, self.px(14), Some(t.popover), Some(t.border));
        let title = rect(m.left + self.px(20), m.top + self.px(12), m.right - m.left - self.px(40), self.px(32));
        let name = match &self.modal {
            Some(Modal::Text { title, .. }) => title,
            Some(Modal::Form(form)) => form.title,
            _ => "Dibuja tu firma",
        };
        c.text(self.fonts.bold, name, title, t.text, Align::Left);
        match &self.modal {
            Some(Modal::Form(form)) => self.paint_form(c, form),
            Some(Modal::Signature { strokes, saved, keep }) => {
                let pad = self.pad();
                c.round(pad, self.px(8), Some(PAPER), Some(t.border));
                let y = pad.bottom - self.px(50);
                c.fill(rect(pad.left + self.px(40), y, pad.right - pad.left - self.px(80), 1), 0xC4_CCDA);
                let (pw, ph) = ((pad.right - pad.left) as f32, (pad.bottom - pad.top) as f32);
                for s in strokes {
                    let points: Vec<_> =
                        s.iter().map(|p| (pad.left as f32 + p.0 * pw, pad.top as f32 + p.1 * ph)).collect();
                    c.line(&points, rgb(SIGNATURE_INK), 2.4 * self.dpi as f32 / 96.0);
                }
                self.paint_saved(c, saved, *keep);
            }
            _ => {
                let field = RECT {
                    left: m.left + self.px(20),
                    top: m.top + self.px(54),
                    right: m.right - self.px(20),
                    bottom: m.bottom - self.px(62),
                };
                c.round(field, self.px(8), Some(t.raised), Some(t.border));
            }
        }
        for hot in &self.hots {
            let hovered = self.hover == Some(hot.item);
            match hot.item {
                Item::ModalOk => self.paint_button(c, hot.rect, self.accept_label(), true, hovered),
                Item::ModalCancel => self.paint_button(c, hot.rect, "Cancelar", false, hovered),
                Item::ModalClear => self.paint_button(c, hot.rect, "Limpiar", false, hovered),
                _ => {}
            }
        }
    }

    fn paint_form(&self, c: &Canvas, form: &Form) {
        let (t, l) = (&self.theme, self.form_layout(form));
        let color = if form.error.is_some() { t.error } else { t.muted };
        c.text(self.fonts.small, &form.message(), l.note, color, Align::Wrap);
        for (i, (field, (label, r))) in form.fields.iter().zip(&l.fields).enumerate() {
            let is_active = i == form.active;
            c.text(self.fonts.text, field.label, *label, t.text, Align::Left);
            c.round(*r, self.px(8), Some(t.raised), Some(if is_active { t.accent } else { t.muted }));
            if !is_active {
                let inner = RECT { left: r.left + self.px(9), right: r.right - self.px(8), ..*r };
                c.text(self.fonts.text, &field.text, inner, t.text, Align::Left);
            }
        }
        for (row, r) in form.rows.iter().zip(&l.labels) {
            c.text(self.fonts.text, row.label, *r, t.text, Align::Left);
        }
        for (row, option, r) in l.options {
            let Some(data) = form.rows.get(row) else { continue };
            let (is_chosen, hovered) = (data.chosen == option, self.hover == Some(Item::Choice(row, option)));
            self.paint_button(c, r, data.options.get(option).map_or("", String::as_str), is_chosen, hovered);
        }
    }

    /// Casilla para guardar la firma y las que ya están guardadas.
    fn paint_saved(&self, c: &Canvas, saved: &[(Saved, Preview)], keep: bool) {
        let t = &self.theme;
        for hot in &self.hots {
            let (r, hovered) = (hot.rect, self.hover == Some(hot.item));
            match hot.item {
                Item::ModalKeep => {
                    let size = self.px(18);
                    let check = rect(r.left, (r.top + r.bottom - size) / 2, size, size);
                    c.round(check, self.px(4), Some(if keep { t.accent } else { t.raised }), Some(t.muted));
                    if keep {
                        c.text(self.fonts.small, "✓", check, t.on_accent, Align::Center);
                    }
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
