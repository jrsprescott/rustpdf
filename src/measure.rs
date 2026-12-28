//! Distancias y áreas sobre planos y croquis, según su escala.

/// Punto de 0 a 1 en la página.
type Point = (f32, f32);

/// Unidades en que se da el resultado y sus milímetros.
pub const UNITS: [(&str, f64); 4] = [("m", 1000.0), ("cm", 10.0), ("mm", 1.0), ("km", 1_000_000.0)];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    /// Cuántas veces mayor es la realidad que el papel: 100 en un plano 1:100.
    pub ratio: f64,
    /// Dentro de [`UNITS`].
    pub unit: usize,
}

// `parse` no deja pasar un valor que no sea finito.
impl Eq for Scale {}

impl Default for Scale {
    fn default() -> Self {
        Self { ratio: 1.0, unit: 1 }
    }
}

const MM_PER_POINT: f64 = 25.4 / 72.0;

/// Lee una escala como `100`, `1:100`, `1/100` o `1 : 2,5`.
pub fn parse(text: &str) -> Option<f64> {
    let number = |t: &str| t.trim().replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0);
    let ratio = match text.split_once([':', '/']) {
        Some((paper, real)) => number(real)? / number(paper)?,
        None => number(text)?,
    };
    (1e-3..=1e8).contains(&ratio).then_some(ratio)
}

/// Escribe un número con coma decimal y sin más cifras de las que da una hoja medida a mano.
fn written(value: f64) -> String {
    let decimals = if value >= 1000.0 { 0 } else { 2 };
    let text = format!("{value:.decimals$}");
    let (whole, rest) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) && whole.len() > 4 {
            out.push('\u{A0}');
        }
        out.push(c);
    }
    if rest.is_empty() { out } else { format!("{out},{rest}") }
}

impl Scale {
    fn unit(self) -> (&'static str, f64) {
        UNITS[self.unit.min(UNITS.len() - 1)]
    }

    /// De la página, que mide `size` puntos, a la unidad elegida.
    fn real(self, p: Point, size: (f64, f64)) -> (f64, f64) {
        let k = MM_PER_POINT * self.ratio / self.unit().1;
        (f64::from(p.0) * size.0 * k, f64::from(p.1) * size.1 * k)
    }

    fn length(self, points: impl Iterator<Item = (Point, Point)>, size: (f64, f64)) -> f64 {
        points
            .map(|(a, b)| {
                let (a, b) = (self.real(a, size), self.real(b, size));
                (b.0 - a.0).hypot(b.1 - a.1)
            })
            .sum()
    }

    pub fn distance(self, from: Point, to: Point, size: (f64, f64)) -> String {
        format!("{} {}", written(self.length(std::iter::once((from, to)), size)), self.unit().0)
    }

    /// Área y perímetro de un contorno cerrado.
    pub fn area(self, outline: &[Point], size: (f64, f64)) -> String {
        let sides = || outline.iter().copied().zip(outline.iter().copied().cycle().skip(1));
        let double: f64 = sides()
            .map(|(a, b)| {
                let (a, b) = (self.real(a, size), self.real(b, size));
                a.0 * b.1 - b.0 * a.1
            })
            .sum();
        let unit = self.unit().0;
        let area = written((double / 2.0).abs());
        format!("A = {area} {unit}² · P = {} {unit}", written(self.length(sides(), size)))
    }
}

/// Punto donde se escribe el área: el centro del contorno.
pub fn center(outline: &[Point]) -> Point {
    let n = outline.len().max(1) as f32;
    (outline.iter().map(|p| p.0).sum::<f32>() / n, outline.iter().map(|p| p.1).sum::<f32>() / n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_usual_scales() {
        for (text, ratio) in [("100", 100.0), ("1:50", 50.0), ("1 / 2,5", 2.5), ("2:1", 0.5)] {
            assert_eq!(parse(text), Some(ratio), "{text}");
        }
        for text in ["", "0", "1:0", "-5", "abc", "inf", "1:NaN"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn measures_a_plan() {
        // Una hoja de 200 × 100 mm a escala 1:100: 20 × 10 m.
        let size = (200.0 / MM_PER_POINT, 100.0 / MM_PER_POINT);
        let plan = Scale { ratio: 100.0, unit: 0 };
        assert_eq!(plan.distance((0.0, 0.5), (1.0, 0.5), size), "20,00 m");
        assert_eq!(plan.distance((0.0, 0.0), (0.15, 0.4), size), "5,00 m");
        let half = [(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (0.0, 1.0)];
        assert_eq!(plan.area(&half, size), "A = 100,00 m² · P = 40,00 m");
        // El sentido en que se marca no cambia el resultado.
        let back: Vec<_> = half.iter().rev().copied().collect();
        assert_eq!(plan.area(&back, size), plan.area(&half, size));
        assert_eq!(center(&half), (0.25, 0.5));
        assert_eq!(written(1_234_567.8), "1\u{A0}234\u{A0}568");
        assert_eq!(written(1234.0), "1234");
    }
}
