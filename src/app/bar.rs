//! Barra que acompaña a lo elegido, con sus desplegables: color, línea, relleno, opacidad, remates y escala.

use super::elements::{Look, is_drawn, points};
use super::form::FormKind;
use super::paint::rgb;
use std::ptr;

use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn};

use super::*;
use crate::gfx::{Align, Canvas, contains, inset, plain_width, text_width};
use crate::measure::{Scale, UNITS};
use crate::pdfium::{Dash, Drawn, Ends, IMAGE, Measured};
use crate::phrase::{Case, ListMark};
use crate::theme::{Color, LIGHT, mix};

/// Alto de la barra y de sus botones.
const BAR_H: i32 = 48;
const CELL_H: i32 = 34;
/// Colores de los desplegables: los vivos de la cinta, otros intensos y los claros, que sirven de relleno.
pub(super) const PALETTE: [Rgb; 24] = [
    COLORS[0],
    COLORS[1],
    COLORS[2],
    COLORS[3],
    COLORS[4],
    COLORS[5],
    COLORS[6],
    Rgb(255, 255, 255),
    Rgb(245, 158, 11),
    Rgb(249, 115, 22),
    Rgb(139, 92, 246),
    Rgb(192, 38, 211),
    Rgb(13, 148, 136),
    Rgb(21, 128, 61),
    Rgb(146, 64, 14),
    Rgb(100, 116, 139),
    Rgb(254, 243, 199),
    Rgb(255, 224, 194),
    Rgb(254, 226, 226),
    Rgb(252, 231, 243),
    Rgb(237, 233, 254),
    Rgb(219, 234, 254),
    Rgb(204, 251, 241),
    Rgb(226, 232, 240),
];
/// Grosores que se ofrecen, en puntos.
const LINES: [f32; 8] = [0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0];
pub(super) const DASHES: [Dash; 3] = [Dash::Solid, Dash::Dashed, Dash::Dotted];
pub(super) const ENDS: [Ends; 4] = [Ends::Arrows, Ends::Ticks, Ends::Dots, Ends::Plain];
const OPACITIES: [u8; 6] = [100, 80, 60, 40, 25, 10];
/// Escalas habituales de los planos.
const RATIOS: [u32; 9] = [1, 20, 25, 50, 75, 100, 200, 500, 1000];

/// Rejilla de opciones de un desplegable.
struct Block {
    /// Rótulo, si lleva.
    name: &'static str,
    columns: usize,
    /// Ancho y alto de cada celda, sin escalar.
    cell: (i32, i32),
    items: Vec<Item>,
}

fn block(name: &'static str, columns: usize, cell: (i32, i32), items: impl IntoIterator<Item = Item>) -> Block {
    Block { name, columns, cell, items: items.into_iter().collect() }
}

/// Desplegable de la barra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Drop {
    Color,
    Line,
    Fill,
    Opacity,
    Ends,
    Scale,
    Flush,
    List,
    Spacing,
    Case,
}

/// Interlineados que se ofrecen, en centésimas.
const SPACINGS: [u16; 6] = [100, 115, 150, 200, 250, 300];

pub(super) fn spacing_text(hundredths: u16) -> String {
    format!("{}", f32::from(hundredths) / 100.0).replace('.', ",")
}

/// Recuadro de la barra, lo que responde al ratón y lo que solo se dibuja.
pub(super) struct Bar {
    pub frame: RECT,
    pub hots: Vec<Hot>,
    /// Separadores: dónde están y dónde empieza su fila.
    seams: Vec<(i32, i32)>,
    /// Ficha con el tipo de lo elegido.
    sign: RECT,
    label: Option<(RECT, String)>,
    /// Desplegable abierto: su recuadro y sus rótulos.
    pub(super) panel: Option<(RECT, Vec<(RECT, &'static str)>)>,
}

fn is_marked(kind: &str) -> bool {
    matches!(kind, "Resaltado" | "Subrayado" | "Ondulado" | "Tachado")
}

impl App {
    /// Aspecto con que se dibuja ahora.
    pub(super) fn drawn(&self) -> Drawn {
        Drawn { color: self.color, width: self.width, dash: self.dash, opacity: self.opacity, fill: self.fill }
    }

    /// Lo que se escribe, se eligió o se está midiendo ya está bien.
    pub(super) fn accept(&mut self) -> Option<Action> {
        self.dropped = None;
        if self.inline.is_some() {
            let action = self.commit_inline();
            self.focus_document();
            return action;
        }
        if self.outline_drawn.is_some() {
            self.finish_area();
        } else {
            self.picked = None;
            // Vuelve a la herramienta con que se dibujó, para seguir con otra.
            let tool = self.again.take().unwrap_or(self.tool);
            self.set_tool(tool);
        }
        self.redraw();
        None
    }

    /// Escala de lo elegido o, si no es una medida, la que se usará.
    fn scale_shown(&self) -> Scale {
        self.picked_info().and_then(|i| i.measured.as_ref()).map_or_else(|| self.scale_used(), |m| m.scale)
    }

    /// Cambia la escala para lo próximo y para la medida elegida.
    pub(super) fn use_scale(&mut self, scale: Scale) {
        self.settings.borrow_mut().scale = Some(scale);
        self.settings.borrow().save();
        if let Some(m) = self.picked_info().and_then(|i| i.measured.as_deref().cloned()) {
            self.replace_measure(Measured { scale, ..m });
        }
    }

    /// Escribe el valor de una medida según sus puntos y su escala.
    pub(super) fn relabel(&self, page: usize, m: Measured) -> Measured {
        let paper = self.paper(page);
        let label =
            if m.is_area { m.scale.area(&m.points, paper) } else { m.scale.distance(m.points[0], m.points[1], paper) };
        Measured { label, ..m }
    }

    /// Pone otra medida en el sitio de la elegida.
    pub(super) fn replace_measure(&mut self, m: Measured) {
        let Some((page, Target::Annot(annot), _)) = self.picked else { return };
        let measured = self.relabel(page, m);
        self.worker.edit(Edit::Measure { page, measured, replaces: Some(annot) });
        self.select(page, None);
    }

    /// Deja elegido lo recién dibujado, con su barra. La herramienta vuelve al aceptar.
    pub(super) fn adjust_new(&mut self, page: usize) {
        let tool = self.tool;
        self.set_tool(Tool::EditObject);
        self.again = Some(tool);
        self.select(page, None);
    }

    pub(super) fn click_bar(&mut self, item: Item) -> Option<Action> {
        // Para combinar línea y grosor, o escala y unidad, su desplegable sigue abierto.
        let stays = matches!(item, Item::Dash(_) | Item::Unit(_)) || self.dropped == Some(Drop::Line);
        let open = self.dropped;
        if !stays {
            self.dropped = None;
        }
        match item {
            Item::Drop(d) => self.dropped = (open != Some(d)).then_some(d),
            Item::Dash(d) => self.set_look(Look::Dash(d)),
            Item::Fill(f) => self.set_look(Look::Fill(f)),
            Item::Opacity(o) => self.set_look(Look::Opacity(o)),
            Item::Ends(e) => self.set_look(Look::Ends(e)),
            Item::Flush(f) => self.set_look(Look::Flush(f)),
            Item::Spacing(s) => self.set_look(Look::Spacing(f32::from(s) / 100.0)),
            Item::List(m) => self.set_look(Look::List(m)),
            Item::Case(c) => self.set_look(Look::Case(c)),
            Item::Unit(unit) => self.use_scale(Scale { unit, ..self.scale_shown() }),
            Item::Ratio(r) => self.use_scale(Scale { ratio: r.into(), ..self.scale_shown() }),
            Item::MoreScales => self.open_form(FormKind::Scale),
            Item::Accept => return self.accept(),
            Item::CornerBack => {
                if let Some((_, corners, _)) = &mut self.outline_drawn {
                    corners.pop();
                    if corners.is_empty() {
                        self.outline_drawn = None;
                    }
                }
            }
            _ => {}
        }
        self.redraw();
        None
    }

    fn scale_text(&self) -> String {
        let s = self.scale_shown();
        format!("1:{} · {}", s.ratio.to_string().replace('.', ","), UNITS[s.unit.min(UNITS.len() - 1)].0)
    }

    fn accept_width(&self) -> i32 {
        text_width(self.fonts.bold, "Listo") + self.px(44)
    }

    /// Barra junto a lo que se escribe o se eligió.
    pub(super) fn bar(&self) -> Option<Bar> {
        let is_free = self.is_ready() && self.modal.is_none() && !self.is_presenting() && !self.locked;
        if !is_free || matches!(self.drag, Drag::Object { .. }) {
            return None;
        }
        let (gap, tall, area) = (self.px(13), self.px(CELL_H), self.area());
        let drop = self.px(52);
        let mut cells: Vec<(Option<Item>, i32)> = Vec::new();
        let space = (None, gap);
        let color = (Some(Item::Drop(Drop::Color)), drop);
        let letter = [
            (Some(Item::Font), self.px(156)),
            (Some(Item::Size), self.px(56)),
            color,
            space,
            (Some(Item::Bold), tall),
            (Some(Item::Italic), tall),
        ];
        // Lo que se puede hacer con un texto propio va en dos filas, como en los programas de oficina.
        let ruled = [(Some(Item::Underline), tall), (Some(Item::Strike), tall)];
        let paragraph =
            [Drop::Flush, Drop::List, Drop::Spacing, Drop::Case].map(|d| (Some(Item::Drop(d)), self.px(54)));
        let mut second_row = None;
        let mut label = None;
        let anchor = if let Some((_, corners, _)) = &self.outline_drawn {
            let text = match corners.len() {
                1 => "1 esquina marcada".to_owned(),
                n => format!("{n} esquinas marcadas"),
            };
            cells.push((None, text_width(self.fonts.note, &text) + gap));
            label = Some(text);
            cells.push((Some(Item::CornerBack), tall));
            cells.push(space);
            None
        } else if let Some(inline) = &self.inline {
            cells.extend(letter);
            if matches!(inline.kind, InlineKind::Line(..)) {
                cells.extend([space, paragraph[3]]);
            } else {
                cells.extend(ruled);
                second_row = Some(cells.len());
                cells.extend(paragraph);
            }
            cells.push(space);
            Some(self.inline_rect(inline)?)
        } else {
            let (page, _, rect) = self.picked?;
            let info = self.picked_info();
            let kind = info.map_or("", |i| i.kind);
            let measured = info.and_then(|i| i.measured.as_deref());
            if info.is_some_and(|i| i.typed.is_some()) {
                cells.extend(letter);
                cells.extend(ruled);
                second_row = Some(cells.len());
                cells.extend(paragraph);
                cells.push(space);
            } else if is_drawn(kind) || measured.is_some() {
                cells.extend([color, (Some(Item::Drop(Drop::Line)), self.px(70))]);
                if matches!(kind, "Rectángulo" | "Elipse") || measured.is_some_and(|m| m.is_area) {
                    cells.push((Some(Item::Drop(Drop::Fill)), drop));
                }
                if measured.is_some_and(|m| !m.is_area) {
                    cells.push((Some(Item::Drop(Drop::Ends)), self.px(66)));
                }
                cells.push((Some(Item::Drop(Drop::Opacity)), self.px(70)));
                if measured.is_some() {
                    cells.extend([space, (Some(Item::Size), self.px(56))]);
                    if measured.is_some_and(|m| m.is_area) {
                        cells.extend([true, false].map(|a| (Some(Item::Above(a)), tall)));
                    }
                    let width = plain_width(self.fonts.note, &self.scale_text()) + self.px(36);
                    cells.push((Some(Item::Drop(Drop::Scale)), width));
                }
                cells.push(space);
            } else if is_marked(kind) || kind == "Nota" {
                cells.extend([color, space]);
            }
            if info.is_some_and(|i| i.kind == IMAGE) || (info.is_none() && self.is_text_picked) {
                cells.push((Some(Item::EditPicked), text_width(self.fonts.text, self.edit_label()) + self.px(46)));
                cells.push(space);
            } else if info.is_some_and(|i| i.typed.is_some() || i.is_note) {
                cells.push((Some(Item::EditPicked), tall));
            }
            cells.push((Some(Item::DeletePicked), tall));
            cells.push(space);
            Some(self.rect_on_screen(page, rect)?)
        };
        cells.push((Some(Item::Accept), self.accept_width()));
        if anchor.is_some_and(|a| a.bottom < area.top || a.top > area.bottom) {
            return None;
        }
        let pad = self.px(7);
        let sign_w = self.px(34) + gap;
        let wide = |cells: &[(Option<Item>, i32)]| cells.iter().map(|c| c.1).sum::<i32>();
        let room = area.right - area.left - self.px(20) - pad * 2 - sign_w;
        if second_row.is_none() && wide(&cells) > room {
            // No cabe: se parte por el separador más cercano a la mitad.
            let half = wide(&cells) / 2;
            let seams = (1..cells.len()).filter(|&i| cells[i].0.is_none());
            second_row = seams.min_by_key(|&i| (wide(&cells[..i]) - half).abs()).map(|i| i + 1);
        }
        let split = second_row.unwrap_or(cells.len());
        let width = wide(&cells[..split]).max(wide(&cells[split..])) + pad * 2 + sign_w;
        let row = self.px(BAR_H - 6);
        let (height, away) = (self.px(BAR_H) + if split < cells.len() { row } else { 0 }, self.px(14));
        let (left, top) = match anchor {
            // Mientras se marcan esquinas no debe estorbar: arriba, al centro.
            None => ((area.left + area.right - width) / 2, area.top + self.px(14)),
            Some(a) => {
                let above = a.top - height - away;
                let top = if above >= area.top + self.px(4) {
                    above
                } else if a.bottom + away + height <= area.bottom {
                    a.bottom + away
                } else {
                    area.top + self.px(4)
                };
                (a.left.min(area.right - width - self.px(16)).max(area.left + self.px(4)), top)
            }
        };
        let frame = rect(left, top, width, height);
        let side = self.px(32);
        let first = left + pad + sign_w;
        let (mut x, mut y, line) = (first, top, self.px(BAR_H));
        let sign = rect(left + pad, top + (line - side) / 2, side, side);
        let mut bar = Bar { frame, hots: Vec::new(), seams: vec![(x - gap / 2, y)], sign, label: None, panel: None };
        let count = cells.len();
        for (i, (item, mut width)) in cells.into_iter().enumerate() {
            if i == split {
                (x, y) = (first, top + row);
            }
            if item == Some(Item::Accept) && split != 0 && y > top {
                // El botón que termina queda a la derecha, bajo la última opción.
                x = x.max(frame.right - pad - width);
                width = frame.right - pad - x;
            }
            match item {
                Some(item) => bar.hots.push(Hot { rect: rect(x, y + (line - tall) / 2, width, tall), item }),
                None => match label.take() {
                    Some(text) => bar.label = Some((rect(x, y, width, line), text)),
                    // Al final de una fila no separa nada.
                    None if i + 1 == split || (y > top && i + 2 == count) => {}
                    None => bar.seams.push((x + width / 2, y)),
                },
            }
            x += width;
        }
        if let Some(d) = self.dropped {
            self.place_drop(&mut bar, d, area);
        }
        Some(bar)
    }

    /// Añade a la barra el desplegable abierto, debajo de su botón o encima si no cabe.
    fn place_drop(&self, bar: &mut Bar, d: Drop, area: RECT) {
        let Some(button) = bar.hots.iter().find(|h| h.item == Item::Drop(d)).map(|h| h.rect) else { return };
        let pad = self.px(12);
        let palette = |name, make: fn(Rgb) -> Item| block(name, 8, (30, 30), PALETTE.map(make));
        let blocks = match d {
            Drop::Color => vec![palette("Color", Item::Color)],
            Drop::Fill => {
                vec![block("Relleno", 1, (240, 32), [Item::Fill(None)]), palette("", |c| Item::Fill(Some(c)))]
            }
            Drop::Line => vec![
                block("Tipo de línea", 3, (80, 36), DASHES.map(Item::Dash)),
                block("Grosor", 4, (60, 44), LINES.map(Item::Width)),
            ],
            Drop::Opacity => vec![block("Opacidad", 3, (64, 34), OPACITIES.map(Item::Opacity))],
            Drop::Flush => vec![block("Alineación", 4, (44, 38), Flush::ALL.map(Item::Flush))],
            Drop::List => vec![block("Viñetas y numeración", 4, (70, 58), ListMark::ALL.map(Item::List))],
            Drop::Spacing => vec![block("Interlineado", 3, (60, 34), SPACINGS.map(Item::Spacing))],
            Drop::Case => vec![block("", 1, (190, 34), Case::ALL.map(|c| Item::Case(c.0)))],
            Drop::Ends => vec![block("Remates", 2, (90, 38), ENDS.map(Item::Ends))],
            Drop::Scale => vec![
                block("Unidad", 4, (60, 34), (0..UNITS.len()).map(Item::Unit)),
                block("Escala", 3, (80, 34), RATIOS.map(Item::Ratio)),
                block("", 1, (240, 34), [Item::MoreScales]),
            ],
        };
        let title = self.px(24);
        let rows = |b: &Block| b.items.len().div_ceil(b.columns) as i32 * self.px(b.cell.1) + self.px(6);
        let width = blocks.iter().map(|b| b.columns as i32 * self.px(b.cell.0)).max().unwrap_or(0) + pad * 2;
        let height = blocks.iter().map(|b| if b.name.is_empty() { 0 } else { title } + rows(b)).sum::<i32>() + pad * 2
            - self.px(6);
        let below = bar.frame.bottom + self.px(8);
        let top = if below + height <= area.bottom { below } else { bar.frame.top - self.px(8) - height };
        let left = (button.left - pad).min(area.right - width - self.px(8)).max(area.left + self.px(4));
        let frame = rect(left, top.max(area.top), width, height);
        let (mut y, mut titles) = (frame.top + pad, Vec::new());
        for b in blocks {
            if !b.name.is_empty() {
                titles.push((rect(left + pad + self.px(3), y - self.px(3), width - pad * 2, title), b.name));
                y += title;
            }
            let (w, h) = (self.px(b.cell.0), self.px(b.cell.1));
            for (i, item) in b.items.iter().enumerate() {
                let r = rect(left + pad + (i % b.columns) as i32 * w, y + (i / b.columns) as i32 * h, w, h);
                bar.hots.push(Hot { rect: inset(r, self.px(2)), item: *item });
            }
            y += rows(&b);
        }
        bar.panel = Some((frame, titles));
    }

    /// Todo lo que responde al ratón, con la barra por encima.
    pub(super) fn all_hots(&self) -> Vec<Hot> {
        let mut all = self.hots.clone();
        all.extend(self.bar().into_iter().flat_map(|b| b.hots));
        all
    }

    /// El campo donde se escribe es una ventana y taparía la barra y su desplegable, también para el ratón: se le
    /// quita la parte que coincide. También la de los avisos.
    pub(super) fn uncover_bar(&self) {
        if !self.is_shown {
            return;
        }
        let input = self.controls.input;
        let field = self.inline.as_ref().filter(|_| self.modal.is_none()).and_then(|i| self.inline_rect(i));
        let bar = field.and_then(|_| self.bar());
        let over = |r: Option<RECT>| {
            let (Some(r), Some(f)) = (r, field) else { return Zone::default() };
            let (left, top) = (r.left.max(f.left), r.top.max(f.top));
            let (right, bottom) = (r.right.min(f.right), r.bottom.min(f.bottom));
            let is_over = left < right && top < bottom;
            if is_over { [left - f.left, top - f.top, right - f.left, bottom - f.top] } else { Zone::default() }
        };
        let toast = self.toast.as_ref().map(|_| self.toast_rect());
        let holes = [
            over(toast),
            over(bar.as_ref().map(|b| b.frame)),
            over(bar.as_ref().and_then(|b| b.panel.as_ref().map(|p| p.0))),
        ];
        if self.uncovered.replace(holes) == holes {
            return;
        }
        // SAFETY: control hijo vivo; la región pasa a ser de la ventana y las demás se borran aquí.
        unsafe {
            if holes == <[Zone; 3]>::default() {
                SetWindowRgn(input, ptr::null_mut(), 1);
                return;
            }
            /// Más de lo que mide cualquier campo: al crecer con lo escrito no hay que rehacerla.
            const WIDE: i32 = 30_000;
            let all = CreateRectRgn(0, 0, WIDE, WIDE);
            for [left, top, right, bottom] in holes {
                let hole = CreateRectRgn(left, top, right, bottom);
                CombineRgn(all, all, hole, RGN_DIFF);
                DeleteObject(hole);
            }
            SetWindowRgn(input, all, 1);
        }
    }

    pub(super) fn is_on_bar(&self, x: i32, y: i32) -> bool {
        self.bar().is_some_and(|b| {
            contains(&b.frame, x, y) || b.panel.as_ref().is_some_and(|(frame, _)| contains(frame, x, y))
        })
    }

    pub(super) fn edit_label(&self) -> &'static str {
        match self.picked_info() {
            Some(i) if i.kind == IMAGE => "Mejorar imagen",
            None if self.is_text_picked => "Editar texto",
            _ => "Editar",
        }
    }

    /// Si es la opción que vale ahora.
    pub(super) fn is_chosen(&self, item: Item) -> bool {
        match item {
            Item::Color(c) => self.color == c,
            Item::Width(w) => self.width == w,
            Item::Drop(d) => self.dropped == Some(d),
            Item::Dash(d) => self.dash == d,
            Item::Fill(f) => self.fill == f,
            Item::Opacity(o) => self.opacity == o,
            Item::Ends(e) => self.ends == e,
            Item::Above(a) => self.is_above == a,
            Item::Underline => self.flow.underline,
            Item::Strike => self.flow.strike,
            Item::Flush(f) => self.flow.flush == f,
            Item::Spacing(s) => (self.flow.spacing * 100.0).round() as u16 == s,
            Item::Unit(u) => self.scale_shown().unit == u,
            Item::Ratio(r) => self.scale_shown().ratio == f64::from(r),
            _ => false,
        }
    }

    pub(super) fn paint_bar(&self, c: &Canvas) {
        let Some(Bar { frame, hots, seams, sign, label, panel }) = self.bar() else { return };
        let t = &self.theme;
        c.shadow(frame, self.px(14), self.px(16), 40);
        c.round(frame, self.px(14), Some(t.popover), Some(t.border));
        let kind = match (self.picked_info(), &self.inline) {
            _ if label.is_some() => "Medida",
            (_, Some(_)) => "Texto",
            (Some(info), _) => info.kind,
            _ if self.is_text_picked => "Texto",
            _ => IMAGE,
        };
        self.paint_kind(c, kind, sign, None);
        for (x, y) in seams {
            let (top, bottom) = ((y + self.px(13)) as f32, (y + self.px(BAR_H - 13)) as f32);
            c.line(&[(x as f32 + 0.5, top), (x as f32 + 0.5, bottom)], t.border, 1.0);
        }
        if let Some((r, text)) = label {
            c.text(self.fonts.note, &text, r, t.text, Align::Left);
        }
        if let Some((frame, titles)) = panel {
            c.shadow(frame, self.px(14), self.px(16), 40);
            c.round(frame, self.px(14), Some(t.popover), Some(t.border));
            for (r, name) in titles {
                c.text(self.fonts.small, name, r, t.muted, Align::Left);
            }
        }
        for hot in &hots {
            self.paint_bar_hot(c, hot);
        }
    }

    /// Línea de muestra con el tipo elegido, de lado a lado.
    pub(super) fn paint_dash(&self, c: &Canvas, (x0, x1): (i32, i32), y: i32, dash: Dash, (ink, width): (Color, f32)) {
        let unit = self.dpi as f32 / 96.0;
        let (mut x, end, y) = (x0 as f32, x1 as f32, y as f32);
        let (on, off) = match dash {
            Dash::Solid => (end - x, 1.0),
            Dash::Dashed => (6.0 * unit, 4.0 * unit),
            Dash::Dotted => (width.max(1.5 * unit), width.max(1.5 * unit) * 1.4),
        };
        while x < end {
            c.line(&[(x, y), ((x + on).min(end), y)], ink, width);
            x += on + off;
        }
    }

    fn paint_ends(&self, c: &Canvas, r: RECT, ends: Ends, ink: Color) {
        let unit = self.dpi as f32 / 96.0;
        let y = ((r.top + r.bottom) / 2) as f32;
        let (a, b) = (r.left as f32, r.right as f32);
        c.line(&[(a, y), (b, y)], ink, 1.6 * unit);
        for (x, s) in [(a, unit), (b, -unit)] {
            match ends {
                Ends::Arrows => {
                    c.line(&[(x + 5.0 * s, y - 4.0 * unit), (x, y), (x + 5.0 * s, y + 4.0 * unit)], ink, 1.6 * unit)
                }
                Ends::Ticks => c.line(&[(x, y - 5.0 * unit), (x, y + 5.0 * unit)], ink, 1.6 * unit),
                Ends::Dots => {
                    let k = self.px(3);
                    c.ellipse(rect(x as i32 - k, y as i32 - k, k * 2, k * 2), Some(ink), None);
                }
                Ends::Plain => {}
            }
        }
    }

    /// Botones de la barra: planos, sin recuadro hasta que se señalan.
    fn paint_bar_hot(&self, c: &Canvas, hot: &Hot) {
        let (t, r, hovered) = (&self.theme, hot.rect, self.hover == Some(hot.item));
        let is_on = self.is_chosen(hot.item);
        let unit = self.dpi as f32 / 96.0;
        let middle = (r.top + r.bottom) / 2;
        let back = || {
            if is_on {
                c.round(r, self.px(9), Some(mix(t.popover, t.accent, 38)), None);
            } else if hovered {
                c.round(r, self.px(9), Some(t.hover), None);
            }
        };
        let ink = if is_on { t.accent } else { t.text };
        // Los botones que despliegan algo llevan una flecha.
        let arrow = RECT { left: r.right - self.px(21), right: r.right - self.px(3), ..r };
        let paint_arrow = || c.text(self.fonts.mini, "\u{E70D}", arrow, t.muted, Align::Center);
        let inner = RECT { left: r.left + self.px(9), right: arrow.left, ..r };
        let paper = |color: Rgb| if color == Rgb(255, 255, 255) { t.border } else { mix(rgb(color), t.text, 40) };
        match hot.item {
            Item::Font | Item::Size => {
                back();
                paint_arrow();
                let text = if hot.item == Item::Font { self.font.clone() } else { points(self.size_shown()) };
                c.plain(self.fonts.note, &text, inner, t.text, Align::Left);
            }
            Item::Drop(d) => {
                back();
                paint_arrow();
                match d {
                    Drop::Color => {
                        let k = self.px(9);
                        let dot = rect(r.left + self.px(8), middle - k, k * 2, k * 2);
                        c.ellipse(dot, Some(rgb(self.color)), Some((paper(self.color), 1.0)));
                    }
                    Drop::Line => {
                        let width = (self.width * unit).clamp(1.0, 7.0 * unit);
                        self.paint_dash(c, (inner.left + self.px(2), inner.right), middle, self.dash, (t.text, width));
                    }
                    Drop::Fill => {
                        let k = self.px(9);
                        let square = rect(r.left + self.px(8), middle - k, k * 2, k * 2);
                        match self.fill {
                            Some(f) => c.round(square, self.px(5), Some(rgb(f)), Some(paper(f))),
                            None => self.paint_empty(c, square),
                        }
                    }
                    Drop::Opacity => {
                        c.plain(self.fonts.note, &format!("{} %", self.opacity), inner, t.text, Align::Left)
                    }
                    Drop::Ends => {
                        let line = RECT { left: inner.left + self.px(2), right: inner.right - self.px(2), ..inner };
                        self.paint_ends(c, line, self.ends, t.text);
                    }
                    Drop::Flush => self.paint_flush(c, r.left + self.px(8), middle, self.flow.flush, t.text),
                    Drop::List => {
                        let icon = RECT { left: r.left + self.px(4), right: r.left + self.px(30), ..r };
                        c.text(self.fonts.icons, "\u{E8FD}", icon, t.text, Align::Center);
                    }
                    Drop::Spacing => self.paint_spacing(c, r.left + self.px(7), middle, t.text),
                    Drop::Case => c.plain(self.fonts.bold, "Aa", inner, t.text, Align::Left),
                    Drop::Scale => c.plain(self.fonts.note, &self.scale_text(), inner, t.text, Align::Left),
                }
            }
            Item::Color(color) | Item::Fill(Some(color)) => {
                let grown = if is_on { 5 } else { i32::from(!hovered) * 2 + 1 };
                if is_on {
                    c.round(inset(r, self.px(1)), self.px(9), None, Some(t.accent));
                }
                c.round(inset(r, self.px(grown)), self.px(7), Some(rgb(color)), Some(paper(color)));
            }
            Item::Fill(_) => {
                back();
                let k = self.px(8);
                self.paint_empty(c, rect(r.left + self.px(8), middle - k, k * 2, k * 2));
                let text = RECT { left: r.left + self.px(34), ..r };
                c.text(self.fonts.note, "Sin relleno", text, ink, Align::Left);
            }
            Item::Dash(d) => {
                back();
                self.paint_dash(c, (r.left + self.px(13), r.right - self.px(13)), middle, d, (ink, 2.0 * unit));
            }
            Item::Width(w) => {
                back();
                let y = r.top + self.px(13);
                c.line(
                    &[((r.left + self.px(11)) as f32, y as f32), ((r.right - self.px(11)) as f32, y as f32)],
                    ink,
                    w * unit,
                );
                let text = RECT { top: r.top + self.px(21), ..r };
                let written = format!("{} pt", points(w).replace('.', ","));
                c.plain(self.fonts.small, &written, text, if is_on { ink } else { t.muted }, Align::Center);
            }
            Item::Ends(e) => {
                back();
                self.paint_ends(c, RECT { left: r.left + self.px(18), right: r.right - self.px(18), ..r }, e, ink);
            }
            Item::Above(is_above) => {
                back();
                // La figura y, a un lado, el renglón con su valor.
                let (x, y, side) = ((r.left + r.right) as f32 / 2.0, middle as f32, if is_above { 1.0 } else { -1.0 });
                let at = |dx: f32, dy: f32| (x + dx * unit, y + dy * side * unit);
                let shape = [at(-7.0, 7.0), at(-5.0, -2.0), at(6.0, -2.0), at(8.0, 7.0), at(-7.0, 7.0)];
                c.line(&shape, ink, 1.4 * unit);
                c.line(&[at(-7.0, -7.0), at(7.0, -7.0)], ink, 2.4 * unit);
            }
            Item::Underline | Item::Strike => {
                back();
                let glyph = if hot.item == Item::Underline { "\u{E8DC}" } else { "\u{EDE0}" };
                c.text(self.fonts.icons, glyph, r, ink, Align::Center);
            }
            Item::Flush(f) => {
                back();
                self.paint_flush(c, (r.left + r.right) / 2 - self.px(8), middle, f, ink);
            }
            Item::Spacing(s) => {
                back();
                c.plain(self.fonts.note, &spacing_text(s), r, ink, Align::Center);
            }
            Item::Case(case) => {
                back();
                let name = Case::ALL.iter().find(|c| c.0 == case).map_or("", |c| c.1);
                c.text(self.fonts.note, name, RECT { left: r.left + self.px(10), ..r }, ink, Align::Left);
            }
            Item::List(marker) => {
                c.round(r, self.px(8), hovered.then_some(t.hover), Some(t.border));
                if marker == ListMark::None {
                    c.text(self.fonts.small, "Ninguna", r, t.text, Align::Center);
                } else {
                    // Una muestra de tres líneas.
                    for n in 0..3 {
                        let top = r.top + self.px(4) + n * self.px(15);
                        let line = rect(r.left + self.px(8), top, self.px(26), self.px(15));
                        c.plain(self.fonts.small, marker.before(n as u32 + 1).trim(), line, t.text, Align::Left);
                        let y = (line.top + line.bottom) as f32 / 2.0;
                        let (a, b) = ((line.right - self.px(2)) as f32, (r.right - self.px(8)) as f32);
                        c.line(&[(a, y), (b, y)], t.border, 2.0 * unit);
                    }
                }
            }
            Item::Opacity(o) => {
                back();
                c.plain(self.fonts.note, &format!("{o} %"), r, ink, Align::Center);
            }
            Item::Unit(u) => {
                back();
                c.plain(self.fonts.note, UNITS[u].0, r, ink, Align::Center);
            }
            Item::Ratio(ratio) => {
                back();
                c.plain(self.fonts.note, &format!("1:{ratio}"), r, ink, Align::Center);
            }
            Item::MoreScales => {
                back();
                c.text(self.fonts.note, "Otra escala…", r, t.accent, Align::Center);
            }
            Item::Accept => {
                let fill = if hovered { mix(t.accent, t.text, 40) } else { t.accent };
                c.round(r, self.px(10), Some(fill), None);
                let icon = RECT { left: r.left + self.px(8), right: r.left + self.px(30), ..r };
                c.text(self.fonts.icons, "\u{E73E}", icon, t.on_accent, Align::Center);
                c.text(self.fonts.bold, "Listo", RECT { left: icon.right + self.px(4), ..r }, t.on_accent, Align::Left);
            }
            Item::CornerBack => {
                back();
                c.text(self.fonts.icons, "\u{E7A7}", r, t.text, Align::Center);
            }
            Item::DeletePicked => {
                if hovered {
                    c.round(r, self.px(9), Some(mix(t.popover, t.error, 36)), None);
                }
                c.text(self.fonts.icons, "\u{E74D}", r, t.error, Align::Center);
            }
            _ => self.paint_hot(c, hot),
        }
    }

    /// Renglones alineados a un lado.
    fn paint_flush(&self, c: &Canvas, x: i32, middle: i32, flush: Flush, ink: Color) {
        let unit = self.dpi as f32 / 96.0;
        for (i, long) in [16.0, 10.0, 16.0, 10.0].into_iter().enumerate() {
            let long = if flush == Flush::Justify { 16.0 } else { long };
            let skip = match flush {
                Flush::Left | Flush::Justify => 0.0,
                Flush::Center => (16.0 - long) / 2.0,
                Flush::Right => 16.0 - long,
            };
            let y = middle as f32 + (i as f32 * 4.0 - 6.0) * unit;
            let from = x as f32 + skip * unit;
            c.line(&[(from, y), (from + long * unit, y)], ink, 1.4 * unit);
        }
    }

    /// Renglones con una flecha doble al lado.
    fn paint_spacing(&self, c: &Canvas, x: i32, middle: i32, ink: Color) {
        let unit = self.dpi as f32 / 96.0;
        let at = |dx: f32, dy: f32| (x as f32 + dx * unit, middle as f32 + dy * unit);
        for dy in [-6.0, 0.0, 6.0] {
            c.line(&[at(9.0, dy), at(18.0, dy)], ink, 1.4 * unit);
        }
        c.line(&[at(3.0, -7.0), at(3.0, 7.0)], ink, 1.4 * unit);
        c.line(&[at(0.0, -4.0), at(3.0, -7.0), at(6.0, -4.0)], ink, 1.4 * unit);
        c.line(&[at(0.0, 4.0), at(3.0, 7.0), at(6.0, 4.0)], ink, 1.4 * unit);
    }

    /// Cuadro sin color: blanco y con una raya roja.
    fn paint_empty(&self, c: &Canvas, r: RECT) {
        let t = &self.theme;
        c.round(r, self.px(5), Some(LIGHT.surface), Some(t.muted));
        let d = self.px(3) as f32;
        let (a, b) = ((r.left as f32 + d, r.bottom as f32 - d), (r.right as f32 - d, r.top as f32 + d));
        c.line(&[a, b], LIGHT.error, 1.6 * self.dpi as f32 / 96.0);
    }
}
