//! Colores de la interfaz, tomados de los temas White y Dark de Kuntur.

/// Color 0xRRGGBB.
pub type Color = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub is_dark: bool,
    /// Fondo detrás de las páginas.
    pub canvas: Color,
    /// Barras y paneles.
    pub surface: Color,
    /// Botones, tarjetas y elementos bajo el ratón.
    pub raised: Color,
    pub hover: Color,
    pub popover: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    /// Texto sobre el color de acento.
    pub on_accent: Color,
    pub ok: Color,
    pub warn: Color,
    pub error: Color,
}

pub const LIGHT: Theme = Theme {
    is_dark: false,
    canvas: 0xE9_EEF5,
    surface: 0xFF_FFFF,
    raised: 0xF3_F6FA,
    hover: 0xE8_EEF7,
    popover: 0xFF_FFFF,
    border: 0xDB_E2EC,
    text: 0x1C_2333,
    muted: 0x5F_6B84,
    accent: 0x25_63EB,
    on_accent: 0xFF_FFFF,
    ok: 0x15_803D,
    warn: 0xB4_5309,
    error: 0xD0_2020,
};

pub const DARK: Theme = Theme {
    is_dark: true,
    canvas: 0x0D_121D,
    surface: 0x14_1B29,
    raised: 0x1B_2436,
    hover: 0x25_3048,
    popover: 0x12_1A29,
    border: 0x23_2D42,
    text: 0xD5_DCEA,
    muted: 0x92_A0B8,
    accent: 0x7A_A2F7,
    on_accent: 0x0D_121D,
    ok: 0x9E_CE6A,
    warn: 0xE0_AF68,
    error: 0xF7_768E,
};

/// Color propio de cada familia de herramientas y de elementos: ayuda a encontrarlos de un vistazo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hue {
    Blue,
    Indigo,
    Violet,
    Green,
    Teal,
    Amber,
    Rose,
    Red,
    Cyan,
    Slate,
}

impl Theme {
    pub fn hue(&self, hue: Hue) -> Color {
        let (light, dark) = match hue {
            Hue::Blue => (0x25_63EB, 0x7A_A2F7),
            Hue::Indigo => (0x4F_46E5, 0x99_9EFF),
            Hue::Violet => (0x7C_3AED, 0xBB_9AF7),
            Hue::Green => (0x15_803D, 0x86_D67A),
            Hue::Teal => (0x0F_766E, 0x4F_D6BE),
            Hue::Amber => (0xB4_5309, 0xF0_B860),
            Hue::Rose => (0xDB_2777, 0xF7_8FB9),
            Hue::Red => (0xD0_2020, 0xF7_768E),
            Hue::Cyan => (0x03_69A1, 0x7D_CFFF),
            Hue::Slate => (0x47_5569, 0xA9_B4C8),
        };
        if self.is_dark { dark } else { light }
    }

    /// Fondo suave de una ficha de ese color sobre las barras.
    pub fn soft(&self, hue: Hue) -> Color {
        mix(self.surface, self.hue(hue), if self.is_dark { 44 } else { 28 })
    }
}

/// Mezcla `t` partes de 255 de `b` sobre `a`.
pub fn mix(a: Color, b: Color, t: u32) -> Color {
    let channel = |shift: u32| {
        let (x, y) = (a >> shift & 0xFF, b >> shift & 0xFF);
        ((x * (255 - t) + y * t) / 255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Color de Windows (0x00BBGGRR).
pub fn colorref(c: Color) -> u32 {
    (c & 0xFF) << 16 | (c & 0xFF00) | c >> 16 & 0xFF
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contraste WCAG entre dos colores.
    fn contrast(a: Color, b: Color) -> f64 {
        let luminance = |c: Color| {
            let f = |shift: u32| {
                let v = f64::from(c >> shift & 0xFF) / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
        };
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_is_readable() {
        for t in [LIGHT, DARK] {
            for back in [t.canvas, t.surface, t.raised, t.hover, t.popover] {
                assert!(contrast(t.text, back) >= 7.0, "texto {:06X}", back);
                assert!(contrast(t.muted, back) >= 4.5, "secundario {:06X}", back);
            }
            assert!(contrast(t.on_accent, t.accent) >= 4.5);
            for (name, color) in [("acento", t.accent), ("bien", t.ok), ("aviso", t.warn), ("error", t.error)] {
                for back in [t.surface, t.raised, t.popover] {
                    assert!(contrast(color, back) >= 4.5, "{name} {back:06X}: {:.2}", contrast(color, back));
                }
            }
        }
    }

    #[test]
    fn icons_stand_out_on_their_tile() {
        use Hue::*;
        for t in [LIGHT, DARK] {
            for hue in [Blue, Indigo, Violet, Green, Teal, Amber, Rose, Red, Cyan, Slate] {
                assert!(contrast(t.hue(hue), t.soft(hue)) >= 3.5, "{hue:?} {}", t.is_dark);
                assert!(contrast(t.on_accent, t.hue(hue)) >= 4.5, "{hue:?} {}", t.is_dark);
            }
        }
    }

    #[test]
    fn mixes_and_converts() {
        assert_eq!(mix(0x00_0000, 0xFF_8000, 255), 0xFF_8000);
        assert_eq!(colorref(0x12_3456), 0x56_3412);
    }
}
