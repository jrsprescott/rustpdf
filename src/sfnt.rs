//! Recorte de fuentes TrueType para incrustar solo las letras de uso común.

use std::collections::BTreeSet;

/// Letras del código 128 al 159 en la codificación de Windows; cero si no hay ninguna.
const HIGH: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0,
    0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

/// Fuente recortada, con las medidas en milésimas que pide un PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subset {
    pub data: Vec<u8>,
    /// Ancho de los códigos 32 a 255.
    pub widths: Vec<i64>,
    pub bounds: [i64; 4],
    pub ascent: i64,
    pub descent: i64,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn i16_at(data: &[u8], at: usize) -> Option<i64> {
    u16_at(data, at).map(|v| i64::from(v.cast_signed()))
}

fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?)).ok()
}

fn table<'f>(font: &'f [u8], tag: &[u8]) -> Option<&'f [u8]> {
    let count = usize::from(u16_at(font, 4)?);
    let record = (0..count).map(|i| 12 + i * 16).find(|&r| font.get(r..r + 4) == Some(tag))?;
    let (start, len) = (u32_at(font, record + 8)?, u32_at(font, record + 12)?);
    font.get(start..start.checked_add(len)?)
}

/// Dibujo que corresponde a una letra, según la tabla Unicode de Windows.
fn glyph(cmap: &[u8], letter: u16) -> Option<usize> {
    let count = usize::from(u16_at(cmap, 2)?);
    let is_windows = |r: &usize| u16_at(cmap, *r) == Some(3) && u16_at(cmap, r + 2) == Some(1);
    let map = cmap.get(u32_at(cmap, (0..count).map(|i| 4 + i * 8).find(is_windows)? + 4)?..)?;
    if u16_at(map, 0)? != 4 {
        return None;
    }
    let double = usize::from(u16_at(map, 6)?);
    let segment = (0..double / 2).find(|s| u16_at(map, 14 + s * 2).is_some_and(|end| end >= letter))?;
    let at = |part: usize| 16 + double * part + segment * 2;
    let (start, delta, offset) = (u16_at(map, at(1))?, u16_at(map, at(2))?, usize::from(u16_at(map, at(3))?));
    if letter < start {
        return Some(0);
    }
    if offset == 0 {
        return Some(usize::from(letter.wrapping_add(delta)));
    }
    let found = u16_at(map, at(3) + offset + usize::from(letter - start) * 2)?;
    Some(if found == 0 { 0 } else { usize::from(found.wrapping_add(delta)) })
}

/// Dibujos que forman parte de otro, como la tilde de una letra acentuada.
fn parts(outline: &[u8]) -> Option<Vec<usize>> {
    const WORDS: u16 = 1;
    const SCALE: u16 = 8;
    const MORE: u16 = 0x20;
    const TWO_SCALES: u16 = 0x40;
    const MATRIX: u16 = 0x80;
    let mut out = Vec::new();
    if outline.is_empty() || i16_at(outline, 0)? >= 0 {
        return Some(out);
    }
    let mut at = 10;
    loop {
        let flags = u16_at(outline, at)?;
        out.push(usize::from(u16_at(outline, at + 2)?));
        let has = |f: u16| flags & f != 0;
        at += if has(WORDS) { 8 } else { 6 };
        at += if has(SCALE) {
            2
        } else if has(TWO_SCALES) {
            4
        } else if has(MATRIX) {
            8
        } else {
            0
        };
        if !has(MORE) {
            return Some(out);
        }
    }
}

/// Deja los dibujos de las letras de Windows occidental y vacía los demás, sin cambiar su numeración.
/// `None` si la fuente no es TrueType o está dañada.
pub fn western(font: &[u8]) -> Option<Subset> {
    western_with(font, &[])
}

/// Como [`western`], pero conserva además las tablas pedidas, si están.
pub fn western_with(font: &[u8], kept: &[&[u8]]) -> Option<Subset> {
    let (head, hhea, hmtx, cmap) =
        (table(font, b"head")?, table(font, b"hhea")?, table(font, b"hmtx")?, table(font, b"cmap")?);
    let (glyf, loca, maxp) = (table(font, b"glyf")?, table(font, b"loca")?, table(font, b"maxp")?);
    let units = i64::from(u16_at(head, 18)?).max(1);
    let scaled = |v: i64| (v * 1000 + units / 2).div_euclid(units);
    let count = usize::from(u16_at(maxp, 4)?);
    let is_long = u16_at(head, 50)? != 0;
    let place = |g: usize| if is_long { u32_at(loca, g * 4) } else { u16_at(loca, g * 2).map(|v| usize::from(v) * 2) };
    let outline = |g: usize| glyf.get(place(g)?..place(g + 1)?);
    let metrics = usize::from(u16_at(hhea, 34)?).checked_sub(1)?;
    let mut used = BTreeSet::from([0]);
    let mut widths = Vec::with_capacity(224);
    for code in 32..=255u16 {
        let letter = if (128..160).contains(&code) { HIGH[usize::from(code) - 128] } else { code };
        let g = if letter == 0 { 0 } else { glyph(cmap, letter).unwrap_or(0) };
        used.insert(g);
        widths.push(scaled(i64::from(u16_at(hmtx, g.min(metrics) * 4)?)));
    }
    let mut pending: Vec<usize> = used.iter().copied().collect();
    while let Some(g) = pending.pop() {
        for part in parts(outline(g)?)? {
            if part < count && used.insert(part) {
                pending.push(part);
            }
        }
    }
    let (mut new_glyf, mut new_loca) = (Vec::new(), Vec::new());
    for g in 0..=count {
        new_loca.extend(u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
        if g < count && used.contains(&g) {
            new_glyf.extend(outline(g)?);
            new_glyf.resize(new_glyf.len().next_multiple_of(4), 0);
        }
    }
    let mut new_head = head.to_vec();
    new_head.get_mut(8..12)?.fill(0);
    new_head.get_mut(50..52)?.copy_from_slice(&1u16.to_be_bytes());
    let mut tables: Vec<(&[u8], Vec<u8>)> = vec![(b"glyf", new_glyf), (b"head", new_head), (b"loca", new_loca)];
    let needed = [&b"cmap"[..], b"cvt ", b"fpgm", b"hhea", b"hmtx", b"maxp", b"prep"];
    for &tag in needed.iter().chain(kept) {
        tables.extend(table(font, tag).map(|t| (tag, t.to_vec())));
    }
    tables.sort_by_key(|t| t.0);
    let bounds = [36, 38, 40, 42].map(|at| i16_at(head, at).map(scaled));
    Some(Subset {
        data: assemble(&tables)?,
        widths,
        bounds: [bounds[0]?, bounds[1]?, bounds[2]?, bounds[3]?],
        ascent: scaled(i16_at(hhea, 4)?),
        descent: scaled(i16_at(hhea, 6)?),
    })
}

/// Lo que una fuente dice de sí misma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traits {
    pub is_bold: bool,
    pub is_italic: bool,
    /// Su fabricante no permite incrustarla en documentos.
    pub is_restricted: bool,
}

pub fn traits(font: &[u8]) -> Option<Traits> {
    const RESTRICTED: u16 = 2;
    let style = u16_at(table(font, b"head")?, 44)?;
    // Los permisos son excluyentes: basta mirar los cuatro bits bajos.
    let rights = table(font, b"OS/2").and_then(|t| u16_at(t, 8)).unwrap_or(0) & 0xF;
    Some(Traits { is_bold: style & 1 != 0, is_italic: style & 2 != 0, is_restricted: rights == RESTRICTED })
}

/// Nombres de las tablas de una fuente, sin mirar su contenido.
pub fn tags(font: &[u8]) -> Option<Vec<[u8; 4]>> {
    let count = usize::from(u16_at(font, 4)?);
    (0..count).map(|i| font.get(12 + i * 16..16 + i * 16)?.try_into().ok()).collect()
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0, |sum, c| {
        let mut word = [0; 4];
        word[..c.len()].copy_from_slice(c);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// Une las tablas, ya ordenadas por nombre, en una fuente completa.
pub fn assemble(tables: &[(&[u8], Vec<u8>)]) -> Option<Vec<u8>> {
    /// Valor que debe dar la suma de toda la fuente.
    const TOTAL: u32 = 0xB1B0_AFBA;
    let count = u16::try_from(tables.len()).ok()?;
    let power = count.checked_ilog2()?;
    let range = (1u16 << power) * 16;
    let mut out = vec![0, 1, 0, 0];
    for v in [count, range, u16::try_from(power).ok()?, count * 16 - range] {
        out.extend(v.to_be_bytes());
    }
    let mut at = 12 + tables.len() * 16;
    let mut head = 0;
    for (tag, data) in tables {
        out.extend(*tag);
        for v in [checksum(data), u32::try_from(at).ok()?, u32::try_from(data.len()).ok()?] {
            out.extend(v.to_be_bytes());
        }
        if *tag == b"head" {
            head = at;
        }
        at += data.len().next_multiple_of(4);
    }
    for (_, data) in tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    let adjust = TOTAL.wrapping_sub(checksum(&out)).to_be_bytes();
    out.get_mut(head + 8..head + 12)?.copy_from_slice(&adjust);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_western_letters_and_their_widths() {
        let font = crate::fonts::installed("Arial", false, false).expect("Windows trae Arial");
        let subset = western(&font).expect("se recorta");
        assert!(subset.data.len() < font.len() / 4, "{} de {}", subset.data.len(), font.len());
        // Medidas publicadas de Helvetica, que Arial comparte: espacio, A, a, ñ.
        let width = |code: usize| subset.widths[code - 32];
        assert_eq!([width(32), width(65), width(97), width(0xF1)], [278, 667, 556, 556]);
        assert_eq!(checksum(&subset.data), 0xB1B0_AFBA);
        assert!(western(&font[..font.len() / 2]).is_none() && western(b"nada").is_none());
    }
}
