//! Lo que la persona inserta: con qué letra escribe, la barra que acompaña a lo elegido y el panel que lo reúne.

use std::cell::Cell as Shared;

use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, CreatePatternBrush, HDC, SetBkMode, SetTextColor, TRANSPARENT};
use windows_sys::Win32::UI::Controls::{EM_GETLINECOUNT, EM_LINEINDEX};

use super::form::{Form, FormKind};
use super::paint::rgb;
use super::*;
use crate::cutout::{Backdrop, Ink, Picture, Recipe};
use crate::gfx::{Align, Canvas, contains, inset, plain_height, plain_width};
use crate::i18n::tr;
use crate::pdfium::{IMAGE, Image, TextStyle, Typed};
use crate::theme::{colorref, mix};

/// Alto de cada fila del panel.
const ROW_H: i32 = 46;
/// Alto de la barra que acompaña a lo elegido.
const BAR_H: i32 = 38;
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

fn icon(kind: &str) -> &'static str {
    match kind {
        "Texto" => "\u{E8D2}",
        IMAGE => "\u{E8B9}",
        "Sello" => "\u{E73A}",
        "Dibujo" => "\u{EDC6}",
        "Rectángulo" => "\u{E739}",
        "Elipse" => "\u{EA3A}",
        "Medida" => "\u{E799}",
        "Nota" => "\u{E70B}",
        "Resaltado" | "Subrayado" | "Tachado" => "\u{E7E6}",
        _ => "\u{E8F2}",
    }
}

fn is_drawn(kind: &str) -> bool {
    matches!(kind, "Rectángulo" | "Elipse" | "Dibujo")
}

/// Se le puede cambiar el color.
fn has_color(info: &AnnotInfo) -> bool {
    info.typed.is_some() || is_drawn(info.kind) || matches!(info.kind, "Resaltado" | "Subrayado" | "Tachado" | "Nota")
}

/// Renglones tal como se ven en el campo, también los que se partieron por falta de sitio.
fn written_lines(control: HWND) -> Vec<String> {
    let units: Vec<u16> = get_text(control).encode_utf16().collect();
    // SAFETY: control hijo vivo y mensajes sin punteros.
    let start = |line: usize| unsafe { SendMessageW(control, EM_LINEINDEX, line, 0) };
    // SAFETY: como arriba.
    let count = unsafe { SendMessageW(control, EM_GETLINECOUNT, 0, 0) }.max(1) as usize;
    let starts: Vec<usize> = (0..count).filter_map(|l| usize::try_from(start(l)).ok()).collect();
    let end = |i: usize| starts.get(i + 1).copied().unwrap_or(units.len()).min(units.len());
    let line = |i: usize| String::from_utf16_lossy(units.get(starts[i]..end(i)).unwrap_or_default());
    let mut lines: Vec<String> = (0..starts.len()).map(|i| line(i).trim_end().to_owned()).collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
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
        (&self.font, self.text_size)
    }

    fn typed(&self, at: Point, lines: Vec<String>) -> Typed {
        let style = TextStyle {
            family: crate::pdfium::Family::Sans,
            bold: self.bold,
            italic: self.italic,
            size: self.text_size,
            color: self.color,
        };
        Typed { at, lines, style, font: self.font.clone() }
    }

    /// La cinta y la barra muestran la letra del texto elegido.
    fn adopt(&mut self, typed: &Typed) {
        self.font.clone_from(&typed.font);
        (self.bold, self.italic) = (typed.style.bold, typed.style.italic);
        (self.text_size, self.color) = (typed.style.size, typed.style.color);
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
            Look::Size(size) => self.text_size = *size,
            Look::Bold => self.bold = !self.bold,
            Look::Italic => self.italic = !self.italic,
            Look::Color(color) => self.color = *color,
            Look::Width(width) => self.width = *width,
        }
        if !matches!(look, Look::Color(_) | Look::Width(_)) {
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
            let new = self.typed(old.at, old.lines.clone());
            if new != **old && !matches!(look, Look::Width(_)) {
                self.replace_text(page, annot, new);
            }
            return;
        }
        let (color, width) = match look {
            Look::Color(color) if has_color(info) => (Some(*color), None),
            Look::Width(width) if is_drawn(info.kind) => (None, Some(*width)),
            _ => return,
        };
        self.worker.edit(Edit::Restyle { page, annot, color, width });
        self.select(page, Some(annot));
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
        gfx::styled_font(&self.font, height, if self.bold { 700 } else { 400 }, self.italic)
    }

    fn renew_inline_font(&mut self) {
        let size = self.text_size;
        let is_line = matches!(self.inline, Some(Inline { kind: InlineKind::Line(..), .. }));
        if is_line {
            return;
        }
        let font = self.inline_font(size);
        if let Some(inline) = &mut self.inline {
            inline.size = size;
            let old = std::mem::replace(&mut inline.font, font);
            set_font(self.controls.input, font);
            self.clear_margins();
            // SAFETY: fuente propia que el control ya no usa.
            unsafe { DeleteObject(old) };
        }
        self.place_input();
        self.focus(self.controls.input);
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
            _ => None,
        };
        let covered = cover.map_or(self.px(150), |c| c.right - left);
        let width = (widest + size as i32 + self.px(6)).max(covered).min(limit).max(self.px(40));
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
        let mut paper = [
            0xFF_FFFF,
            rgb(match &inline.kind {
                InlineKind::Line(line, _) => line.style.color,
                _ => self.color,
            }),
        ];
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
        let lines = written_lines(self.controls.input);
        let Some(inline) = &self.inline else { return };
        let (page, at) = (inline.page, inline.at);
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
                    edits.insert(0, Edit::Ink { page, strokes, color: self.color, width: 1.0 });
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

    // ---- Barra de lo elegido ----

    /// Barra junto a lo que se escribe o se eligió, con sus botones.
    pub(super) fn bar(&self) -> Option<(RECT, Vec<Hot>)> {
        let is_free = self.is_ready() && self.modal.is_none() && !self.is_presenting() && !self.locked;
        if !is_free || matches!(self.drag, Drag::Object { .. }) {
            return None;
        }
        let (gap, tall, area) = (self.px(8), self.px(28), self.area());
        let swatch = self.px(22);
        let mut cells: Vec<(Option<Item>, i32)> = Vec::new();
        let space = (None, gap);
        let letter = [
            (Some(Item::Font), self.px(136)),
            (Some(Item::Size), self.px(48)),
            space,
            (Some(Item::Bold), tall),
            (Some(Item::Italic), tall),
        ];
        let colors = COLORS.map(|c| (Some(Item::Color(c)), swatch));
        let anchor = if let Some(inline) = &self.inline {
            if matches!(inline.kind, InlineKind::Line(..)) {
                return None;
            }
            cells.extend(letter);
            cells.push(space);
            cells.extend(colors);
            self.inline_rect(inline)?
        } else {
            let (page, _, rect) = self.picked?;
            let info = self.picked_info();
            if info.is_some_and(|i| i.typed.is_some()) {
                cells.extend(letter);
                cells.push(space);
            }
            if info.is_some_and(has_color) {
                cells.extend(colors);
                cells.push(space);
            }
            if info.is_some_and(|i| is_drawn(i.kind)) {
                cells.extend(WIDTHS.map(|w| (Some(Item::Width(w)), swatch)));
                cells.push(space);
            }
            if info.is_some_and(|i| i.kind == IMAGE) {
                cells.push((Some(Item::EditPicked), text_width(self.fonts.text, self.edit_label()) + self.px(44)));
                cells.push(space);
            } else if info.is_some_and(|i| i.typed.is_some() || i.is_note) {
                cells.push((Some(Item::EditPicked), tall));
            }
            cells.push((Some(Item::DeletePicked), tall));
            self.rect_on_screen(page, rect)?
        };
        if anchor.bottom < area.top || anchor.top > area.bottom {
            return None;
        }
        let pad = self.px(6);
        let width = cells.iter().map(|c| c.1).sum::<i32>() + pad * 2;
        let left = anchor.left.min(area.right - width - self.px(16)).max(area.left + self.px(4));
        let (height, away) = (self.px(BAR_H), self.px(12));
        let above = anchor.top - height - away;
        let top = if above >= area.top + self.px(4) {
            above
        } else if anchor.bottom + away + height <= area.bottom {
            anchor.bottom + away
        } else {
            area.top + self.px(4)
        };
        let frame = rect(left, top, width, height);
        let mut x = left + pad;
        let mut hots = Vec::new();
        for (item, width) in cells {
            if let Some(item) = item {
                hots.push(Hot { rect: rect(x, top + (height - tall) / 2, width, tall), item });
            }
            x += width;
        }
        Some((frame, hots))
    }

    /// Todo lo que responde al ratón, con la barra por encima.
    pub(super) fn all_hots(&self) -> Vec<Hot> {
        let mut all = self.hots.clone();
        all.extend(self.bar().into_iter().flat_map(|b| b.1));
        all
    }

    pub(super) fn is_on_bar(&self, x: i32, y: i32) -> bool {
        self.bar().is_some_and(|(frame, _)| contains(&frame, x, y))
    }

    pub(super) fn edit_label(&self) -> &'static str {
        if self.picked_info().is_some_and(|i| i.kind == IMAGE) { "Mejorar imagen" } else { "Editar" }
    }

    pub(super) fn paint_bar(&self, c: &Canvas) {
        let Some((frame, hots)) = self.bar() else { return };
        c.shadow(frame, self.px(10), self.px(10), 50);
        c.round(frame, self.px(10), Some(self.theme.popover), Some(self.theme.border));
        for hot in &hots {
            self.paint_hot(c, hot);
        }
    }

    // ---- Panel ----

    /// Pide lo insertado en todo el documento, si el panel está a la vista.
    pub(super) fn request_elements(&mut self) {
        let is_visible = self.has_side() && self.side == Side::Elements;
        if is_visible && !self.lists_elements {
            self.lists_elements = true;
            self.elements.clear();
            self.worker.elements(0..self.layout.len());
        }
    }

    /// Una página cambió, o todas: lo que se sabía de ellas ya no vale.
    pub(super) fn renew_elements(&mut self, page: Option<usize>) {
        match page {
            Some(page) if self.lists_elements && self.side == Side::Elements => self.worker.elements([page]),
            _ => {
                self.lists_elements = false;
                self.request_elements();
            }
        }
    }

    pub(super) fn on_elements(&mut self, page: usize, annots: Vec<AnnotInfo>) {
        self.elements.insert(page, annots);
        if self.side == Side::Elements && self.is_shown {
            self.scroll_side(self.side_scroll);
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
        let (a, row) = (self.side_area(), self.px(ROW_H));
        let count = self.elements.values().map(Vec::len).sum::<usize>();
        let first = ((self.side_scroll - self.px(6)) / row).max(0) as usize;
        for i in first..count {
            let top = a.top + self.px(6) + row * i as i32 - self.side_scroll;
            if top >= a.bottom {
                break;
            }
            let r = rect(a.left + self.px(5), top, a.right - a.left - self.px(11), row - self.px(3));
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

    pub(super) fn paint_elements(&self, c: &Canvas, a: RECT) {
        let t = &self.theme;
        let all: Vec<(usize, &AnnotInfo)> = self.listed().collect();
        if all.is_empty() {
            let text = if self.elements.len() < self.layout.len() {
                "Buscando…"
            } else {
                "Todavía no hay nada insertado. Aquí aparecerán los textos, imágenes, firmas, sellos, dibujos y notas."
            };
            c.text(self.fonts.small, text, inset(a, self.px(14)), t.muted, Align::Wrap);
        }
        for hot in &self.hots {
            let (r, Item::Element(i)) = (hot.rect, hot.item) else { continue };
            let Some((page, info)) = all.get(i) else { continue };
            let is_picked = self.picked.is_some_and(|(p, target, _)| p == *page && target == Target::Annot(info.index));
            let is_near = matches!(self.hover.or(self.focused),
                Some(Item::Element(h) | Item::ElementEdit(h) | Item::ElementDelete(h)) if h == i);
            // Una fila a medio salir se dibuja entera: el recorte del panel quita lo que sobra.
            let top = a.top + self.px(6) + self.px(ROW_H) * i as i32 - self.side_scroll;
            let r = RECT { top, bottom: top + self.px(ROW_H - 3), ..r };
            if is_picked {
                c.round(r, self.px(8), Some(mix(t.surface, t.accent, 40)), None);
            } else if is_near {
                c.round(r, self.px(8), Some(t.hover), None);
            }
            let sign = RECT { right: r.left + self.px(32), ..r };
            c.text(self.fonts.icons, icon(info.kind), sign, if is_picked { t.accent } else { t.muted }, Align::Center);
            let has_buttons = (is_near || is_picked) && !self.locked;
            let right = r.right - self.px(if has_buttons { 58 } else { 6 });
            let middle = (r.top + r.bottom) / 2;
            let (title, detail) = Self::row_text(*page, info);
            let first = RECT { left: sign.right, top: r.top + self.px(4), right, bottom: middle + self.px(2) };
            c.plain(self.fonts.note, &title, first, t.text, Align::Left);
            let second = RECT { top: middle, bottom: r.bottom - self.px(4), ..first };
            c.plain(self.fonts.small, &detail, second, t.muted, Align::Left);
            if has_buttons {
                for button in &self.hots {
                    let glyph = match button.item {
                        Item::ElementEdit(b) if b == i => "\u{E70F}",
                        Item::ElementDelete(b) if b == i => "\u{E74D}",
                        _ => continue,
                    };
                    if self.hover == Some(button.item) {
                        c.round(button.rect, self.px(6), Some(mix(t.hover, t.accent, 60)), None);
                    }
                    c.text(self.fonts.icons, glyph, button.rect, t.text, Align::Center);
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
