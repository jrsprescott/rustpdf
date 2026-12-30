//! Preparación de una imagen antes de insertarla: fondo transparente, color de la tinta y recorte.

use image::{DynamicImage, RgbaImage, imageops::FilterType};

use crate::pdfium::Image;
use crate::raster::despeckle;

/// Lado máximo de una imagen sin fondo: sobra para imprimir una firma y no hincha el PDF.
const MAX_SIDE: u32 = 2400;
/// Lado máximo de la muestra del cuadro.
const SAMPLE_SIDE: u32 = 640;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backdrop {
    /// Quita todo el papel, también el que queda dentro de las letras: para firmas y sellos.
    All,
    /// Quita solo lo que rodea al dibujo: para logos y escudos con zonas claras dentro.
    Around,
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Original,
    Darker,
    Blue,
    Black,
}

/// Qué hacer con la imagen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recipe {
    pub backdrop: Backdrop,
    /// De 0 a 2: cuánto se aleja del papel lo que también se quita.
    pub strength: usize,
    pub ink: Ink,
    /// Recortar los bordes que quedan vacíos.
    pub trims: bool,
}

/// Imagen elegida, con una muestra pequeña para probar los ajustes al momento.
pub struct Picture {
    original: Image,
    sample: RgbaImage,
    has_alpha: bool,
}

fn decode(image: &Image) -> Option<RgbaImage> {
    match image {
        Image::Jpeg { data, .. } => image::load_from_memory(data).ok().map(DynamicImage::into_rgba8),
        Image::Pixels { data, width, height } => {
            let mut rgba = RgbaImage::from_raw(*width, *height, data.clone())?;
            rgba.pixels_mut().for_each(|p| p.0.swap(0, 2));
            Some(rgba)
        }
    }
}

/// Reduce una imagen, si hace falta, para que quepa en un cuadrado.
fn reduced(image: RgbaImage, side: u32) -> RgbaImage {
    if image.width().max(image.height()) <= side {
        return image;
    }
    DynamicImage::from(image).resize(side, side, FilterType::Triangle).into_rgba8()
}

impl Picture {
    /// `None` si la imagen está dañada o vacía.
    pub fn new(original: Image) -> Option<Self> {
        let full = decode(&original).filter(|i| i.width() > 0 && i.height() > 0)?;
        let clear = full.pixels().filter(|p| p.0[3] < 250).count();
        let has_alpha = clear * 200 > full.pixels().len();
        Some(Self { sample: reduced(full, SAMPLE_SIDE), original, has_alpha })
    }

    /// Ajustes con los que conviene empezar.
    pub fn suggest(&self, is_signature: bool) -> Recipe {
        let recipe = Recipe { backdrop: Backdrop::Keep, strength: 1, ink: Ink::Original, trims: true };
        if self.has_alpha {
            return recipe;
        }
        if is_signature {
            return Recipe { backdrop: Backdrop::All, ..recipe };
        }
        let (w, h) = self.sample.dimensions();
        let contrast = Paper::read(&self.sample).contrast(&self.sample);
        let edge: Vec<f32> = contrast
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                let (x, y) = (*i as u32 % w, *i as u32 / w);
                x == 0 || y == 0 || x + 1 == w || y + 1 == h
            })
            .map(|(_, c)| *c)
            .collect();
        let plain = edge.iter().filter(|c| **c < 32.0).count();
        // Una foto llega hasta el borde: quitarle «el fondo» la estropearía.
        if plain * 100 < edge.len() * 90 {
            return recipe;
        }
        let drawn = contrast.iter().filter(|c| **c > 60.0).count();
        let backdrop = if drawn * 100 < contrast.len() * 35 { Backdrop::All } else { Backdrop::Around };
        Recipe { backdrop, ..recipe }
    }

    /// Imagen lista para insertar. `None` si los ajustes no dejan nada a la vista.
    pub fn prepare(&self, recipe: Recipe) -> Option<Image> {
        if recipe.backdrop == Backdrop::Keep {
            return Some(self.original.clone());
        }
        let mut done = cut(&reduced(decode(&self.original)?, MAX_SIDE), recipe)?;
        done.pixels_mut().for_each(|p| p.0.swap(0, 2));
        let (width, height) = done.dimensions();
        Some(Image::Pixels { data: done.into_raw(), width, height })
    }

    /// Muestra sobre un tablero de cuadros, que deja ver lo transparente: píxeles, ancho y alto.
    pub fn preview(&self, recipe: Recipe) -> Option<(Vec<u32>, i32, i32)> {
        const SQUARE: u32 = 8;
        let shown = match recipe.backdrop {
            Backdrop::Keep => self.sample.clone(),
            _ => cut(&self.sample, recipe)?,
        };
        let pixels = shown.enumerate_pixels().map(|(x, y, p)| {
            let back = if (x / SQUARE + y / SQUARE).is_multiple_of(2) { 255 } else { 222 };
            let [r, g, b, a] = p.0.map(u32::from);
            let over = |c: u32| (c * a + back * (255 - a)) / 255;
            over(r) << 16 | over(g) << 8 | over(b)
        });
        Some((pixels.collect(), shown.width() as i32, shown.height() as i32))
    }
}

/// Color del papel en cada zona: una foto de una hoja nunca tiene la luz pareja.
struct Paper {
    tile: u32,
    size: (usize, usize),
    colors: Vec<[f32; 3]>,
    is_light: bool,
}

fn light(p: [f32; 3]) -> f32 {
    p[0] * 0.299 + p[1] * 0.587 + p[2] * 0.114
}

/// Color del píxel sobre papel blanco: lo transparente suele guardar un color cualquiera.
fn opaque(p: &image::Rgba<u8>) -> [f32; 3] {
    let a = f32::from(p.0[3]) / 255.0;
    [0, 1, 2].map(|i| f32::from(p.0[i]) * a + 255.0 * (1.0 - a))
}

impl Paper {
    fn read(image: &RgbaImage) -> Self {
        /// Diferencia a partir de la cual una zona ya no es papel en sombra, sino dibujo.
        const FAR: f32 = 100.0;
        let (w, h) = image.dimensions();
        // El color general es el más común en el borde.
        let edge = (0..w).flat_map(|x| [(x, 0), (x, h - 1)]).chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]));
        let mut edge: Vec<[f32; 3]> = edge.map(|(x, y)| opaque(image.get_pixel(x, y))).collect();
        edge.sort_by(|a, b| light(*a).total_cmp(&light(*b)));
        let general = edge[edge.len() / 2];
        let is_light = light(general) >= 110.0;

        let tile = (w.max(h) / 20).max(12);
        let size = (w.div_ceil(tile) as usize, h.div_ceil(tile) as usize);
        let zone = |i: usize| {
            let (x0, y0) = ((i % size.0) as u32 * tile, (i / size.0) as u32 * tile);
            let step = (tile / 16).max(1) as usize;
            let ys = (y0..(y0 + tile).min(h)).step_by(step);
            let mut all: Vec<[f32; 3]> = ys
                .flat_map(|y| (x0..(x0 + tile).min(w)).step_by(step).map(move |x| (x, y)))
                .map(|(x, y)| opaque(image.get_pixel(x, y)))
                .collect();
            all.sort_by(|a, b| light(*a).total_cmp(&light(*b)));
            if is_light {
                all.reverse();
            }
            // El papel es lo más claro de la zona, sin fiarse de los brillos sueltos.
            let part = &all[all.len() / 10..(all.len() * 4 / 10).max(all.len() / 10 + 1)];
            let mean = [0, 1, 2].map(|c| part.iter().map(|p| p[c]).sum::<f32>() / part.len() as f32);
            (0..3).all(|c| (mean[c] - general[c]).abs() < FAR).then_some(mean)
        };
        let mut found: Vec<Option<[f32; 3]>> = (0..size.0 * size.1).map(zone).collect();
        // Las zonas cubiertas de dibujo toman el color de sus vecinas.
        while found.iter().any(Option::is_none) {
            let next: Vec<_> = (0..found.len())
                .map(|i| found[i].or_else(|| average(around(i, size).filter_map(|n| found[n]))))
                .collect();
            if next == found {
                found.iter_mut().for_each(|c| *c = c.or(Some(general)));
            } else {
                found = next;
            }
        }
        let found: Vec<[f32; 3]> = found.into_iter().flatten().collect();
        let colors = (0..found.len()).map(|i| average(around(i, size).map(|n| found[n])).unwrap_or(general)).collect();
        Self { tile, size, colors, is_light }
    }

    /// Color del papel en un punto, sin saltos entre zonas.
    fn at(&self, x: u32, y: u32) -> [f32; 3] {
        let place = |v: u32, count: usize| {
            let v = ((v as f32 + 0.5) / self.tile as f32 - 0.5).clamp(0.0, count as f32 - 1.0);
            let low = v as usize;
            (low, (low + 1).min(count - 1), v - low as f32)
        };
        let ((x0, x1, fx), (y0, y1, fy)) = (place(x, self.size.0), place(y, self.size.1));
        let color = |x: usize, y: usize| self.colors[y * self.size.0 + x];
        let (a, b, c, d) = (color(x0, y0), color(x1, y0), color(x0, y1), color(x1, y1));
        [0, 1, 2].map(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
    }

    /// Cuánto se distingue cada píxel del papel, de 0 a 255.
    fn contrast(&self, image: &RgbaImage) -> Vec<f32> {
        let sign = if self.is_light { 1.0 } else { -1.0 };
        let one = |(x, y, p): (u32, u32, &image::Rgba<u8>)| {
            let (paper, p) = (self.at(x, y), opaque(p));
            // Un brillo sobre papel claro sigue siendo papel.
            (0..3).map(|c| (paper[c] - p[c]) * sign).fold(0.0, f32::max)
        };
        image.enumerate_pixels().map(one).collect()
    }
}

/// Una zona y las que la tocan.
fn around(i: usize, (w, h): (usize, usize)) -> impl Iterator<Item = usize> {
    let (x, y) = (i % w, i / w);
    (y.saturating_sub(1)..(y + 2).min(h))
        .flat_map(move |y| (x.saturating_sub(1)..(x + 2).min(w)).map(move |x| y * w + x))
}

fn average(colors: impl Iterator<Item = [f32; 3]>) -> Option<[f32; 3]> {
    let (sum, count) = colors.fold(([0.0; 3], 0.0), |(s, n), c| ([s[0] + c[0], s[1] + c[1], s[2] + c[2]], n + 1.0));
    (count > 0.0).then(|| sum.map(|s| s / count))
}

fn cut(image: &RgbaImage, recipe: Recipe) -> Option<RgbaImage> {
    /// Con menos opacidad el color propio ya no se puede saber.
    const FAINT: f32 = 0.3;
    let (w, h) = image.dimensions();
    let paper = Paper::read(image);
    let contrast = paper.contrast(image);
    let low = [12.0, 24.0, 44.0][recipe.strength.min(2)];
    // La tinta más marcada decide a partir de dónde un trazo es del todo opaco.
    let mut strong: Vec<f32> = contrast.iter().copied().filter(|c| *c > low * 1.5).collect();
    if strong.is_empty() {
        return None;
    }
    let at = strong.len() * 8 / 10;
    let peak = *strong.select_nth_unstable_by(at, f32::total_cmp).1;
    let high = low + ((peak - low) * 0.6).max(8.0);
    let mut alpha: Vec<f32> = contrast.iter().map(|c| ((c - low) / (high - low)).clamp(0.0, 1.0)).collect();
    if recipe.backdrop == Backdrop::Around {
        let outside = flooded(&alpha, w as usize, h as usize);
        // Dentro del dibujo todo es opaco; en su borde se conserva la transición.
        let is_edge = |i: usize| outside[i] || around(i, (w as usize, h as usize)).any(|n| outside[n]);
        alpha = (0..alpha.len()).map(|i| if is_edge(i) { alpha[i] } else { 1.0 }).collect();
    } else {
        // El polvo y el grano del papel son manchas de pocos píxeles.
        let mut ink: Vec<bool> = alpha.iter().map(|a| *a > 0.0).collect();
        despeckle(&mut ink, w as usize, 3 + (w.max(h) / 200) as usize);
        alpha.iter_mut().zip(ink).filter(|(_, keep)| !keep).for_each(|(a, _)| *a = 0.0);
    }
    let solid = image.pixels().zip(&alpha).filter(|(_, a)| **a > 0.9).map(|(p, _)| opaque(p));
    let ink = average(solid)?;

    let mut out = RgbaImage::new(w, h);
    for ((x, y, p), a) in out.enumerate_pixels_mut().zip(&alpha) {
        let mut a = *a;
        let seen = opaque(image.get_pixel(x, y));
        let own = if a >= 1.0 {
            seen
        } else if a < FAINT {
            ink
        } else {
            // El borde de un trazo mezcla tinta y papel: se le quita la parte de papel.
            let paper = paper.at(x, y);
            [0, 1, 2].map(|c| (paper[c] + (seen[c] - paper[c]) / a).clamp(0.0, 255.0))
        };
        let own = match recipe.ink {
            Ink::Original => own,
            Ink::Darker => {
                a = a.powf(0.6);
                own.map(|c| c * 0.55)
            }
            Ink::Blue => [16.0, 42.0, 120.0],
            Ink::Black => [16.0, 16.0, 16.0],
        };
        let [r, g, b] = own.map(|c| c.round() as u8);
        p.0 = [r, g, b, (a * 255.0).round() as u8];
    }
    if recipe.trims { trimmed(&out) } else { Some(out) }
}

/// Papel al que se llega desde el borde sin cruzar el dibujo.
fn flooded(alpha: &[f32], w: usize, h: usize) -> Vec<bool> {
    let mut out = vec![false; alpha.len()];
    let edge = (0..w).flat_map(|x| [x, (h - 1) * w + x]).chain((0..h).flat_map(|y| [y * w, y * w + w - 1]));
    let mut pending: Vec<usize> = edge.collect();
    while let Some(i) = pending.pop() {
        if out[i] || alpha[i] > 0.5 {
            continue;
        }
        out[i] = true;
        let (x, y) = (i % w, i / w);
        pending.extend([(x > 0).then(|| i - 1), (x + 1 < w).then_some(i + 1)].into_iter().flatten());
        pending.extend([(y > 0).then(|| i - w), (y + 1 < h).then_some(i + w)].into_iter().flatten());
    }
    out
}

/// Quita los bordes vacíos. `None` si no queda nada.
fn trimmed(image: &RgbaImage) -> Option<RgbaImage> {
    const VISIBLE: u8 = 24;
    const MARGIN: u32 = 2;
    let (w, h) = image.dimensions();
    let seen = image.enumerate_pixels().filter(|(_, _, p)| p.0[3] > VISIBLE);
    let (x0, y0, x1, y1) = seen
        .fold((u32::MAX, u32::MAX, 0, 0), |(x0, y0, x1, y1), (x, y, _)| (x0.min(x), y0.min(y), x1.max(x), y1.max(y)));
    if x0 > x1 {
        return None;
    }
    let (x0, y0) = (x0.saturating_sub(MARGIN), y0.saturating_sub(MARGIN));
    let (x1, y1) = ((x1 + MARGIN).min(w - 1), (y1 + MARGIN).min(h - 1));
    Some(image::imageops::crop_imm(image, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image())
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    const ALL: Recipe = Recipe { backdrop: Backdrop::All, strength: 1, ink: Ink::Original, trims: false };

    fn picture(w: u32, h: u32, color: impl Fn(u32, u32) -> [u8; 3]) -> Picture {
        let image = RgbaImage::from_fn(w, h, |x, y| {
            let [r, g, b] = color(x, y);
            Rgba([b, g, r, 255])
        });
        Picture::new(Image::Pixels { data: image.into_raw(), width: w, height: h }).expect("es válida")
    }

    /// Firma azul en una hoja fotografiada con sombra y grano.
    fn signature() -> Picture {
        picture(400, 200, |x, y| {
            let noise = (x * 7919 + y * 104_729) % 9;
            let paper = 235 - (x / 5) as u8 - noise as u8;
            let is_ink = x > 60 && x < 340 && (y as i32 - 100 - ((x as f32 / 20.0).sin() * 40.0) as i32).abs() < 4;
            if is_ink { [20, 40, 130] } else { [paper, paper, paper - 6] }
        })
    }

    fn parts(image: &Image) -> (&[u8], u32, u32) {
        match image {
            Image::Pixels { data, width, height } => (data, *width, *height),
            Image::Jpeg { .. } => panic!("debe llevar transparencia"),
        }
    }

    #[test]
    fn paper_disappears_even_in_shadow() {
        let p = signature();
        let done = p.prepare(ALL).expect("queda la firma");
        let (data, w, h) = parts(&done);
        assert_eq!((w, h), (400, 200));
        let alpha = |x: usize, y: usize| data[(y * 400 + x) * 4 + 3];
        for (x, y) in [(2, 2), (397, 197), (397, 2), (200, 20), (30, 100)] {
            assert_eq!(alpha(x, y), 0, "queda papel en {x},{y}");
        }
        let y = 100 + ((200.0f32 / 20.0).sin() * 40.0) as usize;
        let y = if (200.0f32 / 20.0).sin() < 0.0 { 100 - ((200.0f32 / 20.0).sin().abs() * 40.0) as usize } else { y };
        let ink = &data[(y * 400 + 200) * 4..][..4];
        assert!(ink[3] == 255 && ink[0] > 100 && ink[2] < 60, "la tinta sigue azul: {ink:?}");
        let clear = data.chunks(4).filter(|p| p[3] == 0).count();
        assert!(clear > 400 * 200 * 9 / 10, "{clear}");

        let small = p.prepare(Recipe { trims: true, ..ALL }).expect("queda la firma");
        assert!(small.size().0 < 300 && small.size().1 < 110, "{small:?}");
        let blue = p.prepare(Recipe { ink: Ink::Black, ..ALL }).expect("queda la firma");
        assert!(parts(&blue).0.chunks(4).all(|p| p[..3] == [16, 16, 16]));
    }

    #[test]
    fn a_logo_keeps_its_inner_white() {
        let logo = picture(200, 200, |x, y| {
            let d = (x as f32 - 100.0).hypot(y as f32 - 100.0);
            if (40.0..90.0).contains(&d) { [190, 20, 30] } else { [255, 255, 255] }
        });
        assert_eq!(logo.suggest(false).backdrop, Backdrop::Around);
        let done = logo.prepare(Recipe { backdrop: Backdrop::Around, ..ALL }).expect("queda el logo");
        let alpha = |x: usize, y: usize| parts(&done).0[(y * 200 + x) * 4 + 3];
        assert_eq!((alpha(1, 1), alpha(100, 100), alpha(100, 40)), (0, 255, 255));
        let done = logo.prepare(ALL).expect("queda el logo");
        assert_eq!(parts(&done).0[(100 * 200 + 100) * 4 + 3], 0);
    }

    #[test]
    fn suggestions_respect_photos_and_transparent_images() {
        assert_eq!(signature().suggest(false).backdrop, Backdrop::All);
        let photo = picture(120, 90, |x, y| [(x * 2) as u8, (y * 2) as u8, ((x * y) % 255) as u8]);
        assert_eq!(photo.suggest(false).backdrop, Backdrop::Keep);
        let clear =
            Image::Pixels { data: [[0, 0, 0, 0], [90, 20, 10, 255]].concat().repeat(50), width: 10, height: 10 };
        let p = Picture::new(clear.clone()).expect("es válida");
        assert_eq!(p.suggest(true).backdrop, Backdrop::Keep);
        assert_eq!(p.prepare(p.suggest(true)), Some(clear), "no se toca");
        let blank = picture(50, 50, |_, _| [250, 250, 250]);
        assert!(blank.prepare(ALL).is_none() && blank.preview(ALL).is_none());
    }
}
