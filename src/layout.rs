//! Disposición vertical continua de las páginas y cálculo de la zona visible.

use std::ops::Range;

pub const MIN_ZOOM: f64 = 0.1;
pub const MAX_ZOOM: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fit {
    Width,
    Page,
    /// Zoom fijo elegido por el usuario; 1.0 es el tamaño real.
    Free(f64),
}

/// Rectángulo en píxeles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PxRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Punto anclado a una página, independiente del zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub page: usize,
    pub fx: f64,
    pub fy: f64,
}

#[derive(Debug, Default)]
pub struct Layout {
    sizes: Vec<(f32, f32)>,
    rotation: u8,
    /// Páginas por fila, menos una.
    extra_columns: usize,
    /// Cada página ocupa una pantalla entera, como en una presentación.
    slides: bool,
    dpi: f64,
    gap: f64,
    view: (f64, f64),
    zoom: f64,
    rects: Vec<PxRect>,
    content: (f64, f64),
}

impl Layout {
    #[cfg(test)]
    pub fn new(sizes: Vec<(f32, f32)>) -> Self {
        Self { sizes, dpi: 96.0, zoom: 1.0, ..Self::default() }
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    pub fn rotation(&self) -> u8 {
        self.rotation
    }

    pub fn rotate(&mut self) {
        self.rotation = (self.rotation + 1) % 4;
    }

    pub fn columns(&self) -> usize {
        self.extra_columns + 1
    }

    pub fn set_columns(&mut self, columns: usize) {
        self.extra_columns = columns.max(1) - 1;
    }

    /// Con `on`, cada página ocupa una pantalla; hay que recalcular después con `arrange`.
    pub fn set_slides(&mut self, on: bool) {
        self.slides = on;
    }

    /// Dónde empieza la pantalla de una página en modo presentación.
    pub fn slide_top(&self, page: usize) -> Option<f64> {
        self.slides.then(|| page.min(self.len().saturating_sub(1)) as f64 * self.view.1)
    }

    /// Sustituye los tamaños tras editar el documento.
    pub fn set_sizes(&mut self, sizes: Vec<(f32, f32)>) {
        self.sizes = sizes;
    }

    pub fn sizes(&self) -> &[(f32, f32)] {
        &self.sizes
    }

    /// Ancho y alto totales en píxeles.
    pub fn content(&self) -> (f64, f64) {
        self.content
    }

    pub fn rect(&self, page: usize) -> Option<PxRect> {
        self.rects.get(page).copied()
    }

    /// Tamaño de una página en puntos, con la rotación aplicada.
    fn size(&self, page: usize) -> (f64, f64) {
        let (w, h) = self.sizes[page];
        if self.rotation.is_multiple_of(2) { (w.into(), h.into()) } else { (h.into(), w.into()) }
    }

    /// Tamaño en puntos de la fila que empieza en una página.
    fn row_size(&self, first: usize) -> (f64, f64) {
        (first..(first + self.columns()).min(self.len()))
            .map(|i| self.size(i))
            .fold((0.0, 1.0), |(w, h), s| (w + s.0, h.max(s.1)))
    }

    /// Primera página de la fila que no termina antes de `y`.
    fn row_at(&self, y: f64) -> usize {
        let columns = self.columns();
        let bottom = |row: usize| {
            let end = ((row + 1) * columns).min(self.rects.len());
            self.rects[row * columns..end].iter().map(|r| r.y + r.h).fold(0.0, f64::max)
        };
        let (mut low, mut high) = (0, self.rects.len().div_ceil(columns));
        while low < high {
            let middle = usize::midpoint(low, high);
            if bottom(middle) <= y { low = middle + 1 } else { high = middle }
        }
        low * columns
    }

    /// Recalcula las posiciones. `current` es la página de referencia para «página completa».
    pub fn arrange(&mut self, view: (f64, f64), dpi: f64, fit: Fit, current: usize) {
        self.view = view;
        self.dpi = dpi;
        self.gap = (10.0 * dpi / 96.0).round();
        if self.sizes.is_empty() {
            return;
        }
        let unit = dpi / 72.0;
        if self.slides {
            self.arrange_slides(view);
            return;
        }
        let usable = ((view.0 - 2.0 * self.gap).max(50.0), (view.1 - 2.0 * self.gap).max(50.0));
        let columns = self.columns();
        let gaps = self.gap * self.extra_columns as f64;
        let zoom = match fit {
            Fit::Free(z) => z,
            Fit::Width => {
                let widest = (0..self.len()).step_by(columns).map(|i| self.row_size(i).0).fold(1.0, f64::max);
                (usable.0 - gaps) / (widest * unit)
            }
            Fit::Page => {
                let (w, h) = self.row_size(current.min(self.len() - 1) / columns * columns);
                ((usable.0 - gaps) / (w * unit)).min(usable.1 / (h * unit))
            }
        };
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let scale = self.zoom * unit;
        let sizes: Vec<_> = (0..self.len())
            .map(|i| self.size(i))
            .map(|(w, h)| ((w * scale).round().max(1.0), (h * scale).round().max(1.0)))
            .collect();
        let row_width = |row: &[(f64, f64)]| row.iter().map(|s| s.0).sum::<f64>() + self.gap * (row.len() - 1) as f64;
        let widest = sizes.chunks(columns).map(row_width).fold(0.0, f64::max);
        let total_w = (widest + 2.0 * self.gap).max(view.0);
        let mut y = self.gap;
        self.rects.clear();
        for row in sizes.chunks(columns) {
            let mut x = ((total_w - row_width(row)) / 2.0).floor();
            for &(w, h) in row {
                self.rects.push(PxRect { x, y, w, h });
                x += w + self.gap;
            }
            y += row.iter().map(|s| s.1).fold(0.0, f64::max) + self.gap;
        }
        self.content = (total_w, y);
    }

    /// Cada página a su mayor tamaño posible, centrada en su propia pantalla.
    fn arrange_slides(&mut self, view: (f64, f64)) {
        let place = |i: usize| {
            let (w, h) = self.size(i);
            let scale = (view.0 / w).min(view.1 / h);
            let (w, h) = ((w * scale).round().max(1.0), (h * scale).round().max(1.0));
            let top = i as f64 * view.1;
            PxRect { x: ((view.0 - w) / 2.0).floor(), y: top + ((view.1 - h) / 2.0).floor(), w, h }
        };
        self.rects = (0..self.len()).map(place).collect();
        self.content = (view.0, view.1 * self.len() as f64);
    }

    pub fn clamp(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let limit = |v: f64, content: f64, view: f64| v.round().clamp(0.0, (content - view).max(0.0));
        (limit(x, self.content.0, self.view.0), limit(y, self.content.1, self.view.1))
    }

    /// Páginas que cortan la franja vertical dada.
    pub fn visible(&self, top: f64, bottom: f64) -> Range<usize> {
        let first = self.row_at(top).min(self.rects.len());
        let last = self.rects.partition_point(|r| r.y < bottom);
        first..last.max(first)
    }

    /// Página que ocupa el centro de la vista.
    pub fn current(&self, scroll_y: f64) -> usize {
        let middle = scroll_y + self.view.1 / 2.0;
        self.row_at(middle).min(self.len().saturating_sub(1))
    }

    pub fn anchor_at(&self, x: f64, y: f64) -> Option<Anchor> {
        let last = self.len().checked_sub(1)?;
        let first = self.row_at(y).min(last / self.columns() * self.columns());
        let end = (first + self.columns()).min(self.len());
        let page = (first..end).find(|&i| self.rects.get(i).is_some_and(|r| x < r.x + r.w)).unwrap_or(end - 1);
        let r = self.rect(page)?;
        Some(Anchor { page, fx: (x - r.x) / r.w, fy: (y - r.y) / r.h })
    }

    pub fn position(&self, a: Anchor) -> Option<(f64, f64)> {
        self.rect(a.page).map(|r| (r.x + a.fx * r.w, r.y + a.fy * r.h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_columns_find_the_right_page() {
        let mut l = Layout::new(vec![(100.0, 200.0), (100.0, 150.0), (100.0, 200.0), (100.0, 200.0), (100.0, 200.0)]);
        l.set_columns(2);
        l.arrange((800.0, 300.0), 72.0, Fit::Free(1.0), 0);
        let r = |i| l.rect(i).expect("existe");
        assert!(r(0).y == r(1).y && r(1).x > r(0).x && r(2).y > r(0).y && r(2).y == r(3).y);
        for i in 0..5 {
            let a = l.anchor_at(r(i).x + 5.0, r(i).y + 5.0).expect("hay página");
            assert_eq!(a.page, i);
        }
        assert_eq!(l.visible(r(2).y, r(2).y + 10.0), 2..4);
        assert_eq!(l.current(r(4).y), 4);
    }

    fn layout(fit: Fit) -> Layout {
        let mut l = Layout::new(vec![(600.0, 800.0), (800.0, 600.0), (600.0, 800.0)]);
        l.arrange((1000.0, 700.0), 96.0, fit, 0);
        l
    }

    #[test]
    fn fits_width_and_page() {
        let l = layout(Fit::Width);
        let widest = (0..3).filter_map(|i| l.rect(i)).map(|r| r.w).fold(0.0, f64::max);
        assert_eq!(widest, 980.0);
        assert_eq!(l.content().0, 1000.0);
        assert_eq!(layout(Fit::Page).rect(0).map(|r| r.h), Some(680.0));
    }

    #[test]
    fn slides_show_one_whole_page_each() {
        let mut l = Layout::new(vec![(600.0, 800.0), (1600.0, 900.0), (600.0, 800.0)]);
        l.set_slides(true);
        l.arrange((1920.0, 1080.0), 96.0, Fit::Width, 0);
        for i in 0..3 {
            let (top, r) = (l.slide_top(i).expect("es una presentación"), l.rect(i).expect("existe"));
            assert_eq!(l.clamp((0.0, top)), (0.0, top));
            assert_eq!((l.visible(top, top + 1080.0), l.current(top)), (i..i + 1, i));
            assert!(r.x >= 0.0 && r.w <= 1920.0 && r.y >= top && r.y + r.h <= top + 1080.0, "{r:?}");
            assert_eq!(l.anchor_at(0.0, top).map(|a| a.page), Some(i));
        }
        assert_eq!(l.rect(1).map(|r| (r.w, r.h)), Some((1920.0, 1080.0)));
        l.set_slides(false);
        assert_eq!(l.slide_top(1), None);
    }

    #[test]
    fn finds_visible_pages() {
        let l = layout(Fit::Free(1.0));
        assert_eq!(l.visible(0.0, 700.0), 0..1);
        let r = l.rect(1).expect("la página 1 existe");
        assert_eq!(l.visible(r.y - 50.0, r.y + 50.0), 0..2);
        assert_eq!(l.current(r.y), 1);
        assert_eq!(l.visible(1e9, 2e9), 3..3);
    }

    #[test]
    fn anchor_survives_zoom() {
        let mut l = layout(Fit::Free(1.0));
        let a = l.anchor_at(500.0, 1500.0).expect("hay páginas");
        l.arrange((1000.0, 700.0), 96.0, Fit::Free(3.0), 0);
        let (x, y) = l.position(a).expect("la página existe");
        let b = l.anchor_at(x, y).expect("hay páginas");
        assert!((a.fx - b.fx).abs() < 1e-9 && (a.fy - b.fy).abs() < 1e-9);
    }

    #[test]
    fn empty_document_is_harmless() {
        let mut l = Layout::new(Vec::new());
        l.arrange((100.0, 100.0), 96.0, Fit::Width, 0);
        assert_eq!(l.visible(0.0, 100.0), 0..0);
        assert_eq!(l.current(0.0), 0);
        assert!(l.anchor_at(1.0, 1.0).is_none());
    }
}
