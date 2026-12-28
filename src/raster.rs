//! Tratamiento de imágenes en grises: lo comparten la compresión, el reconocimiento y la limpieza de escaneos.

/// Imagen en grises, de 0 (negro) a 255 (blanco), por filas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

impl Gray {
    /// Imagen a partir de sus grises; `None` si no cuadran con el tamaño o está vacía.
    pub fn new(w: usize, h: usize, data: Vec<u8>) -> Option<Self> {
        (w > 0 && h > 0 && data.len() == w * h).then_some(Self { w, h, data })
    }

    /// Convierte píxeles BGRX dibujados por PDFium.
    pub fn from_bgrx(pixels: &[u32], w: usize, h: usize) -> Option<Self> {
        let gray = pixels.iter().map(|p| {
            let [b, g, r, _] = p.to_le_bytes().map(u32::from);
            ((r * 299 + g * 587 + b * 114) / 1000) as u8
        });
        Self::new(w, h, gray.collect())
    }

    /// Reduce promediando bloques de `n` × `n` píxeles.
    #[cfg(test)]
    pub fn shrunk(&self, n: usize) -> Self {
        let n = n.clamp(1, self.w.min(self.h));
        let (w, h) = (self.w / n, self.h / n);
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let sum: usize = (0..n)
                    .map(|dy| {
                        let start = (y * n + dy) * self.w + x * n;
                        self.data[start..start + n].iter().map(|&v| usize::from(v)).sum::<usize>()
                    })
                    .sum();
                data.push((sum / (n * n)) as u8);
            }
        }
        Self { w, h, data }
    }

    /// El papel no es blanco: fotocopia, sombra del lomo o papel de color.
    pub fn has_dirty_paper(&self) -> bool {
        let mut counts = [0usize; 256];
        self.data.iter().for_each(|&v| counts[usize::from(v)] += 1);
        // Un quinto de la hoja más oscuro que el papel limpio, sin contar la tinta.
        let gray: usize = counts[90..225].iter().sum();
        gray * 5 > self.data.len()
    }

    /// Lleva el papel a blanco dividiendo cada punto por la luz de su zona.
    pub fn whitened(&self) -> Self {
        /// Lado de cada zona en píxeles.
        const TILE: usize = 48;
        let (tw, th) = (self.w.div_ceil(TILE), self.h.div_ceil(TILE));
        // La luz del papel en cada zona es la de sus puntos más claros.
        let mut light = vec![0f32; tw * th];
        for ty in 0..th {
            for tx in 0..tw {
                let mut counts = [0usize; 256];
                let mut total = 0;
                for y in ty * TILE..((ty + 1) * TILE).min(self.h) {
                    for &v in &self.data[y * self.w + tx * TILE..y * self.w + ((tx + 1) * TILE).min(self.w)] {
                        counts[usize::from(v)] += 1;
                        total += 1;
                    }
                }
                let mut left: usize = total / 5;
                let level = (0..256).rev().find(|&v| {
                    left = left.saturating_sub(counts[v]);
                    left == 0
                });
                light[ty * tw + tx] = level.unwrap_or(255).max(60) as f32;
            }
        }
        let mut data = Vec::with_capacity(self.data.len());
        let place = |v: usize, max: usize| {
            let p = ((v as f32 + 0.5) / TILE as f32 - 0.5).clamp(0.0, (max - 1) as f32);
            (p as usize, (p as usize + 1).min(max - 1), p.fract())
        };
        for y in 0..self.h {
            let (y0, y1, fy) = place(y, th);
            for x in 0..self.w {
                let (x0, x1, fx) = place(x, tw);
                let top = light[y0 * tw + x0] * (1.0 - fx) + light[y0 * tw + x1] * fx;
                let bottom = light[y1 * tw + x0] * (1.0 - fx) + light[y1 * tw + x1] * fx;
                let paper = top * (1.0 - fy) + bottom * fy;
                data.push((f32::from(self.data[y * self.w + x]) * 250.0 / paper).min(255.0) as u8);
            }
        }
        Self { w: self.w, h: self.h, data }
    }

    /// Imagen girada 90° a la derecha.
    pub fn quarter_turn(&self) -> Self {
        let data = (0..self.w).flat_map(|x| (0..self.h).rev().map(move |y| self.data[y * self.w + x])).collect();
        Self { w: self.h, h: self.w, data }
    }

    /// Píxeles de tinta (`true`) según la luz de su entorno: aguanta fondos grises, sombras y manchas suaves.
    ///
    /// Método de Bradley y Roth: es tinta lo que está claramente por debajo de la media de su alrededor.
    pub fn ink(&self) -> Vec<bool> {
        /// Cuánto más oscuro que su entorno debe ser un punto, en tanto por ciento.
        const DARKER: u64 = 14;
        /// Un punto más claro que esto nunca es tinta, aunque su entorno sea blanco puro.
        const PAPER: u8 = 225;
        /// Más oscuro que esto siempre lo es: el centro de una mancha maciza no contrasta con su entorno.
        const SOLID: u8 = 50;
        let (w, h) = (self.w, self.h);
        let radius = (w.max(h) / 64).max(8);
        let mut sums = vec![0u64; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0;
            for x in 0..w {
                row += u64::from(self.data[y * w + x]);
                sums[(y + 1) * (w + 1) + x + 1] = sums[y * (w + 1) + x + 1] + row;
            }
        }
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let (y0, y1) = (y.saturating_sub(radius), (y + radius + 1).min(h));
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(radius), (x + radius + 1).min(w));
                let at = |y: usize, x: usize| sums[y * (w + 1) + x];
                let sum = at(y1, x1) + at(y0, x0) - at(y0, x1) - at(y1, x0);
                let (count, value) = (((y1 - y0) * (x1 - x0)) as u64, self.data[y * w + x]);
                out.push(value < SOLID || value < PAPER && u64::from(value) * count * 100 < sum * (100 - DARKER));
            }
        }
        out
    }
}

/// Quita las motas: grupos de tinta de hasta `max` píxeles sin nada alrededor.
pub fn despeckle(ink: &mut [bool], w: usize, max: usize) {
    if w == 0 {
        return;
    }
    let h = ink.len() / w;
    let mut seen = vec![false; ink.len()];
    let mut group = Vec::new();
    for start in 0..ink.len() {
        if !ink[start] || seen[start] {
            continue;
        }
        group.clear();
        group.push(start);
        seen[start] = true;
        let mut next = 0;
        while next < group.len() {
            let (x, y) = (group[next] % w, group[next] / w);
            next += 1;
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let i = ny * w + nx;
                    if ink[i] && !seen[i] {
                        seen[i] = true;
                        group.push(i);
                    }
                }
            }
        }
        if group.len() <= max {
            group.iter().for_each(|&i| ink[i] = false);
        }
    }
}

/// Inclinación del texto en grados: positiva si las líneas bajan hacia la derecha. `None` si no está clara.
///
/// Busca el ángulo en que las filas de tinta quedan más marcadas: con el texto derecho, los
/// renglones y los espacios entre ellos se separan al máximo.
pub fn skew(ink: &[bool], w: usize) -> Option<f64> {
    /// Un documento más torcido que esto no es un descuido al escanear.
    const LIMIT: f64 = 12.0;
    const MIN_POINTS: usize = 400;
    if w == 0 {
        return None;
    }
    let h = ink.len() / w;
    // Basta el borde inferior de las letras: es lo que dibuja el renglón.
    let points: Vec<(f64, f64)> = (0..(h.max(1) - 1) * w)
        .filter(|&i| ink[i] && !ink[i + w])
        .map(|i| ((i % w) as f64 - w as f64 / 2.0, (i / w) as f64))
        .collect();
    if points.len() < MIN_POINTS {
        return None;
    }
    let margin = (w as f64 * LIMIT.to_radians().tan()).ceil() as usize + 2;
    let mut rows = vec![0u32; h + margin * 2];
    let mut score = |degrees: f64| {
        let slope = degrees.to_radians().tan();
        rows.fill(0);
        for (x, y) in &points {
            let row = (y - x * slope).round() + margin as f64;
            if let Some(r) = rows.get_mut(row.max(0.0) as usize) {
                *r += 1;
            }
        }
        rows.iter().map(|&r| u64::from(r) * u64::from(r)).sum::<u64>()
    };
    let mut best = |from: f64, step: f64, count: i32| {
        (0..=count).map(|i| from + f64::from(i) * step).map(|a| (score(a), a)).max_by_key(|s| s.0)
    };
    let (_, coarse) = best(-LIMIT, 0.5, (LIMIT * 4.0) as i32)?;
    let (peak, fine) = best(coarse - 0.5, 0.05, 20)?;
    // Sin renglones, todos los ángulos puntúan parecido: mejor no tocar la página.
    let away = score(fine + 4.0).max(score(fine - 4.0));
    (peak * 10 > away * 12 && fine.abs() < LIMIT - 0.5).then_some(fine)
}

/// Parte de cada lado que cuenta como borde.
const EDGE: usize = 25;

/// Porcentaje de tinta, sin contar los bordes, donde los escáneres dejan sombras.
pub fn coverage(ink: &[bool], w: usize) -> f64 {
    if w == 0 || ink.is_empty() {
        return 0.0;
    }
    let h = ink.len() / w;
    let (mx, my) = (w / EDGE, h / EDGE);
    let (mut dark, mut all) = (0usize, 0usize);
    for row in ink.chunks_exact(w).skip(my).take(h.saturating_sub(my * 2)) {
        let row = &row[mx..w - mx];
        dark += row.iter().filter(|&&i| i).count();
        all += row.len();
    }
    dark as f64 * 100.0 / all.max(1) as f64
}

/// Puntos de tinta en los bordes que [`coverage`] ignora, sin las sombras del escáner, que llegan al canto.
pub fn edge_ink(ink: &[bool], w: usize) -> usize {
    if w == 0 || ink.is_empty() {
        return 0;
    }
    let h = ink.len() / w;
    let mut left = ink.to_vec();
    let sides = (0..w).flat_map(|x| [x, (h - 1) * w + x]).chain((0..h).flat_map(|y| [y * w, y * w + w - 1]));
    let mut pending: Vec<usize> = sides.collect();
    while let Some(i) = pending.pop() {
        if std::mem::take(&mut left[i]) {
            let (x, y) = (i % w, i / w);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                pending.extend((x.saturating_sub(1)..=(x + 1).min(w - 1)).map(|nx| ny * w + nx).filter(|&n| left[n]));
            }
        }
    }
    let (mx, my) = (w / EDGE, h / EDGE);
    let is_edge = |i: usize| {
        let (x, y) = (i % w, i / w);
        x < mx || x >= w - mx || y < my || y >= h - my
    };
    left.iter().enumerate().filter(|&(i, &on)| on && is_edge(i)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renglones de «letras» con la inclinación dada.
    fn page(degrees: f64) -> Gray {
        let (w, h) = (800usize, 1000usize);
        let slope = degrees.to_radians().tan();
        let mut data = vec![240u8; w * h];
        for y in 0..h {
            for x in 80..720 {
                let line = y as f64 - (x as f64 - 400.0) * slope;
                if line > 80.0 && line < 900.0 && line % 30.0 < 12.0 && x % 11 < 7 {
                    data[y * w + x] = 60;
                }
            }
        }
        Gray::new(w, h, data).expect("medidas correctas")
    }

    #[test]
    fn measures_the_skew_of_text() {
        for degrees in [-7.0, -1.3, 0.0, 0.4, 3.0] {
            let p = page(degrees);
            let found = skew(&p.ink(), p.w).expect("hay renglones");
            assert!((found - degrees).abs() < 0.15, "{degrees} → {found}");
        }
        assert_eq!(skew(&vec![false; 800 * 1000], 800), None);
    }

    #[test]
    fn ink_ignores_a_shaded_background() {
        let (w, h) = (400, 400);
        // Fondo que se oscurece hacia la derecha, con una raya apenas más oscura que él.
        let data = (0..w * h)
            .map(|i| {
                let paper = 230 - (i % w) / 4;
                if (190..196).contains(&(i / w)) { (paper / 2) as u8 } else { paper as u8 }
            })
            .collect();
        let ink = Gray::new(w, h, data).expect("medidas correctas").ink();
        assert!(ink[192 * w + 20] && ink[192 * w + 380]);
        assert_eq!(ink.iter().filter(|&&i| i).count(), 6 * w);
    }

    #[test]
    fn four_quarter_turns_are_a_full_one() {
        let image = Gray::new(4, 3, (0..12).collect()).expect("medidas correctas");
        let once = image.quarter_turn();
        // La esquina inferior izquierda pasa a ser la superior izquierda.
        assert_eq!((once.w, once.h, once.data[0]), (3, 4, 8));
        assert_eq!(once.quarter_turn().quarter_turn().quarter_turn(), image);
    }

    #[test]
    fn whitens_gray_paper() {
        let (w, h) = (200, 200);
        let data = (0..w * h).map(|i| if i % 40 < 3 { 40 } else { 150 }).collect();
        let gray = Gray::new(w, h, data).expect("medidas correctas");
        assert!(gray.has_dirty_paper());
        let white = gray.whitened();
        assert!(!white.has_dirty_paper() && white.data[20] > 245 && white.data[0] < 90);
    }

    #[test]
    fn removes_specks_but_not_letters() {
        let w = 20;
        let mut ink = vec![false; w * 20];
        ink[25] = true;
        (100..110).for_each(|i| ink[i] = true);
        despeckle(&mut ink, w, 3);
        assert_eq!(ink.iter().filter(|&&i| i).count(), 10);
    }

    #[test]
    fn coverage_skips_the_scanner_shadow() {
        let w = 100;
        let mut ink = vec![false; w * 100];
        (0..100).for_each(|y| ink[y * w] = true);
        assert_eq!(coverage(&ink, w), 0.0);
        ink[50 * w + 50] = true;
        assert!(coverage(&ink, w) > 0.0);
    }
}
