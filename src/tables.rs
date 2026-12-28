//! Reconstrucción de párrafos y tablas a partir de la posición del texto.

use crate::pdfium::{TextSpan, TextStyle};
use crate::text::Rect;

/// Línea visual: tramos a la misma altura, de izquierda a derecha.
#[derive(Debug, Clone)]
pub struct Row {
    pub rect: Rect,
    pub spans: Vec<TextSpan>,
}

#[derive(Debug, Clone)]
pub enum Block {
    /// `centers` son las alturas medias de la primera y la última línea; `tabs`, el inicio de cada
    /// columna cuando la línea tiene varias.
    Paragraph {
        spans: Vec<TextSpan>,
        rect: Rect,
        lines: usize,
        centers: (f32, f32),
        tabs: Vec<f32>,
    },
    Table {
        cells: Vec<Vec<String>>,
        rect: Rect,
    },
}

impl Block {
    pub fn top(&self) -> f32 {
        match self {
            Self::Paragraph { rect, .. } | Self::Table { rect, .. } => rect.y0,
        }
    }
}

fn height(r: &Rect) -> f32 {
    r.y1 - r.y0
}

/// Agrupa los tramos en líneas visuales.
pub fn rows(mut spans: Vec<TextSpan>) -> Vec<Row> {
    spans.sort_by(|a, b| (a.rect.y0 + a.rect.y1).total_cmp(&(b.rect.y0 + b.rect.y1)));
    let mut rows: Vec<Row> = Vec::new();
    for span in spans {
        let middle = (span.rect.y0 + span.rect.y1) / 2.0;
        match rows.last_mut() {
            Some(row) if middle < row.rect.y1 && middle > row.rect.y0 => {
                row.rect = row.rect.union(span.rect);
                row.spans.push(span);
            }
            _ => rows.push(Row { rect: span.rect, spans: vec![span] }),
        }
    }
    for row in &mut rows {
        row.spans.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
    }
    rows
}

/// Hueco entre columnas, en alturas de línea. El texto justificado deja huecos menores.
const COLUMN_GAP: f32 = 1.3;

/// Une los tramos contiguos de una fila: lo que queda separado son celdas distintas.
fn cells(row: &Row) -> Vec<(Rect, String)> {
    let mut out: Vec<(Rect, String)> = Vec::new();
    for s in &row.spans {
        match out.last_mut() {
            Some((r, text)) if s.rect.x0 - r.x1 < height(&row.rect).max(0.005) * COLUMN_GAP => {
                if s.rect.x0 - r.x1 > height(&row.rect) * 0.12 && !text.ends_with(' ') && !s.text.starts_with(' ') {
                    text.push(' ');
                }
                text.push_str(&s.text);
                *r = r.union(s.rect);
            }
            _ => out.push((s.rect, s.text.clone())),
        }
    }
    for (_, text) in &mut out {
        *text = text.trim().to_owned();
    }
    out
}

/// Columnas de una tabla: franjas horizontales que ocupan las celdas de sus filas.
fn columns(rows: &[Vec<(Rect, String)>]) -> Vec<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = rows.iter().filter(|r| r.len() > 1).flatten().map(|(r, _)| (r.x0, r.x1)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f32, f32)> = Vec::new();
    for (a, b) in spans {
        match out.last_mut() {
            Some(last) if a < last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn grid(rows: &[Vec<(Rect, String)>]) -> Vec<Vec<String>> {
    let columns = columns(rows);
    let nearest = |r: &Rect| {
        let middle = (r.x0 + r.x1) / 2.0;
        let distance = |c: &(f32, f32)| (c.0 - middle).max(middle - c.1).max(0.0);
        // Una celda ancha que abarca varias columnas se escribe en la primera que toca.
        columns
            .iter()
            .position(|c| r.x0 < c.1 && r.x1 > c.0)
            .or_else(|| (0..columns.len()).min_by(|&a, &b| distance(&columns[a]).total_cmp(&distance(&columns[b]))))
            .unwrap_or(0)
    };
    rows.iter()
        .map(|row| {
            let mut line = vec![String::new(); columns.len().max(1)];
            for (r, text) in row {
                let cell = &mut line[nearest(r)];
                if !cell.is_empty() {
                    cell.push(' ');
                }
                cell.push_str(text);
            }
            line
        })
        .collect()
}

/// Toda la página como cuadrícula, para una hoja de cálculo.
pub fn sheet(spans: Vec<TextSpan>) -> Vec<Vec<String>> {
    grid(&rows(spans).iter().map(cells).collect::<Vec<_>>())
}

fn same_look(a: &TextStyle, b: &TextStyle) -> bool {
    (a.size - b.size).abs() < 0.6
}

/// Divide la página en párrafos y tablas, de arriba abajo.
pub fn blocks(spans: Vec<TextSpan>) -> Vec<Block> {
    /// Una tabla necesita varias filas seguidas con más de una celda.
    const MIN_TABLE_ROWS: usize = 3;
    let rows = rows(spans);
    let split: Vec<_> = rows.iter().map(cells).collect();
    let mut out: Vec<Block> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let near = |j: usize| j == i || rows[j].rect.y0 - rows[j - 1].rect.y1 < height(&rows[j].rect) * 2.5;
        let run = (i..rows.len()).take_while(|&j| split[j].len() > 1 && near(j)).count();
        if run >= MIN_TABLE_ROWS && columns(&split[i..i + run]).len() > 1 {
            let rect = rows[i..i + run].iter().map(|r| r.rect).reduce(Rect::union).unwrap_or_default();
            out.push(Block::Table { cells: grid(&split[i..i + run]), rect });
            i += run;
            continue;
        }
        let row = &rows[i];
        i += 1;
        // Continúa el párrafo si la línea anterior llegaba casi al margen y el aspecto coincide.
        let center = (row.rect.y0 + row.rect.y1) / 2.0;
        if let Some(Block::Paragraph { spans, rect, lines, centers, tabs }) = out.last_mut()
            && tabs.is_empty()
            && split[i - 1].len() == 1
            && let (Some(last), Some(first)) = (spans.last(), row.spans.first())
            && same_look(&last.style, &first.style)
            && row.rect.y0 - rect.y1 < height(&row.rect) * 0.9
            && (row.rect.x0 - rect.x0).abs() < 0.03
            && last.rect.x1 > rect.x0 + 0.85 * (rect.x1.max(row.rect.x1) - rect.x0)
            && !last.text.trim_end().ends_with(['.', ':'])
        {
            let hyphen = last.text.ends_with('-');
            *rect = rect.union(row.rect);
            *lines += 1;
            centers.1 = center;
            if let Some(last) = spans.last_mut()
                && !hyphen
                && !last.text.ends_with(' ')
            {
                last.text.push(' ');
            }
            spans.extend(row.spans.iter().cloned());
            continue;
        }
        let mut spans = row.spans.clone();
        let mut tabs = Vec::new();
        for k in 1..spans.len() {
            let gap = spans[k].rect.x0 - spans[k - 1].rect.x1;
            if gap >= height(&row.rect).max(0.005) * COLUMN_GAP {
                spans[k - 1].text.push('\t');
                tabs.push(spans[k].rect.x0);
            } else if gap > height(&row.rect) * 0.12
                && !spans[k - 1].text.ends_with(' ')
                && !spans[k].text.starts_with(' ')
            {
                spans[k - 1].text.push(' ');
            }
        }
        out.push(Block::Paragraph { spans, rect: row.rect, lines: 1, centers: (center, center), tabs });
    }
    out
}

/// Interpreta un número con el formato peruano: coma para miles y punto decimal.
pub fn number(text: &str) -> Option<f64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, decimals) = digits.split_once('.').unwrap_or((digits, "0"));
    let groups: Vec<&str> = whole.split(',').collect();
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let grouped = groups.len() == 1 || (groups[0].len() <= 3 && groups[1..].iter().all(|g| g.len() == 3));
    // Un DNI o código con cero inicial, o con muchas cifras, debe seguir siendo texto.
    let is_code = (whole.len() > 1 && whole.starts_with('0')) || whole.len() > 12;
    let valid = grouped && groups.iter().all(|g| all_digits(g)) && all_digits(decimals) && !is_code;
    if valid { text.replace(',', "").parse().ok() } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Family, Rgb};

    fn span(text: &str, x: f32, y: f32) -> TextSpan {
        let style = TextStyle { family: Family::Sans, bold: false, italic: false, size: 10.0, color: Rgb(0, 0, 0) };
        let rect = Rect { x0: x, y0: y, x1: x + 0.01 * text.len() as f32, y1: y + 0.012 };
        TextSpan { rect, text: text.into(), style, font: String::new() }
    }

    #[test]
    fn builds_tables_with_empty_cells() {
        let mut spans = vec![span("Un título ancho que cruza la tabla entera", 0.1, 0.05)];
        for (i, (a, b, c)) in
            [("Item", "Cant", "Total"), ("Lapiz", "", "10.50"), ("Papel", "3", "1,200")].iter().enumerate()
        {
            let y = 0.1 + i as f32 * 0.02;
            spans.extend(
                [(a, 0.1), (b, 0.4), (c, 0.6)].iter().filter(|(t, _)| !t.is_empty()).map(|(t, x)| span(t, *x, y)),
            );
        }
        let blocks = blocks(spans);
        assert_eq!(blocks.len(), 2);
        let Block::Table { cells, .. } = &blocks[1] else { panic!("se esperaba una tabla: {blocks:?}") };
        assert_eq!(cells[1], ["Lapiz", "", "10.50"]);
        assert_eq!(cells[2], ["Papel", "3", "1,200"]);
    }

    #[test]
    fn joins_wrapped_lines() {
        let a = "Una línea larga que llega casi hasta el margen derecho de la hoja";
        let blocks =
            blocks(vec![span(a, 0.1, 0.1), span("y termina aquí.", 0.1, 0.116), span("Otro párrafo", 0.1, 0.2)]);
        assert_eq!(blocks.len(), 2);
        let Block::Paragraph { spans, .. } = &blocks[0] else { panic!("se esperaba un párrafo") };
        assert!(spans.iter().map(|s| s.text.as_str()).collect::<String>().contains("hoja y termina"));
        let two =
            super::blocks(vec![span("Director", 0.1, 0.1), span("Autoridad", 0.7, 0.1), span("Cargo", 0.1, 0.116)]);
        assert_eq!(two.len(), 2, "las columnas no se mezclan con la línea siguiente");
        assert!(matches!(&two[0], Block::Paragraph { tabs, .. } if tabs == &[0.7]));
    }

    #[test]
    fn keeps_codes_as_text() {
        assert_eq!(number("1,234.50"), Some(1234.5));
        assert_eq!(number("-7"), Some(-7.0));
        for text in ["01234567", "20440374248123", "12,34", "1.2.3", "", "12-10", "N/A"] {
            assert_eq!(number(text), None, "{text}");
        }
    }
}
