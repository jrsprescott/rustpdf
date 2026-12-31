//! Lo que la persona inserta: con qué letra escribe, la barra que acompaña a lo elegido y el panel que lo reúne.

use std::cell::Cell as Shared;

use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, CreatePatternBrush, HDC, SetBkMode, SetTextColor, TRANSPARENT};
use windows_sys::Win32::UI::Controls::{EM_GETLINECOUNT, EM_GETSEL, EM_REPLACESEL, EM_SETSEL};
use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW, SetWindowLongPtrW};

use super::form::{Form, FormKind};
use super::paint::rgb;
use super::*;
use crate::cutout::{Backdrop, Ink, Picture, Recipe};
use crate::gfx::{Align, Canvas, inset, plain_height, plain_width};
use crate::i18n::tr;
use crate::pdfium::{Dash, Drawn, Ends, Flush, IMAGE, Image, Measured, TextStyle, Typed};
use crate::phrase::{self, Case, ListMark};
use crate::theme::{Hue, colorref, mix};

/// Alto de cada fila del panel.
const ROW_H: i32 = 54;
/// Ancho del panel y alto de su cabecera.
pub(super) const ELEMENTS_W: i32 = 252;
const HEAD: i32 = 46;
/// Con menos sitio para la página, el panel no se muestra.
const MIN_ROOM: i32 = 560;
/// Tamaños de letra que se ofrecen, en puntos.
pub const SIZES: [u16; 16] = [6, 8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48, 60, 72];

thread_local! {
    /// Campo que se escribe sobre la página: ventana, color de la letra y brocha con el papel que hay detrás.
    /// Vive fuera del estado porque Windows lo pide en cualquier momento.
    static ON_PAGE: Shared<(isize, u32, isize)> = const { Shared::new((0, 0, 0)) };
}

/// Aspecto del campo que se escribe sobre la página. `None` si es otro campo.
pub fn field_on_page(field: HWND, dc: HDC) -> Option<isize> {
    let (window, color, brush) = ON_PAGE.get();
    if brush == 0 || window != field as isize {
        return None;
    }
    // SAFETY: contexto que Windows entrega para dibujar ese campo.
    unsafe {
        SetTextColor(dc, color);
        SetBkMode(dc, TRANSPARENT as i32);
    }
    Some(brush)
}

fn set_on_page(look: (isize, u32, isize)) {
    let old = ON_PAGE.replace(look).2;
    if old != 0 {
        // SAFETY: brocha propia que acaba de dejar de usarse.
        unsafe { DeleteObject(old as *mut _) };
    }
}

/// Cambio en el aspecto de un texto o de una figura.
#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    Font(String),
    Size(f32),
    Bold,
    Italic,
    Color(Rgb),
    Width(f32),
    Dash(Dash),
    Fill(Option<Rgb>),
    Opacity(u8),
    Ends(Ends),
    Above(bool),
    Underline,
    Strike,
    Flush(Flush),
    Spacing(f32),
    /// Viñetas o numeración.
    List(ListMark),
    Case(Case),
}

/// Tamaño de letra como se muestra: con un decimal si hace falta.
pub(super) fn points(size: f32) -> String {
    let text = format!("{size:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

/// Qué se hará con una imagen cuando esté preparada.
pub(super) enum Goal {
    Insert { is_signature: bool },
    Replace { page: usize, annot: usize, rect: Rect },
}

/// Imagen que se está preparando.
pub(super) struct ImageTask {
    pub picture: Picture,
    pub goal: Goal,
    pub preview: Preview,
}

/// Ajustes elegidos en el cuadro de la imagen.
pub(super) fn recipe(form: &Form) -> Recipe {
    Recipe {
        backdrop: [Backdrop::All, Backdrop::Around, Backdrop::Keep][form.chosen(0).min(2)],
        strength: form.chosen(1),
        ink: [Ink::Original, Ink::Darker, Ink::Blue, Ink::Black][form.chosen(2).min(3)],
        trims: form.chosen(3) == 0,
    }
}

/// Zona de ese ancho y alto máximos centrada en otra, sin deformar lo que lleva dentro. Todo de 0 a 1.
fn fitted(area: Rect, aspect: f32) -> Rect {
    let (w, h) = (area.x1 - area.x0, area.y1 - area.y0);
    let (nw, nh) = if w / h.max(1e-6) > aspect { (h * aspect, h) } else { (w, w / aspect.max(1e-6)) };
    let (cx, cy) = ((area.x0 + area.x1) / 2.0, (area.y0 + area.y1) / 2.0);
    Rect { x0: cx - nw / 2.0, y0: cy - nh / 2.0, x1: cx + nw / 2.0, y1: cy + nh / 2.0 }
}

/// Icono y color con que se reconoce cada tipo de elemento.
fn look_of(kind: &str) -> (&'static str, Hue) {
    match kind {
        "Texto" => ("\u{E8D2}", Hue::Blue),
        IMAGE => ("\u{E8B9}", Hue::Green),
        "Sello" => ("\u{E73A}", Hue::Rose),
        "Dibujo" => ("\u{EDC6}", Hue::Violet),
        "Rectángulo" => ("\u{E739}", Hue::Violet),
        "Elipse" => ("\u{EA3A}", Hue::Violet),
        "Medida" => ("\u{ED5E}", Hue::Teal),
        "Nota" => ("\u{E70B}", Hue::Amber),
        _ => ("\u{E8F2}", Hue::Slate),
    }
}

pub(super) fn is_drawn(kind: &str) -> bool {
    matches!(kind, "Rectángulo" | "Elipse" | "Dibujo")
}

/// Se le puede cambiar el color.
fn has_color(info: &AnnotInfo) -> bool {
    info.typed.is_some()
        || is_drawn(info.kind)
        || matches!(info.kind, "Resaltado" | "Subrayado" | "Ondulado" | "Tachado" | "Nota")
}

impl App {
    // ---- Aspecto del texto ----

    /// Pestañas que no caben en la ventana.
    pub fn hidden_tabs(&self) -> Vec<(Tab, &'static str)> {
        let is_shown = |tab: Tab| self.hots.iter().any(|h| h.item == Item::Tab(tab));
        ribbon::TABS.into_iter().filter(|t| !is_shown(t.0)).collect()
    }

    pub fn open_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.place();
        self.redraw();
    }

    /// Fuente y tamaño con que se escribe.
    pub fn letter(&self) -> (&str, f32) {
        (&self.font, self.size_shown())
    }

    pub(super) fn is_measure_picked(&self) -> bool {
        self.inline.is_none() && self.picked_info().is_some_and(|i| i.measured.is_some())
    }

    /// Tamaño que se puede cambiar ahora: el del texto o el de la medida elegida.
    pub(super) fn size_shown(&self) -> f32 {
        if self.is_measure_picked() { self.label_size } else { self.text_size }
    }

    fn typed(&self, at: Point, lines: Vec<String>) -> Typed {
        let style = TextStyle {
            family: crate::pdfium::Family::Sans,
            bold: self.bold,
            italic: self.italic,
            size: self.text_size,
            color: self.color,
        };
        Typed { at, lines, style, font: self.font.clone(), flow: self.flow }
    }

    /// La cinta y la barra muestran la letra del texto elegido.
    fn adopt(&mut self, typed: &Typed) {
        self.font.clone_from(&typed.font);
        (self.bold, self.italic) = (typed.style.bold, typed.style.italic);
        (self.text_size, self.color, self.flow) = (typed.style.size, typed.style.color, typed.flow);
    }

    /// Cambia el aspecto de lo que se está escribiendo, de lo elegido o, si no hay nada, de lo próximo que se inserte.
    pub fn set_look(&mut self, look: Look) {
        if self.is_awaiting {
            return;
        }
        match &look {
            Look::Font(name) => {
                if let Err(e) = crate::fonts::face(name, self.bold, self.italic, true) {
                    self.warn(&e);
                    return;
                }
                self.font.clone_from(name);
            }
            Look::Size(size) if self.is_measure_picked() => self.label_size = *size,
            Look::Size(size) => self.text_size = *size,
            Look::Bold => self.bold = !self.bold,
            Look::Italic => self.italic = !self.italic,
            Look::Color(color) => self.color = *color,
            Look::Width(width) => self.width = *width,
            Look::Dash(dash) => self.dash = *dash,
            Look::Fill(fill) => self.fill = *fill,
            Look::Opacity(opacity) => self.opacity = *opacity,
            Look::Ends(ends) => self.ends = *ends,
            Look::Above(is_above) => self.is_above = *is_above,
            Look::Underline => self.flow.underline = !self.flow.underline,
            Look::Strike => self.flow.strike = !self.flow.strike,
            Look::Flush(flush) => {
                self.flow.flush = *flush;
                if *flush != Flush::Left && self.flow.width.is_none() {
                    self.tell(if self.inline.is_some() {
                        "Arrastra el borde derecho del texto para darle otro ancho"
                    } else {
                        "Con doble clic en el texto se puede arrastrar su borde derecho para darle otro ancho"
                    });
                }
            }
            Look::Spacing(spacing) => self.flow.spacing = *spacing,
            Look::List(marker) => {
                if self.inline.is_some() {
                    self.change_written(true, &|t| marker.apply(t));
                    return;
                }
            }
            Look::Case(case) => {
                if self.inline.is_some() {
                    self.change_written(false, &|t| case.apply(t));
                    return;
                }
            }
        }
        let is_line = matches!(self.inline, Some(Inline { kind: InlineKind::Line(..), .. }));
        // La letra de una línea del documento no es la que se prefiere para escribir.
        let is_letter = matches!(look, Look::Font(_) | Look::Size(_) | Look::Bold | Look::Italic);
        if !is_line && is_letter && !self.is_measure_picked() {
            let mut settings = self.settings.borrow_mut();
            settings.letter = crate::settings::Letter {
                font: self.font.clone(),
                tenths: (self.text_size * 10.0).round() as u32,
                bold: self.bold,
                italic: self.italic,
            };
            settings.save();
        }
        if self.inline.is_some() {
            self.renew_inline_font();
        } else if let (Some((page, Target::Annot(annot), _)), Some(info)) = (self.picked, self.picked_info().cloned()) {
            self.restyle(page, annot, &info, &look);
        }
        self.redraw();
    }

    fn restyle(&mut self, page: usize, annot: usize, info: &AnnotInfo, look: &Look) {
        if let Some(old) = &info.typed {
            let text = old.lines.join("\n");
            let text = match look {
                Look::List(marker) => marker.apply(&text),
                Look::Case(case) => case.apply(&text),
                _ => text,
            };
            let new = self.typed(old.at, text.split('\n').map(str::to_owned).collect());
            if new != **old {
                self.replace_text(page, annot, new);
            }
            return;
        }
        if let Some(m) = info.measured.as_deref() {
            self.replace_measure(Measured {
                drawn: self.drawn(),
                ends: self.ends,
                size: self.label_size,
                is_above: self.is_above,
                ..m.clone()
            });
            return;
        }
        if !is_drawn(info.kind) && !(has_color(info) && matches!(look, Look::Color(_))) {
            return;
        }
        // Un resaltado es siempre translúcido por su cuenta: solo cambia de color.
        let drawn = if is_drawn(info.kind) { self.drawn() } else { Drawn::plain(self.color, self.width) };
        self.worker.edit(Edit::Restyle { page, annot, drawn });
        self.select(page, Some(annot));
    }

    /// Cambia lo que hay escrito en el campo: lo seleccionado o, si no hay nada, todo. Una lista abarca líneas enteras.
    fn change_written(&mut self, is_by_line: bool, change: &dyn Fn(&str) -> String) {
        let input = self.controls.input;
        let units: Vec<u16> = get_text(input).encode_utf16().collect();
        let (mut a, mut b) = (0u32, 0u32);
        // SAFETY: control hijo vivo; Windows escribe en los dos números, que viven durante la llamada.
        unsafe { SendMessageW(input, EM_GETSEL, &raw mut a as usize, &raw mut b as isize) };
        let (mut a, mut b) = ((a as usize).min(units.len()), (b as usize).min(units.len()));
        if a == b && !is_by_line {
            (a, b) = (0, units.len());
        }
        if is_by_line {
            let is_end = |u: &u16| matches!(*u, 10 | 13);
            a = units[..a].iter().rposition(is_end).map_or(0, |i| i + 1);
            b = units[b..].iter().position(is_end).map_or(units.len(), |i| b + i);
        }
        let old = String::from_utf16_lossy(&units[a..b]).replace("\r\n", "\n");
        let new = change(&old).replace('\n', "\r\n");
        self.write_at(a, b, &new);
        let end = a + new.encode_utf16().count();
        // SAFETY: como arriba, sin punteros. Queda seleccionado lo mismo, o el cursor al final de la línea.
        unsafe {
            SendMessageW(input, EM_SETSEL, if is_by_line && !old.contains('\n') { end } else { a }, end as isize)
        };
        self.place_input();
        self.focus(input);
        self.redraw();
    }

    /// Sustituye una parte de lo escrito. Se deshace con Ctrl+Z.
    fn write_at(&self, from: usize, to: usize, text: &str) {
        let text = wide(text);
        // SAFETY: control hijo vivo; el texto termina en NUL y Windows lo copia.
        unsafe {
            SendMessageW(self.controls.input, EM_SETSEL, from, to as isize);
            SendMessageW(self.controls.input, EM_REPLACESEL, 1, text.as_ptr() as isize);
        }
    }

    /// Intro dentro de una lista: la línea nueva lleva su viñeta o su número. `false` si no es una lista.
    pub fn continue_list(&mut self) -> bool {
        if self.modal.is_some()
            || !matches!(self.inline, Some(Inline { kind: InlineKind::New { .. } | InlineKind::Again { .. }, .. }))
        {
            return false;
        }
        let units: Vec<u16> = get_text(self.controls.input).encode_utf16().collect();
        let (mut a, mut b) = (0u32, 0u32);
        // SAFETY: control hijo vivo; Windows escribe en los dos números, que viven durante la llamada.
        unsafe { SendMessageW(self.controls.input, EM_GETSEL, &raw mut a as usize, &raw mut b as isize) };
        let (a, b) = ((a as usize).min(units.len()), (b as usize).min(units.len()));
        let start = units[..a].iter().rposition(|u| matches!(*u, 10 | 13)).map_or(0, |i| i + 1);
        match phrase::next_line(&String::from_utf16_lossy(&units[start..a])) {
            Some(phrase::Next::Begins(mark)) => self.write_at(a, b, &format!("\r\n{mark}")),
            Some(phrase::Next::Ends) => self.write_at(start, b, ""),
            None => return false,
        }
        true
    }

    fn replace_text(&mut self, page: usize, annot: usize, typed: Typed) {
        let old = Edit::Delete { page, target: Target::Annot(annot) };
        self.worker.change(Change::Edit(vec![old, Edit::Typed { page, typed, frame: None }]));
        self.select(page, None);
    }

    /// Deja elegida una anotación, o la última de la página, en cuanto terminen los cambios enviados.
    pub(super) fn select(&mut self, page: usize, annot: Option<usize>) {
        self.is_awaiting = true;
        self.worker.change(Change::Select { page, annot });
    }

    /// Datos de lo elegido, si es algo insertado.
    pub(super) fn picked_info(&self) -> Option<&AnnotInfo> {
        let (_, Target::Annot(annot), _) = self.picked? else { return None };
        self.picked_data.as_ref().filter(|i| i.index == annot)
    }

    pub(super) fn on_picked(&mut self, page: usize, found: Option<(Target, Rect)>, info: Option<AnnotInfo>) {
        self.is_awaiting = false;
        if !matches!(self.tool, Tool::EditObject | Tool::Select) {
            return;
        }
        self.picked = found.map(|(target, rect)| (page, target, rect));
        if let Some(typed) = info.as_ref().and_then(|i| i.typed.clone()) {
            self.adopt(&typed);
        }
        if let Some(drawn) = info.as_ref().and_then(|i| i.drawn) {
            (self.color, self.width) = (drawn.color, drawn.width);
            (self.dash, self.opacity, self.fill) = (drawn.dash, drawn.opacity, drawn.fill);
        }
        if let Some(m) = info.as_ref().and_then(|i| i.measured.as_deref()) {
            (self.ends, self.label_size, self.is_above) = (m.ends, m.size, m.is_above);
        }
        self.dropped = self.dropped.filter(|_| self.picked.is_some());
        self.picked_data = info;
    }

    /// Lo insertado bajo un punto. `is_strict` deja fuera lo que estorbaría al seleccionar texto.
    pub(super) fn element_at(&self, page: usize, at: Point, is_strict: bool) -> Option<&AnnotInfo> {
        if self.locked || self.is_awaiting || self.worker.has_pending() {
            return None;
        }
        let is_small = |r: &Rect| (r.x1 - r.x0) * (r.y1 - r.y0) < 0.5;
        let fits = |a: &AnnotInfo| {
            a.movable && (!is_strict || (matches!(a.kind, "Texto" | "Sello" | IMAGE) && is_small(&a.rect)))
        };
        self.pages.get(&page)?.annots.iter().rev().find(|a| a.rect.contains(at.0, at.1) && fits(a))
    }

    /// Elige algo y empieza a arrastrarlo con el mismo clic.
    pub(super) fn grab_element(&mut self, page: usize, at: Point, info: AnnotInfo) {
        let (target, rect) = (Target::Annot(info.index), info.rect);
        self.on_picked(page, Some((target, rect)), Some(info));
        self.drag = Drag::Object { page, target, original: rect, grip: Grip::Body, from: at, rect };
    }

    /// Texto del documento que se puede cambiar en ese punto: una letra suya.
    fn line_at(&self, page: usize, at: Point) -> Option<usize> {
        /// Cuánto se puede fallar, en partes de la página.
        const NEAR: f32 = 0.012;
        let text = &self.pages.get(&page)?.text;
        text.nearest(at.0, at.1).filter(|i| text.chars[*i].rect.distance(at.0, at.1) <= NEAR)
    }

    /// Abre la línea del documento que hay en ese punto. `false` si no hay ninguna.
    pub(super) fn open_line(&mut self, page: usize, at: Point) -> bool {
        let Some(index) = self.line_at(page, at).filter(|_| !self.locked) else { return false };
        self.drag = Drag::None;
        self.worker.change(Change::Line { page, index });
        true
    }

    /// Abre el texto del documento que está elegido.
    pub(super) fn open_picked_line(&mut self) {
        let Some((page, Target::Object(_), r)) = self.picked else { return };
        let inside = |c: &crate::text::TextChar| {
            !c.rect.is_empty() && r.contains((c.rect.x0 + c.rect.x1) / 2.0, (c.rect.y0 + c.rect.y1) / 2.0)
        };
        let found = self.pages.get(&page).and_then(|p| p.text.chars.iter().position(inside));
        match found {
            Some(index) => self.worker.change(Change::Line { page, index }),
            None => self.warn("Aquí no hay texto que se pueda cambiar"),
        }
    }

    /// Abre para cambiarlo algo que ya está insertado.
    pub(super) fn edit_element(&mut self, page: usize, info: AnnotInfo) {
        self.drag = Drag::None;
        if self.locked {
            return;
        }
        if self.is_awaiting || self.worker.has_pending() {
            self.warn("Un momento: se está aplicando el cambio anterior");
            return;
        }
        if let Some(typed) = info.typed {
            self.picked = None;
            self.adopt(&typed);
            let (at, size, text) = (typed.at, typed.style.size, typed.lines.join("\n"));
            self.start_inline(
                page,
                at,
                size,
                InlineKind::Again { annot: info.index, original: typed, cover: info.rect },
                &text,
            );
        } else if info.is_note {
            self.open_prompt(Prompt::EditNote { page, annot: info.index }, "Editar nota", &info.contents);
        } else if info.kind == IMAGE {
            self.worker.change(Change::Grab { page, annot: info.index });
        } else {
            self.tell("Arrástralo para moverlo. Su color y su grosor se cambian en la barra que lo acompaña");
        }
    }

    // ---- Escritura sobre la página ----

    /// Fuente del campo, con el tamaño que tendrá la letra en la página.
    pub(super) fn inline_font(&self, size: f32) -> HFONT {
        let height = (f64::from(size) * self.scale()).round().clamp(4.0, 600.0) as i32;
        let rules = (self.flow.underline, self.flow.strike);
        gfx::ruled_font(&self.font, height, if self.bold { 700 } else { 400 }, self.italic, rules)
    }

    fn renew_inline_font(&mut self) {
        let size = self.text_size;
        let font = self.inline_font(size);
        if let Some(inline) = &mut self.inline {
            inline.size = size;
            let old = std::mem::replace(&mut inline.font, font);
            set_font(self.controls.input, font);
            self.clear_margins();
            self.align_input();
            // SAFETY: fuente propia que el control ya no usa.
            unsafe { DeleteObject(old) };
        }
        self.place_input();
        self.focus(self.controls.input);
    }

    /// Alinea lo que se escribe como quedará. El justificado solo se ve al terminar.
    pub(super) fn align_input(&self) {
        const ES_CENTER: isize = 1;
        const ES_RIGHT: isize = 2;
        if !self.is_shown {
            return;
        }
        let flush = if self.inline.is_some() { self.flow.flush } else { Flush::Left };
        let wanted = match flush {
            Flush::Left | Flush::Justify => 0,
            Flush::Center => ES_CENTER,
            Flush::Right => ES_RIGHT,
        };
        let input = self.controls.input;
        // SAFETY: control hijo vivo.
        unsafe {
            let style = GetWindowLongPtrW(input, GWL_STYLE);
            let new = style & !(ES_CENTER | ES_RIGHT) | wanted;
            if new != style {
                SetWindowLongPtrW(input, GWL_STYLE, new);
                InvalidateRect(input, ptr::null(), 1);
            }
        }
    }

    /// Borde derecho del texto que se escribe: se arrastra para darle otro ancho.
    pub(super) fn inline_edge(&self) -> Option<RECT> {
        let inline = self.inline.as_ref().filter(|i| !matches!(i.kind, InlineKind::Line(..)))?;
        let r = self.inline_rect(inline).filter(|_| self.modal.is_none())?;
        Some(RECT {
            left: r.right,
            top: r.top - self.px(4),
            right: r.right + self.px(12),
            bottom: r.bottom + self.px(4),
        })
    }

    /// Lleva ese borde a una posición de la ventana.
    pub(super) fn drag_edge(&mut self, x: i32) {
        const LEAST: f64 = 24.0;
        let Some(r) = self.inline.as_ref().and_then(|i| self.inline_rect(i)) else { return };
        let width = f64::from(x - self.px(4) - r.left) / self.scale();
        self.flow.width = Some(width.max(LEAST) as f32);
        self.place_input();
        self.redraw();
    }

    /// Recuadro del campo: crece con lo escrito hasta el borde de la página.
    pub(super) fn inline_rect(&self, i: &Inline) -> Option<RECT> {
        let (page, turns) = (self.on_screen(self.layout.rect(i.page)?), self.layout.rotation());
        let corner = within(Rect { x0: i.at.0, y0: i.at.1, x1: i.at.0, y1: i.at.1 }, page, turns);
        let area = self.area();
        let size = f64::from(i.size) * self.scale();
        // La letra empieza donde quedará en el documento.
        let top = (corner.y + size * 0.95) as i32 - gfx::ascent(i.font);
        let left = corner.x as i32;
        let text = get_text(self.controls.input).replace("\r\n", "\n");
        let line = plain_height(i.font, "Ág", i32::MAX / 4).max(1);
        let widest = text.split('\n').map(|l| plain_width(i.font, l)).max().unwrap_or(0);
        let limit = ((page.x + page.w) as i32).min(area.right - self.px(14)) - left;
        let cover = match &i.kind {
            InlineKind::Again { cover, .. } => Some(to_rect(within(*cover, page, turns))),
            InlineKind::Line(edit) => Some(to_rect(within(edit.line.rect, page, turns))),
            InlineKind::New { .. } => None,
        };
        let top = match (&i.kind, cover) {
            // De una línea ya escrita se sabe el recuadro de sus letras: se centra en él.
            (InlineKind::Line(edit), Some(c)) if edit.paragraph.is_some() => c.top,
            (InlineKind::Line(_), Some(c)) => (c.top + c.bottom - line) / 2,
            _ => top,
        };
        let covered = cover.map_or(self.px(150), |c| c.right - left);
        let paragraph = match &i.kind {
            InlineKind::Line(edit) => edit.paragraph.as_ref(),
            _ => None,
        };
        let width = (widest + size as i32 + self.px(6)).max(covered).min(limit).max(self.px(40));
        // El párrafo se reparte en el ancho que tiene en la página.
        let width =
            paragraph.map_or(width, |u| (to_rect(within(u.room, page, turns)).right - left + self.px(4)).min(limit));
        let is_line = matches!(i.kind, InlineKind::Line(..));
        let width = match self.flow.width.filter(|_| !is_line) {
            // Un pelo más: Windows y el PDF no miden igual cada letra.
            Some(w) => (f64::from(w) * self.scale()).ceil() as i32 + 2,
            None => width,
        };
        let tall = |l: &str| if l.is_empty() { line } else { plain_height(i.font, l, width).max(line) };
        let height: i32 = text.split('\n').map(tall).sum();
        let is_wrapped = widest > width;
        let bottom = (top + height + if is_wrapped { line } else { 2 }).max(cover.map_or(0, |c| c.bottom));
        Some(RECT { left, top, right: left + width, bottom: bottom.min(area.bottom) })
    }

    /// Pone detrás del campo lo que hay en la página, para que se escriba sin fondo.
    pub(super) fn set_backdrop(&self, r: Option<RECT>) {
        if !self.is_shown {
            return;
        }
        let found = r.zip(self.inline.as_ref()).filter(|_| self.modal.is_none());
        let Some((r, inline)) = found.filter(|(r, _)| r.right > r.left && r.bottom > r.top) else {
            set_on_page((0, 0, 0));
            return;
        };
        let mut paper = [0xFF_FFFF, rgb(self.color)];
        tint_pixels(&mut paper, self.tint);
        let (w, h) = ((r.right - r.left) as usize, (r.bottom - r.top) as usize);
        let mut pixels = vec![paper[0]; w * h];
        let page = self.layout.rect(inline.page).map(|p| self.on_screen(p));
        if let (Some(p), Some(b)) = (page, self.bitmaps.get(&inline.page)) {
            let (sx, sy) = (f64::from(b.region.full.0) / p.w, f64::from(b.region.full.1) / p.h);
            let column = |x: usize| ((f64::from(r.left) + x as f64 - p.x.round()) * sx) as i32 - b.region.x;
            let columns: Vec<i32> = (0..w).map(column).collect();
            for (y, row) in pixels.chunks_exact_mut(w).enumerate() {
                let line = ((f64::from(r.top) + y as f64 - p.y.round()) * sy) as i32 - b.region.y;
                if !(0..b.region.h).contains(&line) {
                    continue;
                }
                let line = &b.pixels[line as usize * b.region.w as usize..][..b.region.w as usize];
                for (to, &x) in row.iter_mut().zip(&columns) {
                    *to = usize::try_from(x).ok().and_then(|x| line.get(x)).copied().unwrap_or(*to);
                }
            }
        }
        if !matches!(inline.kind, InlineKind::New { .. }) {
            // El texto que se cambia sigue dibujado debajo: se tapa con el color del papel.
            let mut counts: HashMap<u32, usize> = HashMap::new();
            pixels.iter().step_by(3).for_each(|p| *counts.entry(*p).or_default() += 1);
            let common = counts.into_iter().max_by_key(|c| c.1).map_or(paper[0], |c| c.0);
            pixels.fill(common);
        }
        // SAFETY: `pixels` tiene w × h píxeles de 32 bits; la brocha guarda su propia copia.
        let brush = unsafe {
            let bitmap = CreateBitmap(w as i32, h as i32, 1, 32, pixels.as_ptr().cast());
            let brush = CreatePatternBrush(bitmap);
            DeleteObject(bitmap);
            brush
        };
        set_on_page((self.controls.input as isize, colorref(paper[1]), brush as isize));
        // SAFETY: control hijo vivo.
        unsafe { InvalidateRect(self.controls.input, ptr::null(), 1) };
    }

    /// Lleva al documento el texto escrito. Queda elegido, listo para moverlo.
    pub(super) fn commit_typed(&mut self) {
        let Some(inline) = &self.inline else { return };
        let (page, at) = (inline.page, inline.at);
        let text = get_text(self.controls.input).replace("\r\n", "\n");
        let lines: Vec<String> = text.trim_end().split('\n').map(|l| l.trim_end().to_owned()).collect();
        // SAFETY: control hijo vivo y mensaje sin punteros.
        let rows = unsafe { SendMessageW(self.controls.input, EM_GETLINECOUNT, 0, 0) };
        if self.flow.width.is_none() && rows as usize > text.split('\n').count() {
            // No cabía y se partió: conserva el ancho con que se ve.
            self.flow.width = self.inline_rect(inline).map(|r| (f64::from(r.right - r.left) / self.scale()) as f32);
        }
        let typed = self.typed(at, lines);
        let is_empty = typed.lines.iter().all(|l| l.trim().is_empty());
        match &inline.kind {
            InlineKind::Line(..) => return,
            InlineKind::New { .. } if is_empty => return,
            InlineKind::New { arrow_to } => {
                let frame = arrow_to.map(|_| Rect { x0: at.0 - 0.006, y0: at.1 - 0.004, x1: at.0, y1: at.1 });
                let mut edits = vec![Edit::Typed { page, typed, frame }];
                if let Some(to) = *arrow_to {
                    let strokes = arrow((at.0 - 0.006, at.1 + 0.008), to, self.aspect(page));
                    edits.insert(0, Edit::Ink { page, strokes, drawn: Drawn::plain(self.color, 1.0) });
                }
                self.worker.change(Change::Edit(edits));
                self.select(page, None);
                self.tell("Arrastra el texto para moverlo. Con doble clic se vuelve a editar");
            }
            InlineKind::Again { annot, .. } if is_empty => {
                let edit = Edit::Delete { page, target: Target::Annot(*annot) };
                self.worker.edit(edit);
            }
            InlineKind::Again { annot, original, .. } => {
                let annot = *annot;
                if typed == **original {
                    self.select(page, Some(annot));
                } else {
                    self.replace_text(page, annot, typed);
                }
            }
        }
        if !matches!(self.tool, Tool::Select) {
            self.set_tool(Tool::EditObject);
        }
    }

    // ---- Panel ----

    /// Se ve el panel derecho. En un documento firmado no se inserta nada, y en una ventana estrecha estorbaría.
    pub(super) fn has_elements(&self) -> bool {
        let is_wanted = self.is_ready() && !self.locked && !self.full_screen && self.settings.borrow().shows_elements;
        let side = if self.has_side() { SIDE_W } else { 0 };
        let chat = if self.has_chat() { chat::CHAT_W } else { 0 };
        is_wanted && self.client().0 >= self.px(side + chat + ELEMENTS_W + MIN_ROOM)
    }

    /// Todo el panel, con su cabecera.
    pub(super) fn elements_panel(&self) -> RECT {
        let area = self.area();
        RECT { left: area.right, right: area.right + self.px(ELEMENTS_W), ..area }
    }

    fn elements_area(&self) -> RECT {
        let all = self.elements_panel();
        RECT { top: all.top + self.px(HEAD), ..all }
    }

    pub(super) fn scroll_elements(&mut self, by: i32) {
        let a = self.elements_area();
        let hidden = (self.elements_height() - (a.bottom - a.top)).max(0);
        self.elements_scroll = (self.elements_scroll + by).clamp(0, hidden);
        self.place();
        self.redraw();
    }

    pub(super) fn toggle_elements(&mut self) {
        let shows = !self.has_elements();
        self.settings.borrow_mut().shows_elements = shows;
        self.settings.borrow().save();
        self.resize();
        if shows && !self.has_elements() {
            self.warn("La ventana es estrecha para este panel. Ensánchala para verlo");
        }
        self.request_elements();
    }

    /// Pide lo insertado en todo el documento, si el panel está a la vista.
    pub(super) fn request_elements(&mut self) {
        if self.has_elements() && !self.lists_elements {
            self.lists_elements = true;
            self.elements.clear();
            self.worker.elements(0..self.layout.len());
        }
    }

    /// Una página cambió, o todas: lo que se sabía de ellas ya no vale.
    pub(super) fn renew_elements(&mut self, page: Option<usize>) {
        match page {
            Some(page) if self.lists_elements && self.has_elements() => self.worker.elements([page]),
            _ => {
                self.lists_elements = false;
                self.request_elements();
            }
        }
    }

    pub(super) fn on_elements(&mut self, page: usize, annots: Vec<AnnotInfo>) {
        self.elements.insert(page, annots);
        if self.has_elements() && self.is_shown {
            self.scroll_elements(0);
        }
    }

    fn listed(&self) -> impl Iterator<Item = (usize, &AnnotInfo)> {
        self.elements.iter().flat_map(|(page, all)| all.iter().map(|a| (*page, a)))
    }

    fn listed_at(&self, at: usize) -> Option<(usize, AnnotInfo)> {
        self.listed().nth(at).map(|(page, a)| (page, a.clone()))
    }

    pub(super) fn elements_height(&self) -> i32 {
        self.elements.values().map(Vec::len).sum::<usize>() as i32 * self.px(ROW_H) + self.px(12)
    }

    pub(super) fn place_elements(&self, hots: &mut Vec<Hot>) {
        let (a, row) = (self.elements_area(), self.px(ROW_H));
        let (all, size) = (self.elements_panel(), self.px(28));
        let close = rect(all.right - size - self.px(9), all.top + self.px(9), size, size);
        hots.push(Hot { rect: close, item: Item::ElementsClose });
        let count = self.elements.values().map(Vec::len).sum::<usize>();
        let first = ((self.elements_scroll - self.px(6)) / row).max(0) as usize;
        for i in first..count {
            let top = a.top + self.px(6) + row * i as i32 - self.elements_scroll;
            if top >= a.bottom {
                break;
            }
            let r = rect(a.left + self.px(8), top, a.right - a.left - self.px(16), row - self.px(3));
            let shown = RECT { top: r.top.max(a.top), bottom: r.bottom.min(a.bottom), ..r };
            if shown.bottom - shown.top < self.px(10) {
                continue;
            }
            hots.push(Hot { rect: shown, item: Item::Element(i) });
            let size = self.px(26);
            let y = r.top + (r.bottom - r.top - size) / 2;
            if self.locked || y < a.top || y + size > a.bottom {
                continue;
            }
            hots.push(Hot { rect: rect(r.right - size - self.px(3), y, size, size), item: Item::ElementDelete(i) });
            hots.push(Hot { rect: rect(r.right - size * 2 - self.px(3), y, size, size), item: Item::ElementEdit(i) });
        }
    }

    /// Lo que dice una fila: título y, debajo, de qué se trata y dónde está.
    fn row_text(page: usize, a: &AnnotInfo) -> (String, String) {
        let place = tr(&format!("Página {}", page + 1)).into_owned();
        match a.contents.lines().find(|l| !l.trim().is_empty()) {
            Some(line) => (line.trim().to_owned(), format!("{} · {place}", tr(a.kind))),
            None => (tr(a.kind).into_owned(), place),
        }
    }

    /// Ficha de color con el icono de un tipo de elemento. El punto lleva el color real del elemento.
    pub(super) fn paint_kind(&self, c: &Canvas, kind: &str, r: RECT, dot: Option<Rgb>) {
        let t = &self.theme;
        let radius = self.px(9);
        let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let at = |x: i32, y: i32| ((cx + self.px(x)) as f32, (cy + self.px(y)) as f32);
        let thick = self.dpi as f32 / 96.0;
        // Las marcas de texto se reconocen por lo que hacen: una letra marcada igual.
        let line = match kind {
            "Resaltado" => {
                c.round(r, radius, Some(if t.is_dark { 0xE8_C547 } else { 0xFF_E066 }), None);
                c.text(self.fonts.bold, "A", r, 0x1C_2333, Align::Center);
                return;
            }
            "Subrayado" => Some(vec![at(-6, 9), at(6, 9)]),
            "Ondulado" => Some((-3..=3).map(|i| at(i * 2, if i % 2 == 0 { 10 } else { 8 })).collect()),
            "Tachado" => Some(vec![at(-8, 1), at(8, 1)]),
            _ => None,
        };
        if let Some(line) = line {
            let hue = if kind == "Tachado" { Hue::Red } else { Hue::Indigo };
            c.round(r, radius, Some(t.soft(hue)), None);
            c.text(self.fonts.bold, "A", r, t.text, Align::Center);
            c.line(&line, t.hue(hue), 1.8 * thick);
            return;
        }
        let (glyph, hue) = look_of(kind);
        c.round(r, radius, Some(t.soft(hue)), None);
        c.text(self.fonts.icons, glyph, r, t.hue(hue), Align::Center);
        if let Some(color) = dot {
            let k = self.px(10);
            let spot = rect(r.right - k + self.px(2), r.bottom - k + self.px(2), k, k);
            c.ellipse(spot, Some(rgb(color)), Some((t.surface, 1.6 * thick)));
        }
    }

    pub(super) fn paint_elements(&self, c: &Canvas) {
        let (t, panel, a) = (&self.theme, self.elements_panel(), self.elements_area());
        c.fill(panel, t.surface);
        c.fill(RECT { right: panel.left + 1, ..panel }, t.border);
        let all: Vec<(usize, &AnnotInfo)> = self.listed().collect();
        let head = RECT { left: panel.left + self.px(16), bottom: a.top, ..panel };
        c.text(self.fonts.bold, "Elementos", head, t.text, Align::Left);
        if !all.is_empty() {
            let count = all.len().to_string();
            let left = head.left + text_width(self.fonts.bold, "Elementos") + self.px(8);
            let width = plain_width(self.fonts.small, &count) + self.px(14);
            let pill = rect(left, (head.top + head.bottom - self.px(20)) / 2, width, self.px(20));
            c.round(pill, self.px(10), Some(t.soft(Hue::Blue)), None);
            c.plain(self.fonts.small, &count, pill, t.accent, Align::Center);
        }
        c.clipped(RECT { left: a.left + 1, ..a }, || self.paint_rows(c, a, &all));
    }

    fn paint_rows(&self, c: &Canvas, a: RECT, all: &[(usize, &AnnotInfo)]) {
        let t = &self.theme;
        if all.is_empty() {
            let is_searching = self.elements.len() < self.layout.len();
            let text = if is_searching {
                "Buscando…"
            } else {
                "Todavía no hay nada insertado. Aquí aparecerán los textos, imágenes, firmas, sellos, dibujos y notas."
            };
            // Una muestra de lo que se podrá ver aquí.
            let (size, gap) = (self.px(34), self.px(8));
            let kinds = ["Texto", IMAGE, "Dibujo", "Nota", "Medida"];
            let mut x = (a.left + a.right - (size + gap) * kinds.len() as i32 + gap) / 2;
            for kind in kinds.iter().filter(|_| !is_searching) {
                self.paint_kind(c, kind, rect(x, a.top + self.px(22), size, size), None);
                x += size + gap;
            }
            let r = RECT { top: a.top + self.px(if is_searching { 12 } else { 72 }), ..inset(a, self.px(18)) };
            c.text(self.fonts.small, text, r, t.muted, Align::Wrap);
        }
        for hot in &self.hots {
            let (r, Item::Element(i)) = (hot.rect, hot.item) else { continue };
            let Some((page, info)) = all.get(i) else { continue };
            let is_picked = self.picked.is_some_and(|(p, target, _)| p == *page && target == Target::Annot(info.index));
            let is_near = matches!(self.hover.or(self.focused),
                Some(Item::Element(h) | Item::ElementEdit(h) | Item::ElementDelete(h)) if h == i);
            // Una fila a medio salir se dibuja entera: el recorte del panel quita lo que sobra.
            let top = a.top + self.px(6) + self.px(ROW_H) * i as i32 - self.elements_scroll;
            let r = RECT { top, bottom: top + self.px(ROW_H - 3), ..r };
            if is_picked {
                c.round(r, self.px(11), Some(mix(t.surface, t.accent, 34)), Some(mix(t.surface, t.accent, 110)));
            } else if is_near {
                c.round(r, self.px(11), Some(t.hover), None);
            }
            let size = self.px(34);
            let sign = rect(r.left + self.px(8), (r.top + r.bottom - size) / 2, size, size);
            let dot = info.drawn.map(|d| d.color).or(info.typed.as_ref().map(|x| x.style.color));
            self.paint_kind(c, info.kind, sign, dot);
            let has_buttons = (is_near || is_picked) && !self.locked;
            let right = r.right - self.px(if has_buttons { 60 } else { 8 });
            let middle = (r.top + r.bottom) / 2;
            let (title, detail) = Self::row_text(*page, info);
            let left = sign.right + self.px(11);
            let first = RECT { left, top: r.top + self.px(6), right, bottom: middle + self.px(3) };
            c.plain(self.fonts.note, &title, first, t.text, Align::Left);
            let second = RECT { top: middle + self.px(1), bottom: r.bottom - self.px(6), ..first };
            c.plain(self.fonts.small, &detail, second, t.muted, Align::Left);
            if has_buttons {
                for button in &self.hots {
                    let (glyph, color) = match button.item {
                        Item::ElementEdit(b) if b == i => ("\u{E70F}", t.accent),
                        Item::ElementDelete(b) if b == i => ("\u{E74D}", t.error),
                        _ => continue,
                    };
                    if self.hover == Some(button.item) {
                        c.round(button.rect, self.px(8), Some(mix(t.surface, color, 50)), None);
                    }
                    c.text(self.fonts.icons, glyph, button.rect, color, Align::Center);
                }
            }
        }
    }

    /// Nombre de una fila del panel para los lectores de pantalla.
    pub(super) fn element_name(&self, at: usize) -> String {
        self.listed().nth(at).map_or_else(String::new, |(page, a)| {
            let (title, detail) = Self::row_text(page, a);
            format!("{title}. {detail}")
        })
    }

    pub(super) fn is_element_picked(&self, at: usize) -> bool {
        let row = self.listed().nth(at).map(|(page, a)| (page, Target::Annot(a.index)));
        row.is_some() && self.picked.map(|(page, target, _)| (page, target)) == row
    }

    /// Lleva a la vista una zona de una página.
    pub(super) fn reveal(&mut self, page: usize, rect: Rect) {
        let Some(sheet) = self.layout.rect(page) else { return };
        let r = within(rect, sheet, self.layout.rotation());
        let (w, h) = self.view();
        let (mut x, mut y) = self.scroll;
        if r.y < y || r.y + r.h > y + h {
            y = r.y - h / 3.0;
        }
        if r.x < x || r.x + r.w > x + w {
            x = r.x - w / 3.0;
        }
        self.scroll_to(x, y);
    }

    pub(super) fn click_element(&mut self, item: Item) {
        self.commit_inline();
        let (Item::Element(at) | Item::ElementEdit(at) | Item::ElementDelete(at)) = item else { return };
        if self.is_awaiting || self.worker.has_pending() {
            return;
        }
        let Some((page, info)) = self.listed_at(at) else { return };
        if item == Item::ElementDelete(at) {
            self.picked = None;
            self.worker.edit(Edit::Delete { page, target: Target::Annot(info.index) });
            return;
        }
        self.reveal(page, info.rect);
        if self.locked {
            return;
        }
        if self.tool != Tool::Select {
            self.set_tool(Tool::EditObject);
        }
        self.on_picked(page, Some((Target::Annot(info.index), info.rect)), Some(info.clone()));
        if item == Item::ElementEdit(at) {
            self.edit_element(page, info);
        }
    }

    // ---- Preparar una imagen ----

    /// Ofrece quitar el fondo de una imagen antes de colocarla.
    pub fn prepare_image(&mut self, image: Image, is_signature: bool) {
        self.open_image(image, Goal::Insert { is_signature });
    }

    pub(super) fn open_image(&mut self, image: Image, goal: Goal) {
        let Some(picture) = Picture::new(image) else {
            self.warn("No se pudo leer esta imagen.");
            return;
        };
        self.open_form(FormKind::Image(Box::new(ImageTask { picture, goal, preview: None })));
        self.renew_preview();
    }

    /// Vuelve a dibujar la muestra con los ajustes elegidos.
    pub(super) fn renew_preview(&mut self) {
        let Some(Modal::Form(form)) = &mut self.modal else { return };
        let recipe = recipe(form);
        let FormKind::Image(task) = &mut form.kind else { return };
        task.preview = task.picture.preview(recipe);
        form.error = task.preview.is_none().then_some(NOTHING_LEFT);
        self.place();
        self.redraw();
    }

    /// Coloca la imagen preparada, o cambia la que había. Devuelve lo que falla, si falla.
    pub(super) fn accept_image(&mut self, form: &Form, task: &ImageTask) -> Option<&'static str> {
        let Some(image) = task.picture.prepare(recipe(form)) else { return Some(NOTHING_LEFT) };
        match task.goal {
            Goal::Insert { is_signature } => {
                let stamp = Stamp::Image(image);
                if is_signature && form.chosen(4) == 0 {
                    self.keep_stamp(&stamp);
                }
                self.set_stamp(stamp);
            }
            Goal::Replace { page, annot, rect } => {
                let (w, h) = image.size();
                let rect = fitted(rect, w as f32 / h.max(1) as f32 / self.aspect(page));
                let old = Edit::Delete { page, target: Target::Annot(annot) };
                self.worker.change(Change::Edit(vec![old, Edit::Image { page, rect, image }]));
                self.select(page, None);
            }
        }
        None
    }
}

const NOTHING_LEFT: &str = "Con estos ajustes no queda nada a la vista. Prueba con una intensidad más suave.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_image_fits_where_the_old_one_was() {
        let area = Rect { x0: 0.2, y0: 0.2, x1: 0.6, y1: 0.4 };
        let wide = fitted(area, 4.0);
        assert!((wide.x1 - wide.x0 - 0.4).abs() < 1e-5 && (wide.y1 - wide.y0 - 0.1).abs() < 1e-5, "{wide:?}");
        let tall = fitted(area, 0.5);
        assert!((tall.y1 - tall.y0 - 0.2).abs() < 1e-5 && (tall.x1 - tall.x0 - 0.1).abs() < 1e-5, "{tall:?}");
        assert!(((tall.x0 + tall.x1) / 2.0 - 0.4).abs() < 1e-5);
    }
}
