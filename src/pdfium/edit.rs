//! Cambios sobre el documento: anotaciones, texto, imágenes y páginas.
//!
//! Lo que el usuario añade (texto, imágenes, firmas, dibujos) se guarda como anotación estándar, así que
//! puede moverse o borrarse después y no altera el contenido original de la página.

use std::collections::HashSet;
use std::ffi::{CStr, CString, c_int, c_ulong, c_void};
use std::io::Write;
use std::ptr;
use std::rc::Rc;

use super::{BITMAP_BGRX, Document, FileAccess, FileWrite, Handle, Library, NORMAL_SPAN, PdfError, RectF, write_block};
use crate::measure::{Scale, UNITS};
use crate::seals::{self, Seal};
use crate::text::Rect;
use crate::wide;

const BITMAP_BGR: c_int = 2;
const BITMAP_BGRA: c_int = 4;
const ANNOT_TEXT: c_int = 1;
const ANNOT_LINK: c_int = 2;
const ANNOT_SQUARE: c_int = 5;
const ANNOT_CIRCLE: c_int = 6;
const ANNOT_HIGHLIGHT: c_int = 9;
const ANNOT_UNDERLINE: c_int = 10;
const ANNOT_SQUIGGLY: c_int = 11;
const ANNOT_STRIKEOUT: c_int = 12;
const ANNOT_STAMP: c_int = 13;
const ANNOT_INK: c_int = 15;
const ANNOT_POPUP: c_int = 16;
const ANNOT_WIDGET: c_int = 20;
const FLAG_PRINT: c_int = 4;
const OBJECT_TEXT: c_int = 1;
const OBJECT_PATH: c_int = 2;
const OBJECT_IMAGE: c_int = 3;
const OBJECT_FORM: c_int = 5;
const FONT_TRUETYPE: c_int = 2;
const INVISIBLE_TEXT: c_int = 3;
const SAVE_FULL: u32 = 2;
const SAVE_UNLOCKED: u32 = 3;
/// Lado de una nota adhesiva, en puntos.
const NOTE_SIZE: f64 = 22.0;
/// Dónde se anota con qué se escribió un texto o qué es un sello, para poder volver a editarlo.
const MARKER: &CStr = c"RustPDF";
const MEASURE: &str = "medida";
/// Letra de una medida si no se elige otra, en puntos.
pub const MEASURE_SIZE: f32 = 10.0;
/// Tipo de una anotación que es solo una imagen.
pub const IMAGE: &str = "Imagen";
/// Interlineado respecto al tamaño de letra.
pub const LINE_SPACING: f64 = 1.2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Markup {
    Highlight,
    Underline,
    Squiggly,
    StrikeOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Rectangle,
    Ellipse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Sans,
    Serif,
    Mono,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
    pub size: f32,
    pub color: Rgb,
}

/// Alineación de un texto dentro de su cuadro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Flush {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

impl Flush {
    pub const ALL: [Self; 4] = [Self::Left, Self::Center, Self::Right, Self::Justify];
}

/// Formato de los párrafos de un texto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flow {
    pub underline: bool,
    pub strike: bool,
    pub flush: Flush,
    /// Interlineado: 1 es el sencillo.
    pub spacing: f32,
    /// Ancho del cuadro, en puntos. Sin él, cada línea ocupa lo que mide.
    pub width: Option<f32>,
}

impl Default for Flow {
    fn default() -> Self {
        Self { underline: false, strike: false, flush: Flush::Left, spacing: 1.0, width: None }
    }
}

impl Flow {
    fn marker(&self) -> String {
        let (underline, strike) = (u8::from(self.underline), u8::from(self.strike));
        let width = self.width.unwrap_or(0.0);
        format!("{underline},{strike},{},{},{width:.2}", self.flush as u8, self.spacing)
    }

    fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.split(',').collect();
        let [underline, strike, flush, spacing, width] = parts[..] else { return None };
        Some(Self {
            underline: underline == "1",
            strike: strike == "1",
            flush: Flush::ALL.into_iter().find(|f| (*f as u8).to_string() == flush)?,
            spacing: spacing.parse().ok().filter(|s| (0.5..=5.0).contains(s))?,
            width: width.parse().ok().filter(|w| (1.0..=20_000.0).contains(w)),
        })
    }
}

/// Texto escrito por la persona, con la fuente que eligió.
#[derive(Debug, Clone, PartialEq)]
pub struct Typed {
    /// Esquina superior izquierda, de 0 a 1.
    pub at: (f32, f32),
    /// Párrafos: cada uno se reparte en los renglones que hagan falta.
    pub lines: Vec<String>,
    pub style: TextStyle,
    /// Familia instalada en Windows.
    pub font: String,
    pub flow: Flow,
}

impl Typed {
    /// Datos para volver a editarlo. `origin` va de la esquina del recuadro al texto, y `height` es su alto, en puntos.
    fn marker(&self, origin: (f64, f64), height: f64) -> String {
        let TextStyle { bold, italic, size, color: Rgb(r, g, b), .. } = self.style;
        let (bold, italic) = (u8::from(bold), u8::from(italic));
        let (x, y) = origin;
        let (name, flow) = match self.flow {
            // Así lo leen también las versiones que no conocen este formato.
            flow if flow == Flow::default() => ("texto", String::new()),
            flow => ("párrafo", flow.marker() + ";"),
        };
        format!("{name};{bold};{italic};{size};{r:02x}{g:02x}{b:02x};{x:.2};{y:.2};{height:.2};{flow}{}", self.font)
    }

    /// Interpreta lo guardado para un recuadro y una página de ese tamaño. `None` si no es un texto o está dañado.
    fn parse(marker: &str, contents: &str, rect: Rect, (w, h): (f64, f64)) -> Option<Self> {
        let parts: Vec<&str> = marker.splitn(9, ';').collect();
        let [name @ ("texto" | "párrafo"), bold, italic, size, color, x, y, height, font] = parts[..] else {
            return None;
        };
        let (flow, font) = match font.split_once(';').filter(|_| name == "párrafo") {
            Some((flow, font)) => (Flow::parse(flow)?, font),
            None => (Flow::default(), font),
        };
        let number = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite());
        let [size, x, y, height] = [number(size)?, number(x)?, number(y)?, number(height)?];
        let color = u32::from_str_radix(color, 16).ok()?;
        let [_, r, g, b] = color.to_be_bytes();
        // Si se cambió el tamaño del recuadro, la letra creció con él.
        let scale = f64::from(rect.y1 - rect.y0) * h / height.max(0.1);
        let size = size * scale;
        if !(0.5..=2000.0).contains(&size) || font.is_empty() {
            return None;
        }
        Some(Self {
            at: (rect.x0 + (x * scale / w) as f32, rect.y0 + (y * scale / h) as f32),
            lines: contents.lines().map(str::to_owned).collect(),
            style: TextStyle {
                family: Family::Sans,
                bold: bold == "1",
                italic: italic == "1",
                size: ((size * 10.0).round() / 10.0) as f32,
                color: Rgb(r, g, b),
            },
            font: font.to_owned(),
            flow: Flow { width: flow.width.map(|w| (w * scale as f32 * 100.0).round() / 100.0), ..flow },
        })
    }
}

/// Imagen lista para insertar.
#[derive(Clone, PartialEq)]
pub enum Image {
    /// Archivo JPEG completo: se incrusta sin volver a comprimir.
    Jpeg { data: Vec<u8>, width: u32, height: u32 },
    /// Píxeles BGRA de arriba abajo.
    Pixels { data: Vec<u8>, width: u32, height: u32 },
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (w, h) = self.size();
        write!(f, "Image({w}x{h})")
    }
}

impl Image {
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Jpeg { width, height, .. } | Self::Pixels { width, height, .. } => (*width, *height),
        }
    }
}

/// Elemento de una página que se puede seleccionar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Annot(usize),
    Object(usize),
}

/// Esquina o borde donde va el folio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    #[default]
    TopRight,
    TopCenter,
    BottomLeft,
    TopLeft,
    BottomRight,
    BottomCenter,
}

impl Place {
    fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopCenter | Self::TopRight)
    }

    /// Dónde empieza un texto de ese ancho en una página de `paper` puntos de ancho.
    fn left(self, paper: f64, width: f64) -> f64 {
        const MARGIN: f64 = 24.0;
        match self {
            Self::TopLeft | Self::BottomLeft => MARGIN,
            Self::TopRight | Self::BottomRight => paper - MARGIN - width,
            Self::TopCenter | Self::BottomCenter => (paper - width) / 2.0,
        }
    }
}

/// Encabezado y pie de todas las páginas. Admite `{pagina}`, `{paginas}` y `{fecha}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Band {
    pub header: String,
    pub footer: String,
    pub align: Align,
    /// La carátula queda como está.
    pub skips_first: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Con qué se escriben los números.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Numerals {
    #[default]
    Digits,
    Letters,
    Capitals,
    SmallRoman,
    Roman,
}

impl Numerals {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::Digits, "1, 2, 3…"),
        (Self::Letters, "a, b, c…"),
        (Self::Capitals, "A, B, C…"),
        (Self::SmallRoman, "i, ii, iii…"),
        (Self::Roman, "I, II, III…"),
    ];

    /// Las cifras se completan con ceros hasta `digits`.
    pub fn write(self, n: u32, digits: usize) -> String {
        match self {
            Self::Digits => format!("{n:0digits$}"),
            Self::Letters => crate::phrase::letters(n),
            Self::Capitals => crate::phrase::letters(n).to_uppercase(),
            Self::SmallRoman => crate::phrase::roman(n).to_lowercase(),
            Self::Roman => crate::phrase::roman(n),
        }
    }
}

/// Lo que acompaña al número.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Around {
    #[default]
    Nothing,
    Dashes,
    /// `3 / 10`
    Slash,
    /// `3 de 10`
    Total,
    /// `Página 3`
    Page,
    /// `Página 3 de 10`
    PageTotal,
}

impl Around {
    pub const ALL: [(Self, &'static str); 6] = [
        (Self::Nothing, "1"),
        (Self::Dashes, "- 1 -"),
        (Self::Slash, "1 / 9"),
        (Self::Total, "1 de 9"),
        (Self::Page, "Página 1"),
        (Self::PageTotal, "Página 1 de 9"),
    ];

    fn write(self, number: &str, total: &str) -> String {
        let text = match self {
            Self::Nothing => return number.to_owned(),
            Self::Dashes => return format!("- {number} -"),
            Self::Slash => return format!("{number} / {total}"),
            Self::Total => format!("{number} de {total}"),
            Self::Page => format!("Página {number}"),
            Self::PageTotal => {
                crate::i18n::tr("Página {pagina} de {paginas}").replace("{pagina}", number).replace("{paginas}", total)
            }
        };
        crate::i18n::tr(&text).into_owned()
    }
}

/// Números de página.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Numbers {
    pub numerals: Numerals,
    pub around: Around,
    pub place: Place,
    pub first: u32,
    /// Letra, en puntos.
    pub size: u8,
    /// La carátula cuenta, pero queda sin número.
    pub skips_first: bool,
}

impl Default for Numbers {
    fn default() -> Self {
        let (numerals, around, place) = (Numerals::Digits, Around::Slash, Place::BottomCenter);
        Self { numerals, around, place, first: 1, size: 9, skips_first: false }
    }
}

/// Numeración de expedientes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folio {
    /// Texto anterior al número, como «Folio ».
    pub prefix: String,
    pub first: u32,
    /// Cifras mínimas: se completa con ceros.
    pub digits: usize,
    pub place: Place,
    /// La última página lleva el primer número, como en los expedientes que crecen por delante.
    pub descending: bool,
    /// Añade debajo el número en letras.
    pub in_words: bool,
    pub numerals: Numerals,
    pub around: Around,
    /// Letra, en puntos.
    pub size: u8,
}

impl Default for Folio {
    fn default() -> Self {
        Self {
            prefix: String::new(),
            first: 1,
            digits: 6,
            place: Place::TopRight,
            descending: false,
            in_words: false,
            numerals: Numerals::Digits,
            around: Around::Nothing,
            size: 12,
        }
    }
}

impl Folio {
    /// Interpreta el primer folio, como `000125` o `Folio 12`.
    pub fn parse(first: &str) -> Option<(String, u32, usize)> {
        let first = first.trim();
        let digits = first.bytes().rev().take_while(u8::is_ascii_digit).count();
        let (prefix, number) = first.split_at(first.len() - digits);
        Some((prefix.to_owned(), number.parse().ok()?, digits))
    }

    /// Líneas del folio de una página.
    fn lines(&self, page: usize, total: usize) -> Vec<String> {
        let offset = if self.descending { total - 1 - page } else { page };
        let n = self.first.saturating_add(u32::try_from(offset).unwrap_or(u32::MAX));
        let last = self.first.saturating_add(u32::try_from(total - 1).unwrap_or(u32::MAX));
        let [number, last] = [n, last].map(|n| self.numerals.write(n, self.digits));
        let mut lines = vec![self.around.write(&format!("{}{number}", self.prefix), &last)];
        if self.in_words {
            lines.push(crate::text::in_words(n));
        }
        lines
    }
}

/// Los puntos y rectángulos van en coordenadas 0..1 de la página tal como se ve.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Markup {
        page: usize,
        kind: Markup,
        rects: Vec<Rect>,
        color: Rgb,
    },
    Ink {
        page: usize,
        strokes: Vec<Vec<(f32, f32)>>,
        drawn: Drawn,
    },
    Shape {
        page: usize,
        kind: Shape,
        rect: Rect,
        drawn: Drawn,
    },
    Note {
        page: usize,
        at: (f32, f32),
        text: String,
        color: Rgb,
    },
    Text {
        page: usize,
        at: (f32, f32),
        lines: Vec<String>,
        style: TextStyle,
        frame: Option<Rect>,
    },
    /// Texto con la fuente elegida, que después se puede volver a editar.
    Typed {
        page: usize,
        typed: Typed,
        /// Dibuja alrededor un recuadro que abarca al menos esa zona.
        frame: Option<Rect>,
    },
    /// Cambia el color o el grosor de una figura, un dibujo o una marca.
    Restyle {
        page: usize,
        annot: usize,
        drawn: Drawn,
    },
    Image {
        page: usize,
        rect: Rect,
        image: Image,
    },
    /// Sello centrado en un punto, en una o en varias páginas.
    Seal {
        pages: Vec<usize>,
        at: (f32, f32),
        seal: Seal,
    },
    Move {
        page: usize,
        target: Target,
        rect: Rect,
    },
    Delete {
        page: usize,
        target: Target,
    },
    SetNote {
        page: usize,
        annot: usize,
        text: String,
    },
    /// Pone un texto, ya repartido en renglones, en el sitio de otro.
    Rewrite {
        page: usize,
        new: Box<Written>,
    },
    ReplaceLine {
        page: usize,
        first: usize,
        last: usize,
        text: String,
        font: Option<Vec<u8>>,
        /// Aspecto nuevo; `None` conserva el que tenía.
        style: Option<TextStyle>,
    },
    InsertBlank {
        at: usize,
    },
    InsertPdf {
        at: usize,
        data: Vec<u8>,
    },
    DeletePages(Vec<usize>),
    RotatePages(Vec<usize>),
    /// Lleva unas páginas, en orden, a otro sitio: `to` es donde queda la primera.
    MovePages {
        pages: Vec<usize>,
        to: usize,
    },
    Watermark {
        text: String,
        color: Rgb,
        opacity: u8,
    },
    /// Medida dibujada, con su resultado escrito al lado.
    Measure {
        page: usize,
        measured: Measured,
        /// La que sustituye, si se está cambiando una.
        replaces: Option<usize>,
    },
    NumberPages(Numbers),
    Band(Band),
    Folio(Folio),
    Flatten,
}

impl Edit {
    /// Página afectada, o `None` si cambia todo el documento.
    pub fn page(&self) -> Option<usize> {
        match self {
            Self::Markup { page, .. }
            | Self::Ink { page, .. }
            | Self::Shape { page, .. }
            | Self::Note { page, .. }
            | Self::Text { page, .. }
            | Self::Typed { page, .. }
            | Self::Restyle { page, .. }
            | Self::Image { page, .. }
            | Self::Move { page, .. }
            | Self::Delete { page, .. }
            | Self::SetNote { page, .. }
            | Self::Measure { page, .. }
            | Self::ReplaceLine { page, .. }
            | Self::Rewrite { page, .. } => Some(*page),
            Self::Seal { pages, .. } if pages.len() == 1 => pages.first().copied(),
            _ => None,
        }
    }
}

/// Cómo se traza una línea.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dash {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

/// Aspecto de lo que se dibuja sobre la página.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    pub color: Rgb,
    pub width: f32,
    pub dash: Dash,
    /// De 0 a 100.
    pub opacity: u8,
    /// Color de dentro, en las figuras cerradas.
    pub fill: Option<Rgb>,
}

impl Drawn {
    pub fn plain(color: Rgb, width: f32) -> Self {
        Self { color, width, dash: Dash::Solid, opacity: 100, fill: None }
    }

    fn alpha(&self) -> u8 {
        (u32::from(self.opacity.min(100)) * 255 / 100) as u8
    }

    fn marker(&self) -> String {
        let hex = |c: Rgb| format!("{:02x}{:02x}{:02x}", c.0, c.1, c.2);
        let fill = self.fill.map_or("-".to_owned(), hex);
        format!("trazo|{}|{}|{}|{}|{fill}", hex(self.color), self.width, self.dash as u8, self.opacity)
    }

    fn parse(marker: &str) -> Option<Self> {
        let parts: Vec<&str> = marker.split('|').collect();
        let ["trazo", color, width, dash, opacity, fill, ..] = parts[..] else { return None };
        let hex = |t: &str| {
            let n = u32::from_str_radix(t, 16).ok().filter(|_| t.len() == 6)?;
            Some(Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
        };
        Some(Self {
            color: hex(color)?,
            width: width.parse().ok().filter(|w| (0.0..=100.0).contains(w))?,
            dash: [Dash::Solid, Dash::Dashed, Dash::Dotted].into_iter().find(|d| (*d as u8).to_string() == dash)?,
            opacity: opacity.parse().ok().filter(|o| *o <= 100)?,
            fill: hex(fill),
        })
    }
}

/// Remate de los extremos de una medida.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ends {
    #[default]
    Arrows,
    Ticks,
    Dots,
    Plain,
}

/// Distancia o área medida, con lo que hace falta para volver a editarla.
#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    pub points: Vec<(f32, f32)>,
    pub is_area: bool,
    pub label: String,
    pub ends: Ends,
    pub scale: Scale,
    pub drawn: Drawn,
    /// Letra del valor, en puntos.
    pub size: f32,
    /// En un área, si el valor va encima de la figura en vez de debajo.
    pub is_above: bool,
}

impl Measured {
    fn marker(&self) -> String {
        let kind = if self.is_area { "area" } else { "distancia" };
        let Scale { ratio, unit } = self.scale;
        // Lo más nuevo va antes: las versiones que no lo conocen leen los últimos datos.
        let above = u8::from(self.is_above);
        format!("{}|{above}|{}|{kind}|{}|{ratio}|{unit}", self.drawn.marker(), self.size, self.ends as u8)
    }

    fn parse(marker: &str, label: &str, points: Vec<(f32, f32)>) -> Option<Self> {
        let parts: Vec<&str> = marker.split('|').collect();
        let [.., size, kind @ ("area" | "distancia"), ends, ratio, unit] = parts[..] else { return None };
        let size = size.parse().ok().filter(|_| parts.len() > 10);
        let all = [Ends::Arrows, Ends::Ticks, Ends::Dots, Ends::Plain];
        Some(Self {
            is_area: kind == "area",
            label: label.to_owned(),
            ends: all.into_iter().find(|e| (*e as u8).to_string() == ends)?,
            scale: Scale {
                ratio: ratio.parse().ok().filter(|r: &f64| r.is_finite() && *r > 0.0)?,
                unit: unit.parse().ok().filter(|u| *u < UNITS.len())?,
            },
            drawn: Drawn::parse(marker)?,
            is_above: parts.len() > 11 && parts[parts.len() - 6] == "1",
            size: size.filter(|s| (1.0..=500.0).contains(s)).unwrap_or(MEASURE_SIZE),
            points: (points.len() >= 2).then_some(points)?,
        })
    }
}

/// Anotación visible de una página.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotInfo {
    pub index: usize,
    pub rect: Rect,
    pub is_note: bool,
    /// Qué es, para la lista de comentarios.
    pub kind: &'static str,
    /// Resaltados y similares siguen al texto y no se mueven.
    pub movable: bool,
    pub contents: String,
    /// Si es un texto escrito encima, con qué letra; se puede volver a editar.
    pub typed: Option<Box<Typed>>,
    /// Aspecto del trazo, si se dibujó con este programa.
    pub drawn: Option<Drawn>,
    pub measured: Option<Box<Measured>>,
}

/// Renglón de un texto, con lo que mide en puntos.
struct Row {
    text: String,
    indent: f64,
    width: f64,
    /// Acaba un párrafo.
    is_last: bool,
}

/// Reparte los párrafos en renglones de ese ancho. En una lista, los renglones que siguen se alinean con el texto.
fn rows(
    lines: &[String],
    limit: Option<f64>,
    measure: &dyn Fn(&str) -> Result<f64, PdfError>,
) -> Result<Vec<Row>, PdfError> {
    let mut out = Vec::new();
    for line in lines {
        let Some(limit) = limit else {
            out.push(Row { text: line.clone(), indent: 0.0, width: measure(line)?, is_last: true });
            continue;
        };
        let hang = match crate::phrase::ListMark::read(line) {
            Some((_, _, used)) => measure(&format!("{}n", &line[..used]))? - measure("n")?,
            None => 0.0,
        };
        let (mut row, mut indent) = (String::new(), 0.0);
        let mut end = |row: &mut String, indent: &mut f64, is_last| -> Result<(), PdfError> {
            let text = std::mem::take(row).trim_end().to_owned();
            out.push(Row { width: measure(&text)?, text, indent: *indent, is_last });
            *indent = hang;
            Ok(())
        };
        for (n, word) in line.split(' ').enumerate() {
            let longer = if n == 0 || row.is_empty() { word.to_owned() } else { format!("{row} {word}") };
            if row.trim().is_empty() || indent + measure(&longer)? <= limit {
                row = longer;
            } else {
                end(&mut row, &mut indent, false)?;
                word.clone_into(&mut row);
            }
            // Una palabra más ancha que el cuadro se corta donde haga falta.
            while row.chars().count() > 1 && indent + measure(&row)? > limit {
                let mut cut = row.len();
                while let Some((at, _)) = row[..cut].char_indices().next_back().filter(|(at, _)| *at > 0) {
                    cut = at;
                    if indent + measure(&row[..cut])? <= limit {
                        break;
                    }
                }
                let rest = row.split_off(cut);
                end(&mut row, &mut indent, false)?;
                row = rest;
            }
        }
        end(&mut row, &mut indent, true)?;
    }
    Ok(out)
}

/// Letras que las fuentes estándar de PDF saben escribir.
fn is_western(text: &str) -> bool {
    text.chars().all(|c| matches!(c, ' '..='~' | '\u{A0}'..='\u{FF}') || "€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ".contains(c))
}

/// Línea de texto existente que se va a editar.
#[derive(Debug, Clone, PartialEq)]
pub struct LineInfo {
    pub page: usize,
    pub first: usize,
    pub last: usize,
    pub rect: Rect,
    pub text: String,
    pub style: TextStyle,
    /// Nombre de la fuente original, sin el prefijo de subconjunto.
    pub font: String,
    /// La fuente incrustada solo trae los caracteres usados: puede faltar alguno al escribir.
    pub known: HashSet<char>,
}

/// Tramo de texto con su aspecto, para convertir a otros formatos.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSpan {
    pub rect: Rect,
    pub text: String,
    pub style: TextStyle,
    pub font: String,
}

/// Texto que ocupa el sitio de otro, ya repartido en renglones.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    /// Zona del texto original, que se quita.
    pub area: Rect,
    /// Dónde empieza cada renglón, de 0 a 1, y lo que dice.
    pub lines: Vec<(f32, String)>,
    /// Distancia entre renglones, en puntos.
    pub leading: f32,
    pub style: TextStyle,
    /// Fuente que se incrusta; si falta, una de las que trae todo lector.
    pub face: Option<Vec<u8>>,
}

/// Palabra reconocida por el OCR.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrWord {
    pub rect: Rect,
    pub text: String,
}

fn failed(what: &str) -> PdfError {
    PdfError::Edit(what.to_owned())
}

fn annot_name(kind: c_int) -> &'static str {
    match kind {
        ANNOT_TEXT => "Nota",
        ANNOT_SQUARE => "Rectángulo",
        ANNOT_CIRCLE => "Elipse",
        ANNOT_INK => "Dibujo",
        ANNOT_STAMP => "Texto o imagen",
        ANNOT_HIGHLIGHT => "Resaltado",
        ANNOT_UNDERLINE => "Subrayado",
        ANNOT_SQUIGGLY => "Ondulado",
        ANNOT_STRIKEOUT => "Tachado",
        _ => "Comentario",
    }
}

fn number(n: usize) -> Result<c_int, PdfError> {
    c_int::try_from(n).map_err(|_| PdfError::Page(n))
}

/// Relación entre la página tal como se ve y sus coordenadas internas.
#[derive(Clone, Copy)]
struct Frame {
    origin: (f64, f64),
    /// Vectores de un punto (1/72") hacia la derecha y hacia abajo, en coordenadas internas.
    right: (f64, f64),
    down: (f64, f64),
    /// Tamaño visible en puntos.
    size: (f64, f64),
}

impl Frame {
    fn at(&self, x: f64, y: f64) -> (f64, f64) {
        (self.origin.0 + self.right.0 * x + self.down.0 * y, self.origin.1 + self.right.1 * x + self.down.1 * y)
    }

    /// Punto 0..1 a coordenadas internas.
    fn point(&self, p: (f32, f32)) -> [f32; 2] {
        let (x, y) = self.at(f64::from(p.0) * self.size.0, f64::from(p.1) * self.size.1);
        [x as f32, y as f32]
    }

    fn rect(&self, r: Rect) -> RectF {
        let ([ax, ay], [bx, by]) = (self.point((r.x0, r.y0)), self.point((r.x1, r.y1)));
        RectF { left: ax.min(bx), right: ax.max(bx), top: ay.max(by), bottom: ay.min(by) }
    }

    /// Matriz que coloca el cuadrado unidad (o una línea de texto) derecho y con la escala dada.
    fn upright(&self, x: f64, y: f64, w: f64, h: f64) -> [f64; 6] {
        let (e, f) = self.at(x, y);
        [self.right.0 * w, self.right.1 * w, -self.down.0 * h, -self.down.1 * h, e, f]
    }
}

fn is_valid(r: &RectF) -> bool {
    r.right - r.left > 0.01 && r.top - r.bottom > 0.01
}

/// Transformación que lleva el rectángulo `a` al `b`.
fn mapping(a: &RectF, b: &RectF) -> [f64; 6] {
    let (sx, sy) = ((b.right - b.left) / (a.right - a.left), (b.top - b.bottom) / (a.top - a.bottom));
    let (sx, sy) = (f64::from(sx), f64::from(sy));
    [sx, 0.0, 0.0, sy, f64::from(b.left) - f64::from(a.left) * sx, f64::from(b.bottom) - f64::from(a.bottom) * sy]
}

/// Página abierta solo mientras dura un cambio.
struct OpenPage<'doc> {
    doc: &'doc Document,
    handle: Handle,
}

impl Drop for OpenPage<'_> {
    fn drop(&mut self) {
        // SAFETY: la página se abrió en `Document::edit_page` y no se usa después.
        unsafe { (self.doc.0.api.close_page)(self.handle) };
    }
}

struct Annot<'page> {
    page: &'page OpenPage<'page>,
    handle: Handle,
}

impl Drop for Annot<'_> {
    fn drop(&mut self) {
        // SAFETY: anotación abierta por este mismo tipo.
        unsafe { (self.page.doc.0.api.annot_close)(self.handle) };
    }
}

struct Font<'doc> {
    doc: &'doc Document,
    handle: Handle,
}

impl Drop for Font<'_> {
    fn drop(&mut self) {
        // SAFETY: fuente cargada por `Document::load_font`; los objetos creados conservan su referencia.
        unsafe { (self.doc.0.api.font_close)(self.handle) };
    }
}

impl Library {
    /// Crea un documento con una imagen por página.
    pub fn images_to_pdf(&self, images: impl IntoIterator<Item = Image>) -> Result<Document, PdfError> {
        /// Tamaño A4 en puntos; las imágenes se ajustan a él sin ampliarse más de la cuenta.
        const A4: (f64, f64) = (595.28, 841.89);
        let doc = self.create()?;
        for (i, image) in images.into_iter().enumerate() {
            let (w, h) = (f64::from(image.size().0.max(1)), f64::from(image.size().1.max(1)));
            let paper = if w > h { (A4.1, A4.0) } else { A4 };
            let scale = (paper.0 / w).min(paper.1 / h);
            doc.add_image_page(i, (w * scale, h * scale), &image)?;
        }
        Ok(doc)
    }
}

impl Document {
    /// Suelta la página en uso para que el próximo dibujo relea sus cambios.
    pub fn forget_page(&self) {
        for (_, page) in [self.0.last_page.take(), self.0.form_page.take()].into_iter().flatten() {
            self.0.close_page(page);
        }
    }

    fn edit_page(&self, index: usize) -> Result<OpenPage<'_>, PdfError> {
        self.forget_page();
        // SAFETY: documento abierto; PDFium valida el índice.
        let handle = unsafe { (self.0.api.load_page)(self.0.handle, number(index)?) };
        if handle.is_null() { Err(PdfError::Page(index)) } else { Ok(OpenPage { doc: self, handle }) }
    }

    pub fn page_count(&self) -> usize {
        // SAFETY: documento abierto.
        usize::try_from(unsafe { (self.0.api.page_count)(self.0.handle) }).unwrap_or(0)
    }

    pub fn new_page(&self, at: usize, (w, h): (f64, f64)) -> Result<(), PdfError> {
        self.forget_page();
        // SAFETY: documento abierto; la página creada se cierra enseguida.
        unsafe {
            let page = (self.0.api.page_new)(self.0.handle, number(at)?, w, h);
            if page.is_null() {
                return Err(failed("No se pudo crear la página."));
            }
            (self.0.api.page_generate)(page);
            (self.0.api.close_page)(page);
        }
        Ok(())
    }

    /// Inserta una página ocupada por una imagen.
    pub fn add_image_page(&self, at: usize, size: (f64, f64), image: &Image) -> Result<(), PdfError> {
        self.new_page(at, size)?;
        let page = self.edit_page(at)?;
        let object = page.image(image)?;
        page.place(object, page.frame()?.upright(0.0, size.1, size.0, size.1))?;
        page.generate()
    }

    /// Escribe una copia completa del documento.
    pub fn save(&self, out: &mut dyn Write) -> Result<(), PdfError> {
        self.write(out, SAVE_FULL)
    }

    /// Copia sin contraseña.
    pub fn to_bytes_unlocked(&self) -> Result<Vec<u8>, PdfError> {
        let mut bytes = Vec::new();
        self.write(&mut bytes, SAVE_UNLOCKED)?;
        Ok(bytes)
    }

    fn write(&self, out: &mut dyn Write, flags: u32) -> Result<(), PdfError> {
        // La página del formulario sigue abierta: cerrarla quitaría el campo activo a media palabra.
        if let Some((_, page)) = self.0.last_page.take() {
            self.0.close_page(page);
        }
        // SAFETY: solo se borra la duración del préstamo; `sink` no sobrevive a esta función.
        let out = unsafe { std::mem::transmute::<*mut (dyn Write + '_), *mut (dyn Write + 'static)>(out) };
        let mut sink = FileWrite { version: 1, write: write_block, out, error: None };
        // SAFETY: documento abierto y `sink` vivo durante la llamada.
        let ok = unsafe { (self.0.api.save_copy)(self.0.handle, &mut sink, flags) } != 0;
        match sink.error {
            Some(e) => Err(PdfError::Edit(format!("No se pudo guardar: {e}"))),
            None if ok => Ok(()),
            None => Err(failed("No se pudo guardar el documento.")),
        }
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, PdfError> {
        let mut bytes = Vec::new();
        self.save(&mut bytes)?;
        Ok(bytes)
    }

    /// Añade páginas de otro documento; `None` las copia todas.
    pub fn import(&self, source: &Document, pages: Option<&[usize]>, at: usize) -> Result<(), PdfError> {
        self.forget_page();
        source.forget_page();
        let pages = pages.map(|p| p.iter().map(|&n| number(n)).collect::<Result<Vec<_>, _>>()).transpose()?;
        let (list, len) = pages.as_ref().map_or((ptr::null(), 0), |p| (p.as_ptr(), p.len() as c_ulong));
        // SAFETY: ambos documentos abiertos; la lista vive durante la llamada.
        let ok = unsafe { (self.0.api.import_pages)(self.0.handle, source.0.handle, list, len, number(at)?) };
        let mut borrowed = self.0.borrowed.borrow_mut();
        borrowed.push(Rc::clone(&source.0));
        if ok != 0 { Ok(()) } else { Err(failed("No se pudieron copiar las páginas.")) }
    }

    /// Documento nuevo en A4 con dos o cuatro páginas por hoja.
    pub fn per_sheet(&self, library: &Library, count: usize) -> Result<Document, PdfError> {
        const A4: (f32, f32) = (595.28, 841.89);
        // Las anotaciones no se copian: antes se fijan.
        self.apply(&Edit::Flatten)?;
        self.forget_page();
        let (w, h) = self.page_size(0).ok_or(PdfError::Page(0))?;
        // Dos páginas verticales van en una hoja apaisada; cuatro conservan la orientación.
        let is_wide = (w > h) != (count == 2);
        let ((sw, sh), (x, y)) = match (is_wide, count) {
            (true, 2) => ((A4.1, A4.0), (2, 1)),
            (false, 2) => (A4, (1, 2)),
            (true, _) => ((A4.1, A4.0), (2, 2)),
            (false, _) => (A4, (2, 2)),
        };
        // SAFETY: documento abierto; devuelve otro propio, que `wrap` cierra al soltarse.
        let handle = unsafe { (self.0.api.import_several)(self.0.handle, sw, sh, x, y) };
        let new = library.wrap(handle, super::Source::default())?;
        new.0.borrowed.borrow_mut().push(Rc::clone(&self.0));
        Ok(new)
    }

    fn load_font(&self, style: &TextStyle, text: &str, data: Option<&[u8]>) -> Result<Font<'_>, PdfError> {
        let api = &self.0.api;
        let system = if data.is_none() && !is_western(text) { crate::fonts::system_font(style) } else { None };
        // SAFETY: documento abierto; PDFium copia los datos de la fuente.
        let handle = unsafe {
            match data.or(system.as_deref()) {
                Some(d) => {
                    let len = u32::try_from(d.len()).map_err(|_| failed("La fuente es demasiado grande."))?;
                    (api.font_load)(self.0.handle, d.as_ptr(), len, FONT_TRUETYPE, 1)
                }
                None => (api.font_standard)(self.0.handle, standard_name(style).as_ptr()),
            }
        };
        if handle.is_null() { Err(failed("No se pudo cargar la fuente.")) } else { Ok(Font { doc: self, handle }) }
    }

    fn text_object(&self, font: Handle, size: f32, text: &str) -> Result<Handle, PdfError> {
        let text = wide(text);
        // SAFETY: documento y fuente abiertos; el texto termina en NUL.
        unsafe {
            let object = (self.0.api.text_new)(self.0.handle, font, size);
            if object.is_null() {
                return Err(failed("No se pudo crear el texto."));
            }
            if (self.0.api.text_set)(object, text.as_ptr()) == 0 {
                (self.0.api.object_destroy)(object);
                return Err(failed("La fuente no admite ese texto."));
            }
            Ok(object)
        }
    }

    /// Aplica un cambio. Si falla, el documento puede haber quedado a medias: quien llama debe
    /// restaurar la copia previa.
    pub fn apply(&self, edit: &Edit) -> Result<(), PdfError> {
        match edit {
            Edit::Markup { page, kind, rects, color } => self.add_markup(*page, *kind, rects, *color),
            Edit::Ink { page, strokes, drawn } => self.add_ink(*page, strokes, drawn),
            Edit::Shape { page, kind, rect, drawn } => {
                let page = self.edit_page(*page)?;
                let subtype = if *kind == Shape::Rectangle { ANNOT_SQUARE } else { ANNOT_CIRCLE };
                page.create(subtype, &page.frame()?.rect(*rect))?.draw(drawn)
            }
            Edit::Note { page, at, text, color } => {
                let page = self.edit_page(*page)?;
                let f = page.frame()?;
                let (w, h) = ((NOTE_SIZE / f.size.0) as f32, (NOTE_SIZE / f.size.1) as f32);
                let rect = f.rect(Rect { x0: at.0, y0: at.1, x1: at.0 + w, y1: at.1 + h });
                let annot = page.create(ANNOT_TEXT, &rect)?;
                annot.color(*color);
                annot.set_string(c"Contents", text)
            }
            Edit::Text { page, at, lines, style, frame } => {
                let font = match style.family {
                    Family::Sans => "Arial",
                    Family::Serif => "Times New Roman",
                    Family::Mono => "Courier New",
                };
                let typed = Typed {
                    at: *at,
                    lines: lines.clone(),
                    style: style.clone(),
                    font: font.to_owned(),
                    flow: Flow::default(),
                };
                self.add_text(*page, &typed, *frame)
            }
            Edit::Typed { page, typed, frame } => self.add_text(*page, typed, *frame),
            Edit::Restyle { page, annot, drawn } => self.edit_page(*page)?.annot(*annot)?.draw(drawn),
            Edit::Seal { pages, at, seal } => pages.iter().try_for_each(|&p| self.add_seal(p, *at, seal)),
            Edit::Image { page, rect, image } => {
                let page = self.edit_page(*page)?;
                let f = page.frame()?;
                let annot = page.create(ANNOT_STAMP, &f.rect(*rect))?;
                let object = page.image(image)?;
                let (w, h) = (f64::from(rect.x1 - rect.x0) * f.size.0, f64::from(rect.y1 - rect.y0) * f.size.1);
                annot.append(object, f.upright(f64::from(rect.x0) * f.size.0, f64::from(rect.y1) * f.size.1, w, h))
            }
            Edit::Move { page, target, rect } => self.move_target(*page, *target, *rect),
            Edit::Delete { page, target } => {
                let page = self.edit_page(*page)?;
                match target {
                    Target::Annot(i) => {
                        // SAFETY: página abierta; PDFium valida el índice.
                        let ok = unsafe { (self.0.api.annot_remove)(page.handle, number(*i)?) };
                        if ok != 0 { Ok(()) } else { Err(failed("No se pudo borrar la anotación.")) }
                    }
                    Target::Object(i) => {
                        page.remove_object(page.object(*i)?)?;
                        page.generate()
                    }
                }
            }
            Edit::SetNote { page, annot, text } => self.edit_page(*page)?.annot(*annot)?.set_string(c"Contents", text),
            Edit::ReplaceLine { page, first, last, text, font, style } => {
                self.replace_line(*page, (*first, *last), text, font.as_deref(), style.as_ref())
            }
            Edit::Rewrite { page, new } => match self.rewrite(*page, std::slice::from_ref(&**new), &[])? {
                0 => Ok(()),
                _ => Err(failed("Este párrafo está girado o forma parte de un bloque mayor. Usa «Editar texto».")),
            },
            Edit::InsertBlank { at } => {
                let near = at.saturating_sub(1).min(self.page_count().saturating_sub(1));
                self.new_page(*at, self.page_size(near).unwrap_or((595.0, 842.0)))
            }
            Edit::InsertPdf { at, data } => {
                let other = Library(std::rc::Rc::clone(&self.0.api)).open_bytes(data.clone(), None)?;
                self.import(&other, None, *at)
            }
            Edit::DeletePages(pages) => {
                if pages.len() >= self.page_count() {
                    return Err(failed("El documento debe conservar al menos una página."));
                }
                self.forget_page();
                let mut pages = pages.clone();
                pages.sort_unstable();
                pages.dedup();
                for &p in pages.iter().rev() {
                    // SAFETY: documento abierto y ninguna página en uso.
                    unsafe { (self.0.api.page_delete)(self.0.handle, number(p)?) };
                }
                Ok(())
            }
            Edit::RotatePages(pages) => {
                for &p in pages {
                    let page = self.edit_page(p)?;
                    // SAFETY: página abierta.
                    unsafe {
                        let turns = (self.0.api.page_rotation)(page.handle);
                        (self.0.api.page_set_rotation)(page.handle, (turns + 1) % 4);
                    }
                }
                Ok(())
            }
            Edit::MovePages { pages, to } => {
                self.forget_page();
                let list = pages.iter().map(|&p| number(p)).collect::<Result<Vec<_>, _>>()?;
                // SAFETY: documento abierto y lista con su longitud real; PDFium rechaza las que no existen.
                let ok = unsafe {
                    (self.0.api.move_pages)(self.0.handle, list.as_ptr(), list.len() as c_ulong, number(*to)?)
                };
                if ok != 0 { Ok(()) } else { Err(failed("No se pudo mover la página.")) }
            }
            Edit::Watermark { text, color, opacity } => self.watermark(text, *color, *opacity),
            Edit::Measure { page, measured, replaces } => {
                if let Some(i) = replaces {
                    self.apply(&Edit::Delete { page: *page, target: Target::Annot(*i) })?;
                }
                self.add_measure(*page, measured)
            }
            Edit::NumberPages(numbers) => self.number_pages(numbers),
            Edit::Band(band) => self.add_band(band),
            Edit::Folio(folio) => self.add_folios(folio),
            Edit::Flatten => {
                for i in 0..self.page_count() {
                    // SAFETY: página abierta.
                    let count = unsafe { (self.0.api.annot_count)(self.edit_page(i)?.handle) };
                    if count > 0 {
                        // PDFium da aspecto a un resaltado la primera vez que lo dibuja; sin él, no lo fijaría.
                        self.render(self.region_at(i, 18.0)?, super::Purpose::Print)?;
                    }
                    self.forget_page();
                    let page = self.edit_page(i)?;
                    // SAFETY: página abierta; 0 es el modo de pantalla.
                    if unsafe { (self.0.api.page_flatten)(page.handle, 0) } == 0 {
                        return Err(failed("No se pudieron fijar los cambios."));
                    }
                }
                Ok(())
            }
        }
    }

    fn add_markup(&self, page: usize, kind: Markup, rects: &[Rect], color: Rgb) -> Result<(), PdfError> {
        let page = self.edit_page(page)?;
        let f = page.frame()?;
        let subtype = match kind {
            Markup::Highlight => ANNOT_HIGHLIGHT,
            Markup::Underline => ANNOT_UNDERLINE,
            Markup::Squiggly => ANNOT_SQUIGGLY,
            Markup::StrikeOut => ANNOT_STRIKEOUT,
        };
        let is_below = matches!(kind, Markup::Underline | Markup::Squiggly);
        let mut marked = Vec::with_capacity(rects.len());
        for r in rects {
            // El recuadro ciñe las letras: la línea va por debajo de todas, también si ninguna baja de su base.
            let bottom = if is_below { page.line_bottom(*r)? } else { r.y1 };
            // La onda se dibuja hacia arriba desde el borde.
            let bottom = if kind == Markup::Squiggly { bottom + (2.0 / f.size.1) as f32 } else { bottom };
            marked.push(Rect { y1: bottom, ..*r });
        }
        // Justo lo que ocupan las marcas: si sobrara, se estirarían al fijarlas.
        let Some(all) = marked.iter().copied().reduce(Rect::union) else {
            return Err(failed("No hay texto seleccionado."));
        };
        let annot = page.create(subtype, &f.rect(all))?;
        annot.color(color);
        for r in marked {
            let q = f.rect(r);
            // Orden que esperan los visores: arriba izquierda y derecha, abajo izquierda y derecha.
            let quad = [q.left, q.top, q.right, q.top, q.left, q.bottom, q.right, q.bottom];
            // SAFETY: anotación abierta y arreglo local de ocho valores.
            unsafe { (self.0.api.annot_quad)(annot.handle, &quad) };
        }
        Ok(())
    }

    fn add_ink(&self, page: usize, strokes: &[Vec<(f32, f32)>], drawn: &Drawn) -> Result<(), PdfError> {
        let page = self.edit_page(page)?;
        let f = page.frame()?;
        let strokes: Vec<Vec<[f32; 2]>> =
            strokes.iter().filter(|s| s.len() > 1).map(|s| s.iter().map(|&p| f.point(p)).collect()).collect();
        let rect = ink_rect(&strokes, drawn.width).ok_or_else(|| failed("El trazo está vacío."))?;
        let annot = page.create(ANNOT_INK, &rect)?;
        annot.set_strokes(&strokes);
        annot.draw(drawn)
    }

    fn add_measure(&self, page: usize, measured: &Measured) -> Result<(), PdfError> {
        let page = self.edit_page(page)?;
        let f = page.frame()?;
        let points: Vec<[f32; 2]> = measured.points.iter().map(|&p| f.point(p)).collect();
        if points.len() < 2 {
            return Err(failed("El trazo está vacío."));
        }
        let rect = ink_rect(std::slice::from_ref(&points), measured.drawn.width).unwrap_or_default();
        let annot = page.create(ANNOT_INK, &rect)?;
        annot.set_strokes(&[points]);
        annot.draw_measure(measured)
    }

    fn add_text(&self, page: usize, typed: &Typed, frame: Option<Rect>) -> Result<(), PdfError> {
        /// Inclinación con que se imita la cursiva.
        const SLANT: f64 = 0.21;
        const FILL_AND_STROKE: c_int = 2;
        let Typed { at, lines, style, font, flow } = typed;
        let api = &self.0.api;
        let page = self.edit_page(page)?;
        let f = page.frame()?;
        let text = lines.concat();
        let standard = match font.as_str() {
            "Arial" => Some(Family::Sans),
            "Times New Roman" => Some(Family::Serif),
            "Courier New" => Some(Family::Mono),
            _ => None,
        };
        let (font, fakes_bold, slant) = match standard {
            Some(family) => (self.load_font(&TextStyle { family, ..style.clone() }, &text, None)?, false, 0.0),
            None => {
                let face =
                    crate::fonts::face(font, style.bold, style.italic, is_western(&text)).map_err(PdfError::Edit)?;
                let slant = if face.fakes_italic { SLANT } else { 0.0 };
                (self.load_font(style, &text, Some(&face.data))?, face.fakes_bold, slant)
            }
        };
        let size = f64::from(style.size);
        let (x, top) = (f64::from(at.0) * f.size.0, f64::from(at.1) * f.size.1);
        let mut y = top + size * 0.95;
        let mut last = y;
        let mut objects = Vec::new();
        let mut rules = Vec::new();
        let measure = |text: &str| -> Result<f64, PdfError> {
            if text.trim().is_empty() {
                return Ok(0.0);
            }
            let object = self.text_object(font.handle, style.size, text)?;
            let width = f64::from(page.bounds(object).right);
            // SAFETY: objeto propio que nunca se añadió a la página.
            unsafe { (api.object_destroy)(object) };
            Ok(width)
        };
        let rows = rows(lines, flow.width.map(f64::from), &measure)?;
        let mut box_width = flow.width.map_or(0.0, f64::from);
        for row in &rows {
            box_width = box_width.max(row.indent + row.width);
        }
        // Recuadro que ocupa: izquierda, arriba, derecha y abajo, en puntos.
        let mut used = [x, top, x, top];
        for row in &rows {
            let free = box_width - row.indent - row.width;
            let x = x
                + row.indent
                + match flow.flush {
                    Flush::Left | Flush::Justify => 0.0,
                    Flush::Center => free / 2.0,
                    Flush::Right => free,
                };
            // Un renglón justificado se escribe palabra a palabra, con el hueco repartido. El último queda como está.
            let words: Vec<&str> = row.text.split_whitespace().collect();
            let is_spread = flow.flush == Flush::Justify && !row.is_last && words.len() > 1;
            let mut pieces = Vec::new();
            if is_spread {
                let widths = words.iter().map(|w| measure(w)).collect::<Result<Vec<_>, _>>()?;
                let gap = (box_width - row.indent - widths.iter().sum::<f64>()) / (words.len() - 1) as f64;
                let mut at = x;
                for (word, width) in words.iter().zip(widths) {
                    pieces.push((at, *word));
                    at += width + gap;
                }
            } else if !words.is_empty() {
                pieces.push((x, row.text.as_str()));
            }
            if !words.is_empty() {
                let end = if is_spread { x - row.indent + box_width } else { x + row.width };
                for (is_on, lift) in [(flow.underline, 0.13), (flow.strike, -0.27)] {
                    if is_on {
                        rules.push((x, end, y + size * lift));
                    }
                }
            }
            for (x, text) in pieces {
                let object = self.text_object(font.handle, style.size, text)?;
                page.fill(object, style.color, 255);
                if fakes_bold {
                    let Rgb(r, g, b) = style.color;
                    // SAFETY: objeto de texto propio, todavía suelto.
                    unsafe {
                        (api.object_stroke)(object, r.into(), g.into(), b.into(), 255);
                        (api.object_stroke_width)(object, style.size / 30.0);
                        (api.text_render_mode)(object, FILL_AND_STROKE);
                    }
                }
                let b = page.bounds(object);
                let [left, right, up, down] = [b.left, b.right, b.top, b.bottom].map(f64::from);
                used[0] = used[0].min(x + left + slant * down);
                used[1] = used[1].min(y - up);
                used[2] = used[2].max(x + right + slant * up);
                used[3] = used[3].max(y - down);
                let m = f.upright(x, y, 1.0, 1.0);
                let m = [m[0], m[1], m[2] + slant * m[0], m[3] + slant * m[1], m[4], m[5]];
                objects.push((object, m));
            }
            last = y;
            y += size * LINE_SPACING * f64::from(flow.spacing);
        }
        if objects.is_empty() {
            return Err(failed("El texto está vacío."));
        }
        if flow.width.is_some() {
            used[2] = used[2].max(x + box_width);
        }
        used[2] += 2.0;
        used[3] = used[3].max(last + size * (LINE_SPACING - 0.9));
        let [x0, y0, x1, y1] = used;
        let area = Rect {
            x0: (x0 / f.size.0) as f32,
            y0: (y0 / f.size.1) as f32,
            x1: (x1 / f.size.0) as f32,
            y1: (y1 / f.size.1) as f32,
        };
        if let Some(outline) = frame.map(|r| f.rect(r.union(area))) {
            let border = page.create(ANNOT_SQUARE, &outline)?;
            border.color(style.color);
            border.border(1.0);
        }
        let annot = page.create(ANNOT_STAMP, &f.rect(area))?;
        for (object, matrix) in objects {
            annot.append(object, matrix)?;
        }
        let rule = Drawn::plain(style.color, style.size / if style.bold { 11.0 } else { 16.0 });
        for (from, to, y) in rules {
            let at = |x: f64| f.point(((x / f.size.0) as f32, (y / f.size.1) as f32));
            annot.append(page.path(&[at(from), at(to)], false, &rule)?, SAME)?;
        }
        annot.set_string(c"Contents", &lines.join("\n"))?;
        annot.set_string(MARKER, &typed.marker((x - x0, top - y0), y1 - y0))
    }

    /// Dibuja el sello como una sola anotación, sin salirse de la página.
    fn add_seal(&self, page: usize, at: (f32, f32), seal: &Seal) -> Result<(), PdfError> {
        let page = self.edit_page(page)?;
        let f = page.frame()?;
        let style = |bold, size| TextStyle { family: Family::Sans, bold, italic: false, size, color: seal.color };
        let (big, small) = (style(true, seals::TITLE_SIZE), style(false, seals::LINE_SIZE));
        let bold = self.load_font(&big, &seal.title, None)?;
        let plain = self.load_font(&small, &seal.lines.concat(), None)?;
        let all =
            std::iter::once((&seal.title, &bold, big.size)).chain(seal.lines.iter().map(|l| (l, &plain, small.size)));
        let (mut objects, mut width, mut y) = (Vec::new(), 0f64, seals::PADDING);
        for (text, font, size) in all {
            let object = self.text_object(font.handle, size, text)?;
            page.fill(object, seal.color, 255);
            let b = page.bounds(object);
            let w = f64::from(b.right - b.left);
            width = width.max(w);
            // La línea base queda a unos tres cuartos del alto de la letra.
            objects.push((object, w, y + f64::from(size) * 0.76));
            y += f64::from(size) * 1.32;
        }
        let (w, h) = (width + seals::PADDING * 2.0, y + seals::PADDING - 3.0);
        // Una página más pequeña que el sello lo encoge entero.
        let k = (f.size.0 * 0.96 / w).min(f.size.1 * 0.96 / h).min(1.0);
        let (w, h) = (w * k, h * k);
        let x0 = (f64::from(at.0) * f.size.0 - w / 2.0).clamp(0.0, f.size.0 - w);
        let y0 = (f64::from(at.1) * f.size.1 - h / 2.0).clamp(0.0, f.size.1 - h);
        let (sw, sh) = (f.size.0, f.size.1);
        let area =
            Rect { x0: (x0 / sw) as f32, y0: (y0 / sh) as f32, x1: ((x0 + w) / sw) as f32, y1: ((y0 + h) / sh) as f32 };
        let annot = page.create(ANNOT_STAMP, &f.rect(area))?;
        for (gap, thick) in [(1.0, 1.6), (4.0, 0.6)] {
            let frame = self.frame_object((w - gap * 2.0, h - gap * 2.0), thick, seal.color)?;
            annot.append(frame, f.upright(x0 + gap, y0 + h - gap, 1.0, 1.0))?;
        }
        for (object, own, base) in objects {
            annot.append(object, f.upright(x0 + (w - own * k) / 2.0, y0 + base * k, k, k))?;
        }
        let text: Vec<&str> = std::iter::once(&seal.title).chain(&seal.lines).map(String::as_str).collect();
        annot.set_string(c"Contents", &text.join("\n"))
    }

    /// Rectángulo sin relleno, todavía suelto.
    fn frame_object(&self, (w, h): (f64, f64), width: f32, color: Rgb) -> Result<Handle, PdfError> {
        let api = &self.0.api;
        // SAFETY: objeto recién creado, que pasa a quien llama.
        unsafe {
            let object = (api.rect_new)(0.0, 0.0, w as f32, h as f32);
            if object.is_null() {
                return Err(failed("No se pudo dibujar el marco."));
            }
            (api.object_stroke)(object, color.0.into(), color.1.into(), color.2.into(), 255);
            (api.object_stroke_width)(object, width);
            (api.path_mode)(object, 0, 1);
            Ok(object)
        }
    }

    fn move_target(&self, page: usize, target: Target, rect: Rect) -> Result<(), PdfError> {
        let page = self.edit_page(page)?;
        let new = page.frame()?.rect(rect);
        if !is_valid(&new) {
            return Err(failed("El tamaño no es válido."));
        }
        match target {
            Target::Object(i) => {
                let object = page.object(i)?;
                let old = page.bounds(object);
                if !is_valid(&old) {
                    return Err(failed("Este objeto no se puede mover."));
                }
                page.transform(object, mapping(&old, &new));
                page.generate()
            }
            Target::Annot(i) => {
                let annot = page.annot(i)?;
                let old = annot.rect();
                if !is_valid(&old) {
                    return Err(failed("Esta anotación no se puede mover."));
                }
                let m = mapping(&old, &new);
                match annot.subtype() {
                    // Los visores ajustan el contenido al rectángulo nuevo.
                    ANNOT_STAMP => {}
                    ANNOT_INK => {
                        let marker = annot.string(MARKER);
                        let strokes: Vec<Vec<[f32; 2]>> =
                            annot.strokes().into_iter().map(|s| s.into_iter().map(|p| apply(m, p)).collect()).collect();
                        // SAFETY: anotación abierta; enseguida se escriben los trazos nuevos.
                        unsafe { (self.0.api.annot_ink_clear)(annot.handle) };
                        annot.drop_appearance();
                        annot.set_strokes(&strokes);
                        annot.set_rect(&new);
                        if let Some(measured) = page.measured(&annot, &marker) {
                            return annot.draw_measure(&measured);
                        }
                        return Drawn::parse(&marker).map_or(Ok(()), |drawn| annot.draw(&drawn));
                    }
                    ANNOT_SQUARE | ANNOT_CIRCLE => {
                        annot.set_rect(&new);
                        annot.drop_appearance();
                        return Drawn::parse(&annot.string(MARKER)).map_or(Ok(()), |drawn| annot.draw(&drawn));
                    }
                    _ => annot.drop_appearance(),
                }
                annot.set_rect(&new);
                Ok(())
            }
        }
    }

    fn watermark(&self, text: &str, color: Rgb, opacity: u8) -> Result<(), PdfError> {
        let style = TextStyle { family: Family::Sans, bold: true, italic: false, size: 60.0, color };
        let font = self.load_font(&style, text, None)?;
        for i in 0..self.page_count() {
            let page = self.edit_page(i)?;
            let f = page.frame()?;
            let object = self.text_object(font.handle, style.size, text)?;
            page.fill(object, color, opacity);
            let b = page.bounds(object);
            let (w, h) = (f64::from(b.right - b.left).max(1.0), f64::from(b.top - b.bottom).max(1.0));
            let scale = (f.size.0.hypot(f.size.1) * 0.6 / w).min(3.0);
            // Centra el texto en el origen, lo gira 45° y lo lleva al centro de la página.
            let (cx, cy) = (f64::from(b.left) + w / 2.0, f64::from(b.bottom) + h / 2.0);
            let k = scale * std::f64::consts::FRAC_1_SQRT_2;
            page.transform(object, [k, k, -k, k, -k * cx + k * cy, -k * cx - k * cy]);
            page.place(object, f.upright(f.size.0 / 2.0, f.size.1 / 2.0, 1.0, 1.0))?;
            page.generate()?;
        }
        Ok(())
    }

    fn number_pages(&self, numbers: &Numbers) -> Result<(), PdfError> {
        let size = f32::from(numbers.size);
        let style = TextStyle { family: Family::Sans, bold: false, italic: false, size, color: Rgb(90, 90, 90) };
        let font = self.load_font(&style, "0", None)?;
        let total = self.page_count();
        let number =
            |i: usize| numbers.numerals.write(numbers.first.saturating_add(u32::try_from(i).unwrap_or(u32::MAX)), 0);
        for i in usize::from(numbers.skips_first && total > 1)..total {
            let page = self.edit_page(i)?;
            let f = page.frame()?;
            let text = numbers.around.write(&number(i), &number(total - 1));
            let object = self.text_object(font.handle, size, &text)?;
            page.fill(object, style.color, 255);
            let width = f64::from(page.bounds(object).right);
            let y = if numbers.place.is_top() { 20.0 + f64::from(size) * 0.7 } else { f.size.1 - 20.0 };
            page.place(object, f.upright(numbers.place.left(f.size.0, width), y, 1.0, 1.0))?;
            page.generate()?;
        }
        Ok(())
    }

    fn add_band(&self, band: &Band) -> Result<(), PdfError> {
        const MARGIN: f64 = 36.0;
        const HEADER: f64 = 26.0;
        const FOOTER: f64 = 18.0;
        let style = TextStyle { family: Family::Sans, bold: false, italic: false, size: 9.0, color: Rgb(60, 60, 60) };
        let font = self.load_font(&style, &format!("{}{}0", band.header, band.footer), None)?;
        let (year, month, day) = crate::log::today();
        let date = format!("{day:02}/{month:02}/{year}");
        let total = self.page_count();
        for i in usize::from(band.skips_first && total > 1)..total {
            let page = self.edit_page(i)?;
            let f = page.frame()?;
            for (text, y) in [(&band.header, HEADER), (&band.footer, f.size.1 - FOOTER)] {
                let text = text
                    .replace("{pagina}", &(i + 1).to_string())
                    .replace("{paginas}", &total.to_string())
                    .replace("{fecha}", &date);
                if text.trim().is_empty() {
                    continue;
                }
                let object = self.text_object(font.handle, style.size, text.trim())?;
                page.fill(object, style.color, 255);
                let width = f64::from(page.bounds(object).right).max(1.0);
                let room = (f.size.0 - MARGIN * 2.0).max(1.0);
                // Un texto más ancho que la página se encoge.
                let k = (room / width).min(1.0);
                let x = match band.align {
                    Align::Left => MARGIN,
                    Align::Center => (f.size.0 - width * k) / 2.0,
                    Align::Right => f.size.0 - MARGIN - width * k,
                };
                page.place(object, f.upright(x, y, k, k))?;
            }
            page.generate()?;
        }
        Ok(())
    }

    fn add_folios(&self, folio: &Folio) -> Result<(), PdfError> {
        const MARGIN: f64 = 24.0;
        const WORDS_SIZE: f32 = 8.0;
        let main = f32::from(folio.size);
        let mut style = TextStyle { family: Family::Sans, bold: true, italic: false, size: main, color: Rgb(0, 0, 0) };
        let bold = self.load_font(&style, &folio.prefix, None)?;
        style.bold = false;
        let plain = self.load_font(&style, "", None)?;
        let total = self.page_count();
        for i in 0..total {
            let page = self.edit_page(i)?;
            let f = page.frame()?;
            let lines = folio.lines(i, total);
            let mut y = if folio.place.is_top() {
                MARGIN + f64::from(main) * 0.7
            } else {
                f.size.1 - MARGIN - (lines.len() - 1) as f64 * f64::from(WORDS_SIZE) * LINE_SPACING
            };
            for (n, line) in lines.iter().enumerate() {
                let (font, size) = if n == 0 { (&bold, main) } else { (&plain, WORDS_SIZE) };
                let object = self.text_object(font.handle, size, line)?;
                page.fill(object, style.color, 255);
                let width = f64::from(page.bounds(object).right);
                let x = folio.place.left(f.size.0, width);
                page.place(object, f.upright(x, y, 1.0, 1.0))?;
                y += f64::from(WORDS_SIZE) * LINE_SPACING;
            }
            page.generate()?;
        }
        Ok(())
    }

    /// Si la página usa plantillas o campos de formulario, que otras páginas pueden compartir.
    pub fn has_shareable_parts(&self, index: usize) -> Result<bool, PdfError> {
        let page = self.edit_page(index)?;
        for i in 0..page.object_count() {
            if page.object_type(page.object(i)?) == OBJECT_FORM {
                return Ok(true);
            }
        }
        // SAFETY: página abierta.
        let count = unsafe { (self.0.api.annot_count)(page.handle) };
        for i in 0..usize::try_from(count).unwrap_or(0) {
            // Una anotación ilegible no permite descartarlo.
            if page.annot(i).map_or(true, |a| a.subtype() == ANNOT_WIDGET) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Escribe una línea como parte de la página, igual que un documento de otro programa.
    #[cfg(test)]
    pub fn print_line(&self, index: usize, at: (f32, f32), size: f32, text: &str) -> Result<(), PdfError> {
        let style = TextStyle { family: Family::Sans, bold: false, italic: false, size, color: Rgb(0, 0, 0) };
        let page = self.edit_page(index)?;
        let f = page.frame()?;
        let font = self.load_font(&style, text, None)?;
        let object = self.text_object(font.handle, size, text)?;
        page.place(object, f.upright(f64::from(at.0) * f.size.0, f64::from(at.1) * f.size.1, 1.0, 1.0))?;
        page.generate()
    }

    /// Lo que ocupa cada línea o figura dibujada en una página, de 0 a 1.
    pub fn path_areas(&self, index: usize) -> Result<Vec<Rect>, PdfError> {
        let page = self.edit_page(index)?;
        let f = page.frame()?;
        let view = |x: f32, y: f32| {
            let (dx, dy) = (f64::from(x) - f.origin.0, f64::from(y) - f.origin.1);
            let along = |axis: (f64, f64), size: f64| ((dx * axis.0 + dy * axis.1) / size) as f32;
            (along(f.right, f.size.0), along(f.down, f.size.1))
        };
        let mut out = Vec::new();
        for i in 0..page.object_count() {
            let object = page.object(i)?;
            if page.object_type(object) == OBJECT_PATH {
                let b = page.bounds(object);
                let ((ax, ay), (bx, by)) = (view(b.left, b.top), view(b.right, b.bottom));
                out.push(Rect { x0: ax.min(bx), y0: ay.min(by), x1: ax.max(bx), y1: ay.max(by) });
            }
        }
        Ok(out)
    }

    /// Datos sin descomprimir de cada imagen de una página, para saber si quedaron en otro archivo.
    pub fn raw_images(&self, index: usize) -> Result<Vec<Vec<u8>>, PdfError> {
        let page = self.edit_page(index)?;
        let mut out = Vec::new();
        for i in 0..page.object_count() {
            let object = page.object(i)?;
            if page.object_type(object) != OBJECT_IMAGE {
                continue;
            }
            // SAFETY: objeto de la página abierta; el búfer tiene el tamaño que informa la primera llamada.
            unsafe {
                let get = self.0.api.image_raw;
                let mut data = vec![0u8; get(object, ptr::null_mut(), 0) as usize];
                get(object, data.as_mut_ptr().cast(), data.len() as c_ulong);
                out.push(data);
            }
        }
        Ok(out)
    }

    /// Datos de la línea de texto que contiene un carácter.
    pub fn line_info(&self, page: usize, index: usize) -> Result<LineInfo, PdfError> {
        let text = self.text(page)?;
        // La página pudo cambiar desde que se hizo clic.
        if index >= text.chars.len() {
            return Err(failed("Ahí ya no hay texto."));
        }
        let (mut first, mut last) = text.line_at(index);
        let open = self.edit_page(page)?;
        let chars = open.text()?;
        // Un objeto se sustituye entero: la línea crece hasta cubrir todos los que toca.
        let objects: HashSet<usize> = (first..=last).map(|i| chars.object(i) as usize).filter(|&o| o != 0).collect();
        let belongs = |i: usize| objects.contains(&(chars.object(i) as usize));
        while first > 0 && belongs(first - 1) {
            first -= 1;
        }
        while last + 1 < text.chars.len() && belongs(last + 1) {
            last += 1;
        }
        let lead = (first..=last).find(|&i| !chars.object(i).is_null()).ok_or_else(|| failed("Ahí no hay texto."))?;
        let object = chars.object(lead);
        let (style, font) = open.style(object);
        // SAFETY: objeto de texto de la página abierta.
        let handle = unsafe { (self.0.api.text_font)(object) };
        let known = (0..text.chars.len())
            .filter(|&i| {
                let o = chars.object(i);
                // SAFETY: igual que arriba; el nulo se descarta antes.
                !o.is_null() && unsafe { (self.0.api.text_font)(o) } == handle
            })
            .filter_map(|i| char::from_u32(text.chars[i].unit))
            .collect();
        let rect = text.rects(first, last).into_iter().reduce(Rect::union).unwrap_or_default();
        let content = text.slice(first, last).replace(['\r', '\n'], "");
        Ok(LineInfo { page, first, last, rect, text: content, style, font, known })
    }

    /// Cambia un texto en todas las páginas. Devuelve cuántas veces aparecía y cuántas se cambió: lo que está
    /// partido entre dos líneas no se puede sustituir.
    ///
    /// # Errors
    ///
    /// Si una página no se puede leer o la fuente no admite el texto nuevo.
    pub fn replace_text(&self, find: &str, with: &str, exact: bool) -> Result<(usize, usize), PdfError> {
        let (mut seen, mut done) = (0, 0);
        for page in 0..self.page_count() {
            let text = self.text(page)?;
            let mut hits = text.find(find);
            if exact {
                hits.retain(|&(a, b)| text.slice(a, b) == find.trim());
            }
            seen += hits.len();
            let mut lines: Vec<(LineInfo, String)> = Vec::new();
            let mut i = 0;
            while i < hits.len() {
                // Bajo el texto puede no haber un objeto que se pueda cambiar, como en un campo de formulario.
                let Ok(line) = self.line_info(page, hits[i].0) else {
                    i += 1;
                    continue;
                };
                let (mut new, mut from) = (String::new(), line.first);
                while let Some(&(a, b)) = hits.get(i).filter(|h| h.0 <= line.last) {
                    i += 1;
                    if b <= line.last {
                        if a > from {
                            new.push_str(&text.slice(from, a - 1));
                        }
                        new.push_str(with);
                        from = b + 1;
                        done += 1;
                    }
                }
                if from > line.first {
                    if from <= line.last {
                        new.push_str(&text.slice(from, line.last));
                    }
                    lines.push((line, new.replace(['\r', '\n'], "")));
                }
            }
            if !lines.is_empty() {
                self.replace_lines(page, &lines, None, None)?;
            }
        }
        Ok((seen, done))
    }

    fn replace_line(
        &self,
        page: usize,
        (first, last): (usize, usize),
        text: &str,
        font_data: Option<&[u8]>,
        style: Option<&TextStyle>,
    ) -> Result<(), PdfError> {
        let info = LineInfo { first, last, ..self.line_info(page, first)? };
        self.replace_lines(page, &[(info, text.to_owned())], font_data, style)
    }

    /// Sustituye varias líneas de una página. Todas se localizan antes de tocar ninguna.
    fn replace_lines(
        &self,
        page: usize,
        lines: &[(LineInfo, String)],
        font_data: Option<&[u8]>,
        style: Option<&TextStyle>,
    ) -> Result<(), PdfError> {
        let page = self.edit_page(page)?;
        let mut all: Vec<Vec<Handle>> = Vec::new();
        {
            let chars = page.text()?;
            for (line, _) in lines {
                let mut objects = Vec::new();
                for o in (line.first..=line.last).map(|i| chars.object(i)).filter(|o| !o.is_null()) {
                    if !objects.contains(&o) {
                        objects.push(o);
                    }
                }
                all.push(objects);
            }
        }
        for ((info, text), objects) in lines.iter().zip(all) {
            self.replace_objects(&page, info, (text, style.unwrap_or(&info.style)), objects, font_data)?;
        }
        page.generate()
    }

    fn replace_objects(
        &self,
        page: &OpenPage<'_>,
        info: &LineInfo,
        (text, style): (&str, &TextStyle),
        objects: Vec<Handle>,
        font_data: Option<&[u8]>,
    ) -> Result<(), PdfError> {
        let api = &self.0.api;
        let lead = *objects.first().ok_or_else(|| failed("Ahí no hay texto."))?;
        if !text.trim().is_empty() {
            let (mut matrix, mut size) = ([1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0], 12.0f32);
            // SAFETY: objeto de la página abierta y punteros locales.
            let original = unsafe {
                (api.object_matrix)(lead, &mut matrix);
                (api.text_size)(lead, &mut size);
                (api.text_font)(lead)
            };
            // El tamaño del objeto puede ir multiplicado por su matriz: se cambia en la misma proporción.
            size *= style.size / info.style.size.max(0.1);
            let same_font = font_data.is_none()
                && (style.bold, style.italic) == (info.style.bold, info.style.italic)
                && !original.is_null()
                && text.chars().all(|c| c == ' ' || info.known.contains(&c));
            // Cada fuente se queda con el espacio que tiene: el normal o el que no se parte.
            let has_only_hard = info.known.contains(&'\u{A0}') && !info.known.contains(&' ');
            let own = if has_only_hard { text.replace(' ', "\u{A0}") } else { text.to_owned() };
            let object = match same_font.then(|| self.text_object(original, size, &own)) {
                Some(Ok(object)) => object,
                _ => {
                    let text = text.replace('\u{A0}', " ");
                    let font = self.load_font(style, &text, font_data)?;
                    self.text_object(font.handle, size, &text)?
                }
            };
            page.fill(object, style.color, 255);
            page.place(object, matrix.map(f64::from))?;
        }
        for o in objects {
            page.remove_object(o)?;
        }
        Ok(())
    }

    /// Anotaciones visibles, sin enlaces ni campos de formulario.
    pub fn annotations(&self, index: usize) -> Result<Vec<AnnotInfo>, PdfError> {
        let handle = self.0.page(index)?;
        let page = std::mem::ManuallyDrop::new(OpenPage { doc: self, handle });
        // SAFETY: página abierta.
        let count = usize::try_from(unsafe { (self.0.api.annot_count)(handle) }).unwrap_or(0);
        Ok((0..count)
            .filter_map(|i| {
                let annot = page.annot(i).ok()?;
                let kind = annot.subtype();
                if matches!(kind, 0 | ANNOT_LINK | ANNOT_POPUP | ANNOT_WIDGET) {
                    return None;
                }
                let r = annot.rect();
                let rect = self.0.normalize(handle, r.left.into(), r.top.into(), r.right.into(), r.bottom.into());
                let contents = annot.string(c"Contents");
                let (kind_name, typed) = match kind {
                    ANNOT_STAMP => page.stamp(&annot, &contents, rect),
                    _ => (annot_name(kind), None),
                };
                let marker = annot.string(MARKER);
                let measured = if kind == ANNOT_INK { page.measured(&annot, &marker) } else { None };
                let kind_name = if measured.is_some() { "Medida" } else { kind_name };
                Some(AnnotInfo {
                    drawn: Drawn::parse(&marker),
                    measured: measured.map(Box::new),
                    index: i,
                    rect,
                    is_note: kind == ANNOT_TEXT,
                    kind: kind_name,
                    movable: matches!(kind, ANNOT_TEXT | ANNOT_SQUARE | ANNOT_CIRCLE | ANNOT_STAMP | ANNOT_INK),
                    contents,
                    typed: typed.map(Box::new),
                })
            })
            .collect())
    }

    /// Imagen de una anotación tal como se ve, con su transparencia.
    ///
    /// # Errors
    ///
    /// Si la anotación ya no existe o no contiene una imagen que se pueda leer.
    pub fn annot_image(&self, index: usize, annot: usize) -> Result<Image, PdfError> {
        let page = self.edit_page(index)?;
        let annot = page.annot(annot)?;
        let object = annot.objects().into_iter().find(|o| page.object_type(*o) == OBJECT_IMAGE);
        let found = object.and_then(|o| page.rendered(o).or_else(|| page.bitmap(o)));
        let (data, width, height) = found.ok_or_else(|| failed("No se pudo leer esta imagen."))?;
        Ok(Image::Pixels { data, width, height })
    }

    /// Texto que queda bajo un resaltado, un subrayado o un tachado.
    pub fn marked_text(&self, index: usize, annot: usize) -> Result<String, PdfError> {
        let zones: Vec<Rect> = {
            let handle = self.0.page(index)?;
            let page = std::mem::ManuallyDrop::new(OpenPage { doc: self, handle });
            let annot = page.annot(annot)?;
            // SAFETY: anotación abierta; las que no llevan zonas dan cero.
            let count = unsafe { (self.0.api.annot_quad_count)(annot.handle) };
            (0..count)
                .filter_map(|i| {
                    let mut q = [0f32; 8];
                    // SAFETY: anotación abierta y arreglo local de ocho valores.
                    let ok = unsafe { (self.0.api.annot_quad_at)(annot.handle, i, &mut q) } != 0;
                    let side = |from: usize, f: fn(f32, f32) -> f32| {
                        f64::from(f(f(q[from], q[from + 2]), f(q[from + 4], q[from + 6])))
                    };
                    let (left, right) = (side(0, f32::min), side(0, f32::max));
                    let (bottom, top) = (side(1, f32::min), side(1, f32::max));
                    ok.then(|| self.0.normalize(handle, left, top, right, bottom))
                })
                .collect()
        };
        if zones.is_empty() {
            return Ok(String::new());
        }
        let text = self.text(index)?;
        let mut out = String::new();
        for zone in zones {
            let inside = |r: &Rect| zone.contains((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
            let hits: Vec<usize> = (0..text.chars.len())
                .filter(|&i| !text.chars[i].rect.is_empty() && inside(&text.chars[i].rect))
                .collect();
            if let (Some(&a), Some(&b)) = (hits.first(), hits.last()) {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&text.slice(a, b));
            }
        }
        Ok(out)
    }

    /// Elemento bajo un punto: primero las anotaciones y después las imágenes u objetos.
    pub fn pick(&self, index: usize, (x, y): (f32, f32)) -> Result<Option<(Target, Rect)>, PdfError> {
        let hit = self.annotations(index)?.into_iter().rev().find(|a| a.movable && a.rect.contains(x, y));
        if let Some(a) = hit {
            return Ok(Some((Target::Annot(a.index), a.rect)));
        }
        let handle = self.0.page(index)?;
        let page = std::mem::ManuallyDrop::new(OpenPage { doc: self, handle });
        let area = |r: &Rect| (r.x1 - r.x0) * (r.y1 - r.y0);
        Ok((0..page.object_count())
            .rev()
            .filter_map(|i| {
                let b = page.bounds(page.object(i).ok()?);
                let r = self.0.normalize(handle, b.left.into(), b.top.into(), b.right.into(), b.bottom.into());
                (!r.is_empty() && r.contains(x, y)).then_some((Target::Object(i), r))
            })
            // Un fondo que cubre la página no debe tapar lo que hay encima.
            .find(|(_, r)| area(r) < 0.9))
    }

    /// Si ese objeto de la página es un texto.
    pub fn is_text(&self, index: usize, object: usize) -> bool {
        let page = self.edit_page(index);
        page.is_ok_and(|p| p.object(object).is_ok_and(|o| matches!(p.object_type(o), OBJECT_TEXT | OBJECT_FORM)))
    }

    /// Tramos de texto de una página, separados por línea y por huecos amplios.
    pub fn spans(&self, index: usize) -> Result<Vec<TextSpan>, PdfError> {
        let text = self.text(index)?;
        let page = self.edit_page(index)?;
        let chars = page.text()?;
        let mut spans = Vec::new();
        let mut i = 0;
        while i < text.chars.len() {
            if text.chars[i].rect.is_empty() {
                i += 1;
                continue;
            }
            let mut end = text.span_end(i);
            let object = chars.object(i);
            let (style, font) = page.style(object);
            // Un cambio de fuente o de grosor corta el tramo para conservar las negritas.
            let mut seen = object;
            for (j, c) in text.chars.iter().enumerate().take(end + 1).skip(i + 1) {
                let o = chars.object(j);
                if o.is_null() || o == seen || c.rect.is_empty() {
                    continue;
                }
                seen = o;
                if page.style(o) != (style.clone(), font.clone()) {
                    end = j - 1;
                    break;
                }
            }
            let content = text.slice(i, end).replace(['\r', '\n'], "");
            if !content.trim().is_empty()
                && let Some(rect) = text.rects(i, end).into_iter().reduce(Rect::union)
            {
                spans.push(TextSpan { rect, text: content, style, font });
            }
            i = end + 1;
        }
        Ok(spans)
    }

    /// Imágenes de una página como píxeles, con su posición.
    pub fn images(&self, index: usize) -> Result<Vec<(Rect, Image)>, PdfError> {
        let page = self.edit_page(index)?;
        let mut out = Vec::new();
        for i in 0..page.object_count() {
            let object = page.object(i)?;
            let b = page.bounds(object);
            if page.object_type(object) != OBJECT_IMAGE || !is_valid(&b) {
                continue;
            }
            let rect = self.0.normalize(page.handle, b.left.into(), b.top.into(), b.right.into(), b.bottom.into());
            if let Some((data, width, height)) = page.rendered(object).or_else(|| page.bitmap(object)) {
                out.push((rect, Image::Pixels { data, width, height }));
            }
        }
        Ok(out)
    }

    /// Oculta el texto de una página en esta copia abierta, para dibujar solo el fondo.
    pub fn hide_text(&self, index: usize) -> Result<(), PdfError> {
        self.forget_page();
        let handle = self.0.page(index)?;
        let page = std::mem::ManuallyDrop::new(OpenPage { doc: self, handle });
        for i in 0..page.object_count() {
            let object = page.object(i)?;
            if page.object_type(object) == OBJECT_TEXT {
                // SAFETY: objeto de la página abierta.
                unsafe { (self.0.api.object_active)(object, 0) };
            }
        }
        Ok(())
    }

    /// El texto de la página es la capa invisible de un escaneo.
    pub fn has_hidden_text(&self, index: usize) -> Result<bool, PdfError> {
        let page = self.edit_page(index)?;
        let (mut hidden, mut seen) = (0, 0);
        for i in 0..page.object_count() {
            let object = page.object(i)?;
            if page.object_type(object) == OBJECT_TEXT {
                seen += 1;
                // SAFETY: objeto de texto de la página abierta.
                hidden += usize::from(unsafe { (self.0.api.text_get_render_mode)(object) } == INVISIBLE_TEXT);
            }
        }
        Ok(hidden * 2 > seen)
    }

    /// Cambia textos de una página por otros en el mismo sitio. En un escaneo, `covers` trae el color con que se tapa
    /// cada original. Devuelve cuántos no se pudieron cambiar, como los girados o los que están dentro de un bloque.
    ///
    /// # Errors
    ///
    /// Si la página no se puede leer o no se puede escribir en ella.
    pub fn rewrite(&self, index: usize, new: &[Written], covers: &[Rgb]) -> Result<usize, PdfError> {
        /// Coseno mínimo entre el texto y la horizontal de la página.
        const STRAIGHT: f64 = 0.99;
        let text = self.text(index)?;
        let page = self.edit_page(index)?;
        let f = page.frame()?;
        let own: Vec<Handle> = (0..page.object_count()).map(|i| page.object(i)).collect::<Result<_, _>>()?;
        // Objetos de cada texto y altura de su primer renglón, en puntos desde arriba.
        let mut old: Vec<(Vec<Handle>, Option<f64>)> = vec![(Vec::new(), None); new.len()];
        let mut is_stuck = vec![false; new.len()];
        // Un objeto con letras fuera de los textos que cambian no se puede quitar.
        let mut shared: Vec<Handle> = Vec::new();
        {
            let chars = page.text()?;
            for (i, c) in text.chars.iter().enumerate().filter(|(_, c)| !c.rect.is_empty()) {
                let object = chars.object(i);
                if object.is_null() {
                    continue;
                }
                let (x, y) = ((c.rect.x0 + c.rect.x1) / 2.0, (c.rect.y0 + c.rect.y1) / 2.0);
                let Some(at) = new.iter().position(|w| w.area.contains(x, y)) else {
                    if !shared.contains(&object) {
                        shared.push(object);
                    }
                    continue;
                };
                if old[at].0.contains(&object) {
                    continue;
                }
                let mut m = [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0];
                // SAFETY: objeto de la página abierta y matriz local.
                unsafe { (self.0.api.object_matrix)(object, &mut m) };
                let m = m.map(f64::from);
                let along = (m[0] * f.right.0 + m[1] * f.right.1) / m[0].hypot(m[1]).max(1e-9);
                is_stuck[at] |= along < STRAIGHT || !own.contains(&object);
                let base = (m[4] - f.origin.0) * f.down.0 + (m[5] - f.origin.1) * f.down.1;
                old[at].0.push(object);
                old[at].1 = Some(old[at].1.map_or(base, |b: f64| b.min(base)));
            }
        }
        for i in 0..new.len() {
            is_stuck[i] |= old[i].1.is_none() || old[i].0.iter().any(|o| shared.contains(o));
        }
        // Un objeto que comparten dos textos solo se quita si se cambian los dos.
        loop {
            let held: Vec<Handle> = (0..new.len()).filter(|&i| is_stuck[i]).flat_map(|i| old[i].0.clone()).collect();
            let more: Vec<usize> =
                (0..new.len()).filter(|&i| !is_stuck[i] && old[i].0.iter().any(|o| held.contains(o))).collect();
            if more.is_empty() {
                break;
            }
            more.into_iter().for_each(|i| is_stuck[i] = true);
        }
        let mut removed: Vec<Handle> = Vec::new();
        for (i, w) in new.iter().enumerate().filter(|(i, _)| !is_stuck[*i]) {
            for &o in &old[i].0 {
                if !removed.contains(&o) {
                    page.remove_object(o)?;
                    removed.push(o);
                }
            }
            if let Some(&color) = covers.get(i) {
                // Un poco más grande que las letras: así no asoman sus bordes.
                let (dx, dy) = (1.5 / f.size.0 as f32, 1.5 / f.size.1 as f32);
                let a = w.area;
                let area = Rect { x0: a.x0 - dx, y0: a.y0 - dy, x1: a.x1 + dx, y1: a.y1 + dy };
                page.cover(&f.rect(area), color)?;
            }
        }
        for (i, w) in new.iter().enumerate().filter(|(i, _)| !is_stuck[*i]) {
            let all: String = w.lines.iter().map(|l| l.1.as_str()).collect();
            let font = self.load_font(&w.style, &all, w.face.as_deref())?;
            let first = old[i].1.unwrap_or_default();
            // Sobre un fondo oscuro, como el de un título, la letra va en blanco.
            let ink = covers.get(i).map_or(w.style.color, |c| {
                let light = u32::from(c.0) * 3 + u32::from(c.1) * 6 + u32::from(c.2);
                if light < 1280 { Rgb(255, 255, 255) } else { Rgb(0, 0, 0) }
            });
            for (n, (x, line)) in w.lines.iter().enumerate() {
                let object = self.text_object(font.handle, w.style.size, line)?;
                page.fill(object, ink, 255);
                let y = first + f64::from(w.leading) * n as f64;
                page.place(object, f.upright(f64::from(*x) * f.size.0, y, 1.0, 1.0))?;
            }
        }
        page.generate()?;
        Ok(is_stuck.iter().filter(|s| **s).count())
    }

    /// Añade el texto reconocido como capa invisible: se puede buscar y copiar.
    pub fn add_ocr(&self, index: usize, words: &[OcrWord]) -> Result<(), PdfError> {
        let style = TextStyle { family: Family::Sans, bold: false, italic: false, size: 10.0, color: Rgb(0, 0, 0) };
        let page = self.edit_page(index)?;
        let f = page.frame()?;
        for word in words {
            // Un espacio final separa las palabras al copiar.
            let text = format!("{} ", word.text);
            let font = self.load_font(&style, &text, None)?;
            let object = self.text_object(font.handle, style.size, &text)?;
            let r = word.rect;
            let (w, h) = (f64::from(r.x1 - r.x0) * f.size.0, f64::from(r.y1 - r.y0) * f.size.1);
            let b = page.bounds(object);
            let (bw, bh) = (f64::from(b.right - b.left).max(0.1), f64::from(b.top - b.bottom).max(0.1));
            // SAFETY: objeto recién creado.
            unsafe { (self.0.api.text_render_mode)(object, INVISIBLE_TEXT) };
            page.place(object, f.upright(f64::from(r.x0) * f.size.0, f64::from(r.y1) * f.size.1, w / bw, h / bh))?;
        }
        page.generate()
    }

    /// Marcadores del documento: nivel, título y página.
    pub fn outline(&self) -> Vec<(usize, String, Option<usize>)> {
        const MAX_ITEMS: usize = 5_000;
        const MAX_DEPTH: usize = 12;
        let d = &self.0;
        let mut out = Vec::new();
        // SAFETY: documento abierto; un marcador nulo pide la raíz.
        let mut stack = vec![(0, unsafe { (d.api.bookmark_child)(d.handle, ptr::null_mut()) })];
        while let Some((level, mark)) = stack.pop() {
            if mark.is_null() || out.len() >= MAX_ITEMS {
                continue;
            }
            // SAFETY: marcador válido del documento abierto; el búfer tiene el tamaño informado.
            unsafe {
                let len = (d.api.bookmark_title)(mark, ptr::null_mut(), 0) as usize;
                let mut title = vec![0u16; len / 2 + 1];
                (d.api.bookmark_title)(mark, title.as_mut_ptr().cast(), (title.len() * 2) as c_ulong);
                let end = title.iter().position(|&c| c == 0).unwrap_or(title.len());
                let mut dest = (d.api.bookmark_dest)(d.handle, mark);
                if dest.is_null() {
                    let action = (d.api.bookmark_action)(mark);
                    if !action.is_null() {
                        dest = (d.api.action_dest)(d.handle, action);
                    }
                }
                let page = if dest.is_null() { -1 } else { (d.api.dest_page)(d.handle, dest) };
                out.push((level, String::from_utf16_lossy(&title[..end]), usize::try_from(page).ok()));
                stack.push((level, (d.api.bookmark_next)(d.handle, mark)));
                if level < MAX_DEPTH {
                    stack.push((level + 1, (d.api.bookmark_child)(d.handle, mark)));
                }
            }
        }
        out
    }

    /// Indica si hay un campo de formulario en un punto.
    pub fn form_at(&self, index: usize, at: (f32, f32)) -> Result<bool, PdfError> {
        let d = &self.0;
        if d.form.is_null() {
            return Ok(false);
        }
        let handle = d.page(index)?;
        let page = std::mem::ManuallyDrop::new(OpenPage { doc: self, handle });
        let [x, y] = page.frame()?.point(at).map(f64::from);
        // SAFETY: página y entorno de formularios abiertos.
        Ok(unsafe { (d.api.form_field_at)(d.form, handle, x, y) } >= 0)
    }

    /// Pulsa sobre un campo de formulario. Devuelve si había uno en ese punto.
    pub fn form_click(&self, index: usize, at: (f32, f32)) -> Result<bool, PdfError> {
        let d = &self.0;
        if d.form.is_null() {
            return Ok(false);
        }
        let handle = d.page(index)?;
        let page = std::mem::ManuallyDrop::new(OpenPage { doc: self, handle });
        let [x, y] = page.frame()?.point(at).map(f64::from);
        // SAFETY: página y entorno de formularios abiertos.
        unsafe {
            if (d.api.form_field_at)(d.form, handle, x, y) < 0 {
                self.form_commit();
                return Ok(false);
            }
            if d.form_page.borrow().is_none_or(|(i, _)| i != index) {
                self.form_commit();
                d.form_page.replace(d.last_page.take());
            }
            (d.api.form_down)(d.form, handle, 0, x, y);
            (d.api.form_up)(d.form, handle, 0, x, y);
        }
        Ok(true)
    }

    /// Escribe un carácter en el campo activo.
    pub fn form_char(&self, index: usize, c: u32) -> Result<(), PdfError> {
        let handle = self.0.page(index)?;
        // SAFETY: página y entorno de formularios abiertos.
        unsafe { (self.0.api.form_char)(self.0.form, handle, c as c_int, 0) };
        Ok(())
    }

    /// Envía una tecla (flechas, suprimir) al campo activo.
    pub fn form_key(&self, index: usize, key: u16) -> Result<(), PdfError> {
        let handle = self.0.page(index)?;
        // SAFETY: página y entorno de formularios abiertos.
        unsafe { (self.0.api.form_key)(self.0.form, handle, c_int::from(key), 0) };
        Ok(())
    }

    /// Confirma lo escrito en el campo activo.
    pub fn form_commit(&self) {
        if !self.0.form.is_null() {
            // SAFETY: entorno de formularios abierto.
            unsafe { (self.0.api.form_blur)(self.0.form) };
        }
        if let Some((_, page)) = self.0.form_page.take() {
            self.0.close_page(page);
        }
    }
}

/// Texto de una página abierta, para saber a qué objeto pertenece cada carácter.
struct PageChars<'page> {
    page: &'page OpenPage<'page>,
    handle: Handle,
}

impl PageChars<'_> {
    fn object(&self, index: usize) -> Handle {
        // SAFETY: página de texto abierta; PDFium valida el índice.
        c_int::try_from(index).map_or(ptr::null_mut(), |i| unsafe { (self.page.doc.0.api.text_object)(self.handle, i) })
    }
}

impl Drop for PageChars<'_> {
    fn drop(&mut self) {
        // SAFETY: abierta por `OpenPage::text`.
        unsafe { (self.page.doc.0.api.text_close)(self.handle) };
    }
}

impl OpenPage<'_> {
    fn frame(&self) -> Result<Frame, PdfError> {
        let point = |x, y| {
            let (mut px, mut py) = (0.0, 0.0);
            // SAFETY: página abierta y punteros locales.
            unsafe {
                (self.doc.0.api.device_to_page)(self.handle, 0, 0, NORMAL_SPAN, NORMAL_SPAN, 0, x, y, &mut px, &mut py)
            };
            (px, py)
        };
        let (o, r, d) = (point(0, 0), point(NORMAL_SPAN, 0), point(0, NORMAL_SPAN));
        let size = ((r.0 - o.0).hypot(r.1 - o.1), (d.0 - o.0).hypot(d.1 - o.1));
        if size.0 < 1.0 || size.1 < 1.0 {
            return Err(failed("La página tiene un tamaño no válido."));
        }
        Ok(Frame {
            origin: o,
            right: ((r.0 - o.0) / size.0, (r.1 - o.1) / size.0),
            down: ((d.0 - o.0) / size.1, (d.1 - o.1) / size.1),
            size,
        })
    }

    fn text(&self) -> Result<PageChars<'_>, PdfError> {
        // SAFETY: página abierta.
        let handle = unsafe { (self.doc.0.api.text_load)(self.handle) };
        if handle.is_null() { Err(failed("No se pudo leer el texto.")) } else { Ok(PageChars { page: self, handle }) }
    }

    /// Línea por esos puntos, en coordenadas de la página.
    fn path(&self, points: &[[f32; 2]], is_closed: bool, drawn: &Drawn) -> Result<Handle, PdfError> {
        const ROUND: c_int = 1;
        const WINDING: c_int = 2;
        let api = &self.doc.0.api;
        let first = points.first().ok_or_else(|| failed("El trazo está vacío."))?;
        // SAFETY: objeto recién creado, que pasa a quien llama; la lista de rayas vive durante la llamada.
        unsafe {
            let object = (api.path_new)(first[0], first[1]);
            if object.is_null() {
                return Err(failed("No se pudo dibujar el trazo."));
            }
            for p in &points[1..] {
                (api.path_line)(object, p[0], p[1]);
            }
            if is_closed {
                (api.path_close)(object);
            }
            let (c, alpha) = (drawn.color, drawn.alpha().into());
            (api.object_stroke)(object, c.0.into(), c.1.into(), c.2.into(), alpha);
            (api.object_stroke_width)(object, drawn.width);
            (api.object_cap)(object, ROUND);
            (api.object_join)(object, ROUND);
            if let Some((on, off)) = dashes(drawn) {
                (api.object_dash)(object, [on, off].as_ptr(), 2, 0.0);
            }
            if let Some(fill) = drawn.fill {
                self.fill(object, fill, drawn.alpha());
            }
            (api.path_mode)(object, if drawn.fill.is_some() { WINDING } else { 0 }, 1);
            Ok(object)
        }
    }

    fn create(&self, subtype: c_int, rect: &RectF) -> Result<Annot<'_>, PdfError> {
        // SAFETY: página abierta.
        let handle = unsafe { (self.doc.0.api.annot_create)(self.handle, subtype) };
        if handle.is_null() {
            return Err(failed("No se pudo crear la anotación."));
        }
        let annot = Annot { page: self, handle };
        // SAFETY: anotación abierta.
        unsafe { (self.doc.0.api.annot_flags)(handle, FLAG_PRINT) };
        annot.set_rect(rect);
        Ok(annot)
    }

    fn annot(&self, index: usize) -> Result<Annot<'_>, PdfError> {
        // SAFETY: página abierta; PDFium valida el índice.
        let handle = unsafe { (self.doc.0.api.annot_get)(self.handle, number(index)?) };
        if handle.is_null() { Err(failed("La anotación ya no existe.")) } else { Ok(Annot { page: self, handle }) }
    }

    /// Qué hay en un sello: su tipo y, si es un texto que se puede volver a editar, con qué se escribió.
    /// Medida que guarda una anotación, con sus puntos tal como están ahora.
    fn measured(&self, annot: &Annot<'_>, marker: &str) -> Option<Measured> {
        let place = |p: &[f32; 2]| {
            let r = self.doc.0.normalize(self.handle, p[0].into(), p[1].into(), p[0].into(), p[1].into());
            (r.x0, r.y0)
        };
        if !marker.starts_with("trazo|") {
            return None;
        }
        let points = annot.strokes().first()?.iter().map(place).collect();
        Measured::parse(marker, &annot.string(c"Contents"), points)
    }

    /// Hasta dónde baja la línea de texto que ocupa ese recuadro, contando las letras que bajan de su base.
    fn line_bottom(&self, r: Rect) -> Result<f32, PdfError> {
        let chars = self.text()?;
        let api = &self.doc.0.api;
        // SAFETY: página de texto abierta; cada índice está dentro de su número de letras y los datos son locales.
        unsafe {
            let mut bottom = r.y1;
            for i in 0..(api.text_count)(chars.handle) {
                let (mut left, mut right, mut low, mut top) = (0.0, 0.0, 0.0, 0.0);
                let mut loose = RectF::default();
                if (api.text_box)(chars.handle, i, &mut left, &mut right, &mut low, &mut top) == 0
                    || (api.text_loose_box)(chars.handle, i, &mut loose) == 0
                {
                    continue;
                }
                let tight = self.doc.0.normalize(self.handle, left, top, right, low);
                if !tight.is_empty() && r.contains((tight.x0 + tight.x1) / 2.0, (tight.y0 + tight.y1) / 2.0) {
                    let all = self.doc.0.normalize(
                        self.handle,
                        loose.left.into(),
                        loose.top.into(),
                        loose.right.into(),
                        loose.bottom.into(),
                    );
                    bottom = bottom.max(all.y1);
                }
            }
            Ok(bottom)
        }
    }

    fn stamp(&self, annot: &Annot<'_>, contents: &str, rect: Rect) -> (&'static str, Option<Typed>) {
        let marker = annot.string(MARKER);
        if marker == MEASURE {
            return ("Medida", None);
        }
        let size = self.frame().map_or((1.0, 1.0), |f| f.size);
        if let Some(typed) = Typed::parse(&marker, contents, rect, size) {
            return ("Texto", Some(typed));
        }
        let objects = annot.objects();
        let all = |kind| !objects.is_empty() && objects.iter().all(|o| self.object_type(*o) == kind);
        if all(OBJECT_IMAGE) {
            return (IMAGE, None);
        }
        if !all(OBJECT_TEXT) || contents.trim().is_empty() {
            return (if objects.is_empty() { "Texto o imagen" } else { "Sello" }, None);
        }
        // Escrito con una versión anterior: el tamaño se deduce del alto del recuadro.
        let (mut style, _) = self.style(objects[0]);
        let lines: Vec<String> = contents.lines().map(str::to_owned).collect();
        let height = f64::from(rect.y1 - rect.y0) * size.1;
        style.size = ((height / (lines.len() as f64 * LINE_SPACING + 0.05) * 10.0).round() / 10.0) as f32;
        let font = match style.family {
            Family::Sans => "Arial",
            Family::Serif => "Times New Roman",
            Family::Mono => "Courier New",
        };
        let flow = Flow::default();
        ("Texto", Some(Typed { at: (rect.x0, rect.y0), lines, style, font: font.to_owned(), flow }))
    }

    fn object_count(&self) -> usize {
        // SAFETY: página abierta.
        usize::try_from(unsafe { (self.doc.0.api.page_objects)(self.handle) }).unwrap_or(0)
    }

    fn object(&self, index: usize) -> Result<Handle, PdfError> {
        // SAFETY: página abierta; PDFium valida el índice.
        let object = unsafe { (self.doc.0.api.page_object)(self.handle, number(index)?) };
        if object.is_null() { Err(failed("El objeto ya no existe.")) } else { Ok(object) }
    }

    fn object_type(&self, object: Handle) -> c_int {
        // SAFETY: objeto de una página abierta.
        unsafe { (self.doc.0.api.object_type)(object) }
    }

    fn bounds(&self, object: Handle) -> RectF {
        let mut r = RectF::default();
        // SAFETY: objeto válido y punteros a campos locales.
        unsafe { (self.doc.0.api.object_bounds)(object, &mut r.left, &mut r.bottom, &mut r.right, &mut r.top) };
        r
    }

    fn fill(&self, object: Handle, c: Rgb, alpha: u8) {
        // SAFETY: objeto válido.
        unsafe { (self.doc.0.api.object_fill)(object, c.0.into(), c.1.into(), c.2.into(), alpha.into()) };
    }

    fn transform(&self, object: Handle, m: [f64; 6]) {
        // SAFETY: objeto válido.
        unsafe { (self.doc.0.api.object_transform)(object, m[0], m[1], m[2], m[3], m[4], m[5]) };
    }

    /// Transforma un objeto nuevo y lo entrega a la página.
    fn place(&self, object: Handle, matrix: [f64; 6]) -> Result<(), PdfError> {
        self.transform(object, matrix);
        // SAFETY: objeto suelto; la página pasa a ser su dueña.
        if unsafe { (self.doc.0.api.page_insert)(self.handle, object) } != 0 {
            Ok(())
        } else {
            Err(failed("No se pudo insertar el objeto."))
        }
    }

    fn remove_object(&self, object: Handle) -> Result<(), PdfError> {
        // SAFETY: si la página lo suelta, el objeto pasa a ser nuestro y se destruye una vez.
        unsafe {
            if (self.doc.0.api.page_remove)(self.handle, object) == 0 {
                return Err(failed("Este contenido está dentro de un bloque que no se puede editar."));
            }
            (self.doc.0.api.object_destroy)(object);
        }
        Ok(())
    }

    fn generate(&self) -> Result<(), PdfError> {
        // SAFETY: página abierta.
        if unsafe { (self.doc.0.api.page_generate)(self.handle) } != 0 {
            Ok(())
        } else {
            Err(failed("No se pudo actualizar la página."))
        }
    }

    /// Tapa una zona con un color liso.
    fn cover(&self, r: &RectF, color: Rgb) -> Result<(), PdfError> {
        const FILLED: c_int = 1;
        let api = &self.doc.0.api;
        // SAFETY: crea un objeto suelto, que se entrega a la página en `place`.
        let object = unsafe { (api.rect_new)(r.left, r.bottom, r.right - r.left, r.top - r.bottom) };
        if object.is_null() {
            return Err(failed("No se pudo tapar el texto original."));
        }
        // SAFETY: objeto recién creado.
        unsafe { (api.path_mode)(object, FILLED, 0) };
        self.fill(object, color, 255);
        self.place(object, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
    }

    /// Crea un objeto de imagen suelto que ocupa el cuadrado unidad.
    fn image(&self, image: &Image) -> Result<Handle, PdfError> {
        let api = &self.doc.0.api;
        // SAFETY: documento abierto.
        let object = unsafe { (api.image_new)(self.doc.0.handle) };
        if object.is_null() {
            return Err(failed("No se pudo crear la imagen."));
        }
        let result = match image {
            Image::Jpeg { data, .. } => self.set_jpeg(object, data),
            Image::Pixels { data, width, height } => self.set_pixels(object, data, *width, *height),
        };
        if let Err(e) = result {
            // SAFETY: el objeto sigue suelto y no se devuelve.
            unsafe { (api.object_destroy)(object) };
            return Err(e);
        }
        Ok(object)
    }

    fn set_pixels(&self, object: Handle, data: &[u8], width: u32, height: u32) -> Result<(), PdfError> {
        let api = &self.doc.0.api;
        let bad = || failed("La imagen no es válida.");
        let (w, h) = (c_int::try_from(width).map_err(|_| bad())?, c_int::try_from(height).map_err(|_| bad())?);
        let stride = w.checked_mul(4).ok_or_else(bad)?;
        if w == 0 || h == 0 || data.len() != stride as usize * h as usize {
            return Err(bad());
        }
        let mut page = self.handle;
        // SAFETY: `data` cubre alto por paso; PDFium solo lo lee y copia, y el bitmap se destruye aquí.
        let ok = unsafe {
            let bitmap = (api.bitmap_create)(w, h, BITMAP_BGRA, data.as_ptr().cast_mut().cast(), stride);
            if bitmap.is_null() {
                return Err(bad());
            }
            let ok = (api.image_bitmap)(&mut page, 1, object, bitmap);
            (api.bitmap_destroy)(bitmap);
            ok
        };
        if ok != 0 { Ok(()) } else { Err(bad()) }
    }

    fn set_jpeg(&self, object: Handle, data: &[u8]) -> Result<(), PdfError> {
        let len = c_ulong::try_from(data.len()).map_err(|_| failed("La imagen es demasiado grande."))?;
        let mut access = FileAccess { len, get_block: read_memory, param: (&raw const data).cast_mut().cast() };
        let mut page = self.handle;
        // SAFETY: la variante «Inline» lee todo durante la llamada; `access` y `data` siguen vivos.
        let ok = unsafe { (self.doc.0.api.image_jpeg)(&mut page, 1, object, &mut access) };
        if ok != 0 { Ok(()) } else { Err(failed("El JPEG no es válido.")) }
    }

    /// Imagen tal como se ve: con su máscara de transparencia y su orientación.
    fn rendered(&self, object: Handle) -> Option<(Vec<u8>, u32, u32)> {
        /// Lado máximo del resultado, para no agotar la memoria con imágenes enormes.
        const MAX_SIDE: f64 = 4000.0;
        let api = &self.doc.0.api;
        let mut m = [0f32; 6];
        // SAFETY: objeto de imagen de la página abierta y matriz local.
        let native = unsafe {
            if (api.object_matrix)(object, &mut m) == 0 {
                return None;
            }
            let bitmap = (api.image_get_bitmap)(object);
            if bitmap.is_null() {
                return None;
            }
            let width = (api.bitmap_width)(bitmap);
            (api.bitmap_destroy)(bitmap);
            f64::from(width)
        };
        let m = m.map(f64::from);
        let (w, h) = (m[0].hypot(m[1]), m[2].hypot(m[3]));
        if w < 0.1 || h < 0.1 {
            return None;
        }
        // PDFium dibuja a un píxel por punto: se amplía la matriz hasta la resolución original.
        let k = (native / w).min(MAX_SIDE / w.max(h)).max(1.0);
        // SAFETY: como arriba; la matriz se restaura enseguida.
        let (bitmap, turns) = unsafe {
            (api.object_transform)(object, k, 0.0, 0.0, k, 0.0, 0.0);
            let bitmap = (api.image_rendered)(self.doc.0.handle, self.handle, object);
            (api.object_transform)(object, 1.0 / k, 0.0, 0.0, 1.0 / k, 0.0, 0.0);
            (bitmap, (api.page_rotation)(self.handle))
        };
        let (mut data, mut w, mut h) = self.pixels(bitmap)?;
        for _ in 0..turns {
            data = rotate(&data, w as usize, h as usize);
            (w, h) = (h, w);
        }
        Some((data, w, h))
    }

    /// Píxeles BGRA de un objeto de imagen, sin máscara.
    fn bitmap(&self, object: Handle) -> Option<(Vec<u8>, u32, u32)> {
        // SAFETY: objeto de imagen de la página abierta.
        self.pixels(unsafe { (self.doc.0.api.image_get_bitmap)(object) })
    }

    /// Copia un bitmap de PDFium como BGRA y lo destruye.
    fn pixels(&self, bitmap: Handle) -> Option<(Vec<u8>, u32, u32)> {
        let api = &self.doc.0.api;
        // SAFETY: bitmap propio; se destruye al final y se lee dentro de sus límites.
        unsafe {
            if bitmap.is_null() {
                return None;
            }
            let (w, h) = ((api.bitmap_width)(bitmap).max(0) as usize, (api.bitmap_height)(bitmap).max(0) as usize);
            let stride = (api.bitmap_stride)(bitmap).max(0) as usize;
            let bytes = match (api.bitmap_format)(bitmap) {
                1 => 1,
                BITMAP_BGR => 3,
                BITMAP_BGRX | BITMAP_BGRA => 4,
                _ => 0,
            };
            let has_alpha = (api.bitmap_format)(bitmap) == BITMAP_BGRA;
            let buffer = (api.bitmap_buffer)(bitmap).cast::<u8>();
            let mut out = Vec::new();
            if bytes > 0 && !buffer.is_null() && stride >= w * bytes {
                out.reserve_exact(w * h * 4);
                let source = std::slice::from_raw_parts(buffer, stride * h);
                for row in source.chunks_exact(stride) {
                    for p in row[..w * bytes].chunks_exact(bytes) {
                        out.extend_from_slice(&match bytes {
                            1 => [p[0], p[0], p[0], 255],
                            3 => [p[0], p[1], p[2], 255],
                            _ => [p[0], p[1], p[2], if has_alpha { p[3] } else { 255 }],
                        });
                    }
                }
            }
            (api.bitmap_destroy)(bitmap);
            (!out.is_empty()).then_some((out, w as u32, h as u32))
        }
    }

    fn style(&self, object: Handle) -> (TextStyle, String) {
        let mut style = TextStyle { family: Family::Sans, bold: false, italic: false, size: 12.0, color: Rgb(0, 0, 0) };
        if object.is_null() {
            return (style, String::new());
        }
        let api = &self.doc.0.api;
        let mut name = [0u8; 256];
        let mut matrix = [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0];
        let (mut r, mut g, mut b, mut a) = (0, 0, 0, 0);
        // SAFETY: objeto de texto de la página abierta y punteros locales con su tamaño real.
        let (flags, weight) = unsafe {
            (api.text_size)(object, &mut style.size);
            (api.object_matrix)(object, &mut matrix);
            (api.object_get_fill)(object, &mut r, &mut g, &mut b, &mut a);
            let font = (api.text_font)(object);
            if font.is_null() {
                return (style, String::new());
            }
            (api.font_name)(font, name.as_mut_ptr().cast(), name.len() - 1);
            ((api.font_flags)(font), (api.font_weight)(font))
        };
        style.size *= matrix[2].hypot(matrix[3]);
        style.color = Rgb(r as u8, g as u8, b as u8);
        let name = CStr::from_bytes_until_nul(&name).map(CStr::to_string_lossy).unwrap_or_default();
        // «ABCDEF+Arial-Bold» es un subconjunto de «Arial-Bold».
        let name = name.split_once('+').map_or(&*name, |(_, n)| n).to_owned();
        let lower = name.to_lowercase();
        // Bits del descriptor de fuente: 1 monoespaciada, 2 con serifa, 7 cursiva.
        style.bold = weight >= 600 || lower.contains("bold") || lower.contains("black");
        style.italic = flags & 64 != 0 || lower.contains("italic") || lower.contains("oblique");
        style.family = if flags & 1 != 0 || lower.contains("courier") || lower.contains("consol") {
            Family::Mono
        } else if flags & 2 != 0 || lower.contains("times") || lower.contains("georgia") || lower.contains("cambria") {
            Family::Serif
        } else {
            Family::Sans
        };
        (style, name)
    }
}

impl Annot<'_> {
    /// Dibuja un trazo o una figura con su aspecto, y lo guarda para poder cambiarlo.
    fn draw(&self, drawn: &Drawn) -> Result<(), PdfError> {
        // PDFium no cambia el color mientras haya un dibujo hecho.
        self.drop_appearance();
        self.tint(drawn);
        // Lo que sigue al texto y las notas solo tienen color: PDFium los dibuja.
        if !matches!(self.subtype(), ANNOT_INK | ANNOT_SQUARE | ANNOT_CIRCLE) {
            return Ok(());
        }
        self.border(drawn.width);
        self.set_string(MARKER, &drawn.marker())?;
        if self.subtype() == ANNOT_INK {
            for (i, stroke) in self.strokes().iter().enumerate() {
                // La punta de una flecha no se parte.
                let dash = if i == 0 { drawn.dash } else { Dash::Solid };
                self.append(self.page.path(stroke, false, &Drawn { dash, fill: None, ..*drawn })?, SAME)?;
            }
            return Ok(());
        }
        let content = wide(&self.shape_content(drawn));
        // SAFETY: anotación abierta y contenido terminado en NUL.
        let ok = unsafe { (self.page.doc.0.api.annot_set_ap)(self.handle, 0, content.as_ptr()) };
        if ok != 0 { Ok(()) } else { Err(failed("No se pudo dibujar la figura.")) }
    }

    /// Órdenes de dibujo de un rectángulo o una elipse.
    fn shape_content(&self, drawn: &Drawn) -> String {
        /// Con esta proporción, cuatro curvas forman una elipse.
        const CURVE: f32 = 0.5523;
        let (r, w) = (self.rect(), drawn.width);
        let unit = |c: Rgb| [c.0, c.1, c.2].map(|v| format!("{:.3}", f32::from(v) / 255.0)).join(" ");
        let (x0, y0, x1, y1) = (r.left + w / 2.0, r.bottom + w / 2.0, r.right - w / 2.0, r.top - w / 2.0);
        let mut out = format!("/GS gs {} RG {w} w 1 j ", unit(drawn.color));
        if let Some(fill) = drawn.fill {
            out.push_str(&format!("{} rg ", unit(fill)));
        }
        if let Some((on, off)) = dashes(drawn) {
            out.push_str(&format!("1 J [{on} {off}] 0 d "));
        }
        if self.subtype() == ANNOT_SQUARE {
            out.push_str(&format!("{x0} {y0} {} {} re ", x1 - x0, y1 - y0));
        } else {
            let (cx, cy, rx, ry) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0);
            let (kx, ky) = (rx * CURVE, ry * CURVE);
            out.push_str(&format!(
                "{x1} {cy} m {x1} {} {} {y1} {cx} {y1} c {} {y1} {x0} {} {x0} {cy} c {x0} {} {} {y0} {cx} {y0} c \
                 {} {y0} {x1} {} {x1} {cy} c h ",
                cy + ky,
                cx + kx,
                cx - kx,
                cy + ky,
                cy - ky,
                cx - kx,
                cx + kx,
                cy - ky,
            ));
        }
        out.push(if drawn.fill.is_some() { 'B' } else { 'S' });
        out
    }

    /// Dibuja una medida: su línea o contorno, los extremos y el valor.
    fn draw_measure(&self, m: &Measured) -> Result<(), PdfError> {
        const PAD: f64 = 3.0;
        let (page, doc, w) = (self.page, self.page.doc, m.drawn.width);
        let f = page.frame()?;
        let points: Vec<[f32; 2]> = m.points.iter().map(|&p| f.point(p)).collect();
        let (first, last) = (points[0], points[points.len() - 1]);
        let style = TextStyle { family: Family::Sans, bold: true, italic: false, size: m.size, color: m.drawn.color };
        let font = doc.load_font(&style, &m.label, None)?;
        let label = doc.text_object(font.handle, m.size, &m.label)?;
        page.fill(label, m.drawn.color, 255);
        let (tw, th) = (f64::from(page.bounds(label).right) + PAD * 2.0, f64::from(m.size) + PAD * 2.0);
        let length = (last[0] - first[0]).hypot(last[1] - first[1]);
        let head = (6.0 + w * 2.5).min(length / 2.5);
        let span = |of: fn(&(f32, f32)) -> f32| {
            let all = m.points.iter().map(of);
            (all.clone().fold(f32::MAX, f32::min), all.fold(f32::MIN, f32::max))
        };
        let ((left, right), (top, bottom)) = (span(|p| p.0), span(|p| p.1));
        let middle = (f64::from(left + right) / 2.0 * f.size.0, f64::from(top + bottom) / 2.0 * f.size.1);
        // En una línea corta el valor la taparía entera: va encima.
        let is_short = !m.is_area && f64::from(length) < tw + f64::from(head) * 2.0 + 8.0;
        let lift = if is_short { th / 2.0 + f64::from(head) } else { 0.0 };
        let x = (middle.0 - tw / 2.0).clamp(0.0, (f.size.0 - tw).max(0.0));
        let y = if m.is_area {
            // Fuera de la figura, en el lado elegido; si ahí no cabe en la página, en el otro.
            let gap = f64::from(w) + PAD;
            let (above, below) = (f64::from(top) * f.size.1 - gap - th, f64::from(bottom) * f.size.1 + gap);
            let (has_above, has_below) = (above >= 0.0, below + th <= f.size.1);
            let goes_above = if m.is_above { has_above || !has_below } else { has_above && !has_below };
            if goes_above { above } else { below }
        } else {
            middle.1 - th / 2.0 - lift
        };
        let y = y.clamp(0.0, (f.size.1 - th).max(0.0));
        let corner = |x: f64, y: f64| f.point(((x / f.size.0) as f32, (y / f.size.1) as f32));
        let mut around = points.clone();
        around.extend([corner(x, y), corner(x + tw, y + th)]);
        self.drop_appearance();
        self.tint(&m.drawn);
        self.border(w);
        self.set_string(MARKER, &m.marker())?;
        self.set_string(c"Contents", &m.label)?;
        // Un área no tiene remates que sobresalgan.
        let margin = if m.is_area { w } else { w + head };
        self.set_rect(&ink_rect(&[around], margin).unwrap_or_default());
        let solid = Drawn { dash: Dash::Solid, fill: Some(m.drawn.color), ..m.drawn };
        if m.is_area {
            self.append(page.path(&points, true, &m.drawn)?, SAME)?;
        } else {
            let (ux, uy) = ((last[0] - first[0]) / length.max(0.01), (last[1] - first[1]) / length.max(0.01));
            // La línea acaba en la base de la punta, para que no asome por delante.
            let cut = if m.ends == Ends::Arrows { head * 0.8 } else { 0.0 };
            let line = [[first[0] + ux * cut, first[1] + uy * cut], [last[0] - ux * cut, last[1] - uy * cut]];
            self.append(page.path(&line, false, &Drawn { fill: None, ..m.drawn })?, SAME)?;
            for (p, side) in [(first, 1.0), (last, -1.0)] {
                let (ux, uy) = (ux * side, uy * side);
                let at = |along: f32, across: f32| [p[0] + ux * along - uy * across, p[1] + uy * along + ux * across];
                let thin = Drawn { width: 0.3, ..solid };
                match m.ends {
                    Ends::Arrows => {
                        let tip = [p, at(head, head * 0.36), at(head, -head * 0.36)];
                        self.append(page.path(&tip, true, &thin)?, SAME)?;
                    }
                    Ends::Ticks => {
                        let tick = [at(0.0, head * 0.7), at(0.0, -head * 0.7)];
                        self.append(page.path(&tick, false, &Drawn { fill: None, ..solid })?, SAME)?;
                    }
                    Ends::Dots => {
                        let r = 1.6 + w;
                        let dot: Vec<[f32; 2]> = (0..16)
                            .map(|i| (i as f32 * std::f32::consts::TAU / 16.0).sin_cos())
                            .map(|(s, c)| at(c * r, s * r))
                            .collect();
                        self.append(page.path(&dot, true, &thin)?, SAME)?;
                    }
                    Ends::Plain => {}
                }
            }
        }
        let back = doc.frame_object((tw, th), 0.1, Rgb(255, 255, 255))?;
        page.fill(back, Rgb(255, 255, 255), 235);
        // SAFETY: objeto propio, todavía suelto. El modo 1 rellena, y no se traza el contorno.
        unsafe { (doc.0.api.path_mode)(back, 1, 0) };
        self.append(back, f.upright(x, y + th, 1.0, 1.0))?;
        self.append(label, f.upright(x + PAD, y + PAD + f64::from(m.size) * 0.8, 1.0, 1.0))
    }

    /// Color, relleno y opacidad, para los visores que hacen su propio dibujo.
    fn tint(&self, drawn: &Drawn) {
        let set = |which: c_int, c: Rgb| {
            // SAFETY: anotación abierta; 0 es el color principal y 1 el de dentro.
            unsafe {
                (self.page.doc.0.api.annot_color)(
                    self.handle,
                    which,
                    c.0.into(),
                    c.1.into(),
                    c.2.into(),
                    drawn.alpha().into(),
                )
            };
        };
        set(0, drawn.color);
        if let Some(fill) = drawn.fill {
            set(1, fill);
        }
    }

    fn subtype(&self) -> c_int {
        // SAFETY: anotación abierta.
        unsafe { (self.page.doc.0.api.annot_subtype)(self.handle) }
    }

    fn rect(&self) -> RectF {
        let mut r = RectF::default();
        // SAFETY: anotación abierta y estructura local.
        unsafe { (self.page.doc.0.api.annot_rect)(self.handle, &mut r) };
        // Algunos programas guardan los lados invertidos.
        RectF {
            left: r.left.min(r.right),
            right: r.left.max(r.right),
            top: r.top.max(r.bottom),
            bottom: r.top.min(r.bottom),
        }
    }

    fn set_rect(&self, r: &RectF) {
        // SAFETY: anotación abierta y estructura viva.
        unsafe { (self.page.doc.0.api.annot_set_rect)(self.handle, r) };
    }

    fn color(&self, c: Rgb) {
        // SAFETY: anotación abierta; 0 es el color principal.
        unsafe { (self.page.doc.0.api.annot_color)(self.handle, 0, c.0.into(), c.1.into(), c.2.into(), 255) };
    }

    fn border(&self, width: f32) {
        // SAFETY: anotación abierta.
        unsafe { (self.page.doc.0.api.annot_border)(self.handle, 0.0, 0.0, width) };
    }

    fn set_string(&self, key: &CStr, value: &str) -> Result<(), PdfError> {
        let value = wide(value);
        // SAFETY: anotación abierta y cadenas terminadas en NUL.
        let ok = unsafe { (self.page.doc.0.api.annot_set_string)(self.handle, key.as_ptr(), value.as_ptr()) };
        if ok != 0 { Ok(()) } else { Err(failed("No se pudo guardar el texto de la anotación.")) }
    }

    fn string(&self, key: &CStr) -> String {
        let get = self.page.doc.0.api.annot_string;
        // SAFETY: anotación abierta; el búfer tiene el tamaño que informa la primera llamada.
        unsafe {
            let len = get(self.handle, key.as_ptr(), ptr::null_mut(), 0) as usize;
            let mut buf = vec![0u16; len / 2 + 1];
            get(self.handle, key.as_ptr(), buf.as_mut_ptr(), (buf.len() * 2) as c_ulong);
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        }
    }

    /// Objetos de su dibujo.
    fn objects(&self) -> Vec<Handle> {
        let api = &self.page.doc.0.api;
        // SAFETY: anotación abierta; los objetos le pertenecen y solo se leen mientras lo esté.
        unsafe {
            let count = (api.annot_objects)(self.handle).max(0);
            (0..count).map(|i| (api.annot_object)(self.handle, i)).filter(|o| !o.is_null()).collect()
        }
    }

    fn append(&self, object: Handle, matrix: [f64; 6]) -> Result<(), PdfError> {
        self.page.transform(object, matrix);
        // SAFETY: objeto suelto; la anotación pasa a ser su dueña.
        if unsafe { (self.page.doc.0.api.annot_append)(self.handle, object) } != 0 {
            Ok(())
        } else {
            Err(failed("No se pudo añadir el contenido."))
        }
    }

    fn drop_appearance(&self) {
        // SAFETY: anotación abierta; el nulo borra la apariencia y PDFium la regenera al dibujar.
        unsafe { (self.page.doc.0.api.annot_set_ap)(self.handle, 0, ptr::null()) };
    }

    fn set_strokes(&self, strokes: &[Vec<[f32; 2]>]) {
        for s in strokes {
            // SAFETY: anotación abierta; se pasa la longitud real de los puntos.
            unsafe { (self.page.doc.0.api.annot_ink)(self.handle, s.as_ptr(), s.len()) };
        }
    }

    fn strokes(&self) -> Vec<Vec<[f32; 2]>> {
        let api = &self.page.doc.0.api;
        // SAFETY: anotación abierta; cada búfer tiene el tamaño que informa la primera llamada.
        unsafe {
            (0..(api.annot_ink_count)(self.handle))
                .map(|i| {
                    let len = (api.annot_ink_path)(self.handle, i, ptr::null_mut(), 0);
                    let mut points = vec![[0.0f32; 2]; len as usize];
                    (api.annot_ink_path)(self.handle, i, points.as_mut_ptr(), len);
                    points
                })
                .collect()
        }
    }
}

const SAME: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Largo de las rayas y de los huecos. Los extremos son redondos: un punto es una raya sin largo.
fn dashes(drawn: &Drawn) -> Option<(f32, f32)> {
    let w = drawn.width.max(0.5);
    match drawn.dash {
        Dash::Solid => None,
        Dash::Dashed => Some((w * 2.0 + 3.0, w * 2.0 + 3.0)),
        Dash::Dotted => Some((0.01, w * 2.0 + 0.8)),
    }
}

fn apply(m: [f64; 6], [x, y]: [f32; 2]) -> [f32; 2] {
    let (x, y) = (f64::from(x), f64::from(y));
    [(m[0] * x + m[2] * y + m[4]) as f32, (m[1] * x + m[3] * y + m[5]) as f32]
}

fn ink_rect(strokes: &[Vec<[f32; 2]>], width: f32) -> Option<RectF> {
    let points = || strokes.iter().flatten();
    points().next()?;
    let min = |i: usize| points().map(|p| p[i]).fold(f32::MAX, f32::min) - width;
    let max = |i: usize| points().map(|p| p[i]).fold(f32::MIN, f32::max) + width;
    Some(RectF { left: min(0), bottom: min(1), right: max(0), top: max(1) })
}

/// Fuente estándar que todo visor de PDF trae, sin aumentar el tamaño del archivo.
fn standard_name(s: &TextStyle) -> CString {
    let name = match (s.family, s.bold, s.italic) {
        (Family::Sans, false, false) => "Helvetica",
        (Family::Sans, true, false) => "Helvetica-Bold",
        (Family::Sans, false, true) => "Helvetica-Oblique",
        (Family::Sans, true, true) => "Helvetica-BoldOblique",
        (Family::Serif, false, false) => "Times-Roman",
        (Family::Serif, true, false) => "Times-Bold",
        (Family::Serif, false, true) => "Times-Italic",
        (Family::Serif, true, true) => "Times-BoldItalic",
        (Family::Mono, false, false) => "Courier",
        (Family::Mono, true, false) => "Courier-Bold",
        (Family::Mono, false, true) => "Courier-Oblique",
        (Family::Mono, true, true) => "Courier-BoldOblique",
    };
    CString::new(name).expect("los nombres son constantes sin NUL")
}

/// # Safety
/// Solo la llama PDFium, con `param` apuntando a un `&[u8]` vivo y un búfer de `size` bytes.
unsafe extern "C" fn read_memory(param: *mut c_void, pos: c_ulong, buf: *mut u8, size: c_ulong) -> c_int {
    // SAFETY: lo garantiza `OpenPage::set_jpeg`.
    let data: &[u8] = unsafe { *param.cast::<&[u8]>() };
    match data.get(pos as usize..pos as usize + size as usize) {
        Some(block) => {
            // SAFETY: PDFium garantiza `size` bytes escribibles.
            unsafe { ptr::copy_nonoverlapping(block.as_ptr(), buf, block.len()) };
            1
        }
        None => 0,
    }
}

/// Gira una imagen BGRA 90° en sentido horario.
fn rotate(data: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for x in 0..w {
        for y in (0..h).rev() {
            out.extend_from_slice(&data[(y * w + x) * 4..][..4]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::pdfium::{Purpose, Region, TEST_LOCK, test_dll};

    const W: i32 = 595;
    const H: i32 = 842;

    fn library() -> Library {
        Library::load(&test_dll()).expect("pdfium.dll está en vendor")
    }

    fn fixture(library: &Library) -> Document {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        library.open(&path, None).expect("el PDF es válido")
    }

    fn reopen(library: &Library, doc: &Document) -> Document {
        library.open_bytes(doc.to_bytes().expect("se guarda"), None).expect("se reabre")
    }

    fn draw(doc: &Document, page: usize) -> Vec<u32> {
        let (w, h) = doc.page_size(page).map(|(w, h)| (w.round() as i32, h.round() as i32)).expect("existe");
        doc.render(Region { page, full: (w, h), x: 0, y: 0, w, h, rotation: 0 }, Purpose::Screen).expect("se dibuja")
    }

    /// Rectángulo 0..1 que contiene todos los píxeles distintos.
    fn difference(a: &[u32], b: &[u32], width: usize) -> Option<Rect> {
        let height = a.len() / width;
        a.iter().zip(b).enumerate().filter(|(_, (a, b))| (*a ^ *b) & 0xFF_FFFF != 0).fold(
            None,
            |r: Option<Rect>, (i, _)| {
                let (x, y) = ((i % width) as f32 / width as f32, (i / width) as f32 / height as f32);
                let p = Rect { x0: x, y0: y, x1: x + 1.0 / width as f32, y1: y + 1.0 / height as f32 };
                Some(r.map_or(p, |r| r.union(p)))
            },
        )
    }

    fn inside(inner: Rect, outer: Rect) -> bool {
        const SLACK: f32 = 0.012;
        inner.x0 >= outer.x0 - SLACK
            && inner.y0 >= outer.y0 - SLACK
            && inner.x1 <= outer.x1 + SLACK
            && inner.y1 <= outer.y1 + SLACK
    }

    fn red_square() -> Image {
        Image::Pixels { data: [0u8, 0, 255, 255].repeat(16), width: 4, height: 4 }
    }

    fn style(size: f32) -> TextStyle {
        TextStyle { family: Family::Sans, bold: false, italic: false, size, color: Rgb(200, 0, 0) }
    }

    const AREA: Rect = Rect { x0: 0.55, y0: 0.55, x1: 0.8, y1: 0.65 };

    #[test]
    fn annotations_appear_where_asked_and_survive_saving() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let blue = Rgb(0, 80, 220);
        let zigzag = vec![vec![(0.56, 0.56), (0.7, 0.64), (0.79, 0.56)]];
        let mut cases = vec![
            Edit::Ink { page: 0, strokes: zigzag, drawn: Drawn::plain(blue, 2.0) },
            Edit::Shape { page: 0, kind: Shape::Rectangle, rect: AREA, drawn: Drawn::plain(blue, 2.0) },
            Edit::Shape { page: 0, kind: Shape::Ellipse, rect: AREA, drawn: Drawn::plain(blue, 2.0) },
            Edit::Note { page: 0, at: (AREA.x0, AREA.y0), text: "Revisión: ñandú".into(), color: Rgb(255, 210, 0) },
            Edit::Text {
                page: 0,
                at: (AREA.x0, AREA.y0),
                lines: vec!["Año".into(), "nuevo".into()],
                style: style(14.0),
                frame: None,
            },
            Edit::Image { page: 0, rect: AREA, image: red_square() },
            Edit::Seal {
                pages: vec![0],
                at: ((AREA.x0 + AREA.x1) / 2.0, (AREA.y0 + AREA.y1) / 2.0),
                seal: Seal {
                    title: "RECIBIDO".into(),
                    lines: vec!["Mesa de Partes".into(), "N.º 12".into()],
                    color: blue,
                },
            },
        ];
        for kind in [Markup::Highlight, Markup::Underline, Markup::Squiggly, Markup::StrikeOut] {
            cases.push(Edit::Markup { page: 0, kind, rects: vec![AREA], color: Rgb(255, 210, 0) });
        }
        for edit in cases {
            let doc = fixture(&library);
            let before = draw(&doc, 0);
            doc.apply(&edit).expect("se aplica");
            let saved = reopen(&library, &doc);
            for d in [&doc, &saved] {
                let area = difference(&before, &draw(d, 0), W as usize).unwrap_or_else(|| panic!("no se ve: {edit:?}"));
                assert!(inside(area, AREA), "fuera de sitio: {area:?} en {edit:?}");
                assert_eq!(d.annotations(0).expect("hay anotaciones").len(), 1, "{edit:?}");
            }
            // Al borrarla, la página queda idéntica.
            saved
                .apply(&Edit::Delete { page: 0, target: Target::Annot(saved.annotations(0).expect("hay")[0].index) })
                .expect("se borra");
            assert_eq!(difference(&before, &draw(&saved, 0), W as usize), None, "quedaron restos: {edit:?}");
        }
    }

    #[test]
    fn stamps_and_ink_move_and_resize() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let target = Rect { x0: 0.1, y0: 0.8, x1: 0.35, y1: 0.95 };
        for edit in [
            Edit::Image { page: 0, rect: AREA, image: red_square() },
            Edit::Text {
                page: 0,
                at: (AREA.x0, AREA.y0),
                lines: vec!["Mover".into()],
                style: style(14.0),
                frame: None,
            },
            Edit::Ink {
                page: 0,
                strokes: vec![vec![(0.56, 0.56), (0.79, 0.64)]],
                drawn: Drawn::plain(Rgb(0, 0, 200), 2.0),
            },
            Edit::Shape { page: 0, kind: Shape::Ellipse, rect: AREA, drawn: Drawn::plain(Rgb(0, 0, 200), 2.0) },
        ] {
            let doc = fixture(&library);
            let before = draw(&doc, 0);
            doc.apply(&edit).expect("se aplica");
            draw(&doc, 0);
            let (picked, _) =
                doc.pick(0, (0.6, 0.565)).expect("se consulta").unwrap_or_else(|| panic!("no se encontró {edit:?}"));
            doc.apply(&Edit::Move { page: 0, target: picked, rect: target }).expect("se mueve");
            let area = difference(&before, &draw(&reopen(&library, &doc), 0), W as usize)
                .unwrap_or_else(|| panic!("no se ve {edit:?}"));
            assert!(inside(area, target), "{area:?} en {edit:?}");
            assert!(area.x1 - area.x0 > 0.18, "no creció: {area:?} en {edit:?}");
        }
    }

    #[test]
    fn typed_text_can_be_edited_again() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let only = |doc: &Document, page| {
            let mut all = doc.annotations(page).expect("se leen");
            assert_eq!(all.len(), 1, "{all:?}");
            all.remove(0)
        };
        // La página 1 está girada.
        for (page, font, bold, italic) in [
            (0, "Arial", false, false),
            (0, "Verdana", true, false),
            (1, "Georgia", false, true),
            (0, "Tahoma", true, true),
        ] {
            let doc = fixture(&library);
            let before = draw(&doc, page);
            let typed = Typed {
                at: (0.55, 0.55),
                lines: vec!["Áñ gj;".into(), String::new(), "fin".into()],
                style: TextStyle { bold, italic, ..style(16.0) },
                font: font.into(),
                flow: Flow::default(),
            };
            doc.apply(&Edit::Typed { page, typed: typed.clone(), frame: None }).expect("se escribe");
            let doc = reopen(&library, &doc);
            let a = only(&doc, page);
            let read = a.typed.clone().expect("se puede editar");
            assert_eq!(
                (a.kind, &read.lines, &read.style, &read.font),
                ("Texto", &typed.lines, &typed.style, &typed.font)
            );
            assert!((read.at.0 - 0.55).abs() < 0.001 && (read.at.1 - 0.55).abs() < 0.001, "{:?}", read.at);
            let width = doc.page_size(page).expect("existe").0.round() as usize;
            let seen = difference(&before, &draw(&doc, page), width).expect("se ve");
            assert!(inside(seen, a.rect) && seen.x1 - seen.x0 > 0.04, "{font}: {seen:?} en {:?}", a.rect);

            // Al agrandarlo crece la letra, y al reescribirlo igual queda en el mismo sitio.
            let (w, h) = (a.rect.x1 - a.rect.x0, a.rect.y1 - a.rect.y0);
            let rect = Rect { x0: 0.1, y0: 0.5, x1: 0.1 + w * 2.0, y1: 0.5 + h * 2.0 };
            doc.apply(&Edit::Move { page, target: Target::Annot(a.index), rect }).expect("se mueve");
            let a = only(&doc, page);
            let again = *a.typed.expect("se puede editar");
            assert!((again.style.size - 32.0).abs() < 0.3, "{again:?}");
            doc.apply(&Edit::Delete { page, target: Target::Annot(a.index) }).expect("se borra");
            doc.apply(&Edit::Typed { page, typed: again, frame: None }).expect("se escribe");
            let new = only(&doc, page).rect;
            assert!((new.x0 - rect.x0).abs() < 0.005 && (new.y1 - rect.y1).abs() < 0.01, "{new:?} y {rect:?}");
        }
    }

    /// El formato de párrafo se ve, no se sale de su cuadro y se vuelve a leer igual.
    #[test]
    fn paragraphs_keep_their_format() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let text = "• Se comunica que la oficina atenderá solo por la mañana hasta nuevo aviso y sin excepción alguna.";
        let ends = |flow: Flow, page: usize| {
            let doc = fixture(&library);
            let blank = doc.page_count();
            doc.apply(&Edit::InsertBlank { at: blank }).expect("se añade");
            let page = if page == 0 { blank } else { page };
            let before = draw(&doc, page);
            let typed = Typed {
                at: (0.2, 0.3),
                lines: vec![text.into(), "fin".into()],
                style: style(12.0),
                font: "Arial".into(),
                flow,
            };
            doc.apply(&Edit::Typed { page, typed: typed.clone(), frame: None }).expect("se escribe");
            let doc = reopen(&library, &doc);
            let info = doc.annotations(page).expect("se leen").pop().expect("está");
            let read = *info.typed.expect("se puede editar");
            assert_eq!((&read.lines, read.flow), (&typed.lines, flow));
            let after = draw(&doc, page);
            let width = doc.page_size(page).expect("existe").0.round() as usize;
            let seen = difference(&before, &after, width).expect("se ve");
            assert!(inside(seen, info.rect), "{flow:?}: {seen:?} en {:?}", info.rect);
            (seen, after, info.rect, width)
        };
        let plain = Flow { width: Some(200.0), ..Flow::default() };
        for page in [0, 1] {
            let (left, bare, area, width) = ends(plain, page);
            assert!((left.x0 - area.x0).abs() < 0.01 && area.y1 - area.y0 > 0.05, "se reparte en renglones: {area:?}");
            let (right, ..) = ends(Flow { flush: Flush::Right, ..plain }, page);
            assert!(right.x1 > left.x1, "llega al borde: {right:?} y {left:?}");
            let (both, ..) = ends(Flow { flush: Flush::Justify, ..plain }, page);
            assert!((both.x1 - right.x1).abs() < 0.006 && (both.x0 - left.x0).abs() < 0.006, "{both:?}");
            let (tall, ..) = ends(Flow { spacing: 2.0, ..plain }, page);
            assert!(tall.y1 - tall.y0 > (left.y1 - left.y0) * 1.6, "{tall:?}");
            for flow in [Flow { underline: true, ..plain }, Flow { strike: true, ..plain }] {
                // Se compara con lo mismo sin raya: el tachado cruza las letras y apenas pinta donde no había nada.
                let line = difference(&bare, &ends(flow, page).1, width).expect("la raya se ve");
                assert!(line.x0 - left.x0 < 0.02 && left.x1 - line.x1 < 0.02, "a todo lo largo: {line:?} y {left:?}");
            }
            ends(Flow { flush: Flush::Center, underline: true, strike: true, spacing: 1.5, width: None }, page);
        }
    }

    #[test]
    fn inserted_elements_know_what_they_are() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        let clear = Image::Pixels { data: [[0u8, 0, 255, 255], [0; 4]].concat().repeat(200), width: 20, height: 20 };
        let seal = Seal { title: "RECIBIDO".into(), lines: vec!["Mesa".into()], color: Rgb(0, 0, 200) };
        let ink = |at: f32| vec![vec![(0.1, at), (0.3, at + 0.05)]];
        for edit in [
            Edit::Image { page: 0, rect: AREA, image: clear },
            Edit::Seal { pages: vec![0], at: (0.3, 0.7), seal },
            Edit::Measure {
                page: 0,
                measured: Measured {
                    points: vec![(0.2, 0.8), (0.8, 0.8)],
                    is_area: false,
                    label: "3 m".into(),
                    ends: Ends::Arrows,
                    scale: Scale::default(),
                    drawn: Drawn::plain(Rgb(0, 0, 0), 1.0),
                    size: MEASURE_SIZE,
                    is_above: false,
                },
                replaces: None,
            },
            Edit::Ink { page: 0, strokes: ink(0.9), drawn: Drawn::plain(Rgb(0, 0, 200), 1.0) },
        ] {
            doc.apply(&edit).expect("se aplica");
        }
        let doc = reopen(&library, &doc);
        let all = doc.annotations(0).expect("se leen");
        let kinds: Vec<_> = all.iter().map(|a| a.kind).collect();
        assert_eq!(kinds, [IMAGE, "Sello", "Medida", "Dibujo"]);
        let Image::Pixels { data, width, height } = doc.annot_image(0, all[0].index).expect("se lee") else {
            panic!("no es un JPEG")
        };
        assert!(width >= 20 && height >= 20);
        let (solid, clear) =
            (data.chunks(4).filter(|p| p[3] > 200).count(), data.chunks(4).filter(|p| p[3] < 50).count());
        assert!(solid > data.len() / 16 && clear > data.len() / 16, "conserva la transparencia: {solid} y {clear}");
        assert!(doc.annot_image(0, all[1].index).is_err());

        let before = draw(&doc, 0);
        let drawn = Drawn::plain(Rgb(220, 0, 0), 3.0);
        let edit = Edit::Restyle { page: 0, annot: all[3].index, drawn };
        doc.apply(&edit).expect("cambia el color");
        let after = draw(&reopen(&library, &doc), 0);
        let seen = difference(&before, &after, W as usize).expect("se ve");
        assert!(inside(seen, all[3].rect), "{seen:?}");
        assert!(after.iter().any(|p| p & 0xFF_FFFF == 0xDC_0000), "quedó rojo");
    }

    #[test]
    fn drawings_keep_their_look_and_can_be_changed() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let ink = |doc: &Document, before: &[u32]| {
            let after = draw(doc, 0);
            after.iter().zip(before).filter(|(a, b)| a != b).count()
        };
        let blue = Drawn::plain(Rgb(0, 0, 200), 3.0);
        let strokes = vec![vec![(0.56, 0.6), (0.79, 0.6)]];
        for kind in [None, Some(Shape::Rectangle), Some(Shape::Ellipse)] {
            let mut amounts = Vec::new();
            let looks = [
                blue,
                Drawn { dash: Dash::Dashed, ..blue },
                Drawn { opacity: 40, ..blue },
                Drawn { fill: Some(Rgb(255, 255, 0)), ..blue },
            ];
            for drawn in looks {
                let doc = fixture(&library);
                let before = draw(&doc, 0);
                let edit = match kind {
                    None => Edit::Ink { page: 0, strokes: strokes.clone(), drawn: blue },
                    Some(kind) => Edit::Shape { page: 0, kind, rect: AREA, drawn: blue },
                };
                doc.apply(&edit).expect("se dibuja");
                let last = |d: &Document| d.annotations(0).expect("se leen").pop().expect("hay una");
                doc.apply(&Edit::Restyle { page: 0, annot: last(&doc).index, drawn }).expect("se cambia");
                let doc = reopen(&library, &doc);
                assert_eq!(last(&doc).drawn, Some(drawn), "{kind:?}");
                let pixels = draw(&doc, 0);
                let is_solid = pixels.contains(&0xFF00_00C8) || pixels.contains(&0x0000_00C8);
                assert_eq!(is_solid, drawn.opacity == 100, "{kind:?} {drawn:?}");
                amounts.push(ink(&doc, &before));
                // Al moverla conserva su aspecto.
                let moved = Rect { x0: 0.1, y0: 0.8, x1: 0.4, y1: 0.9 };
                let target = Target::Annot(last(&doc).index);
                doc.apply(&Edit::Move { page: 0, target, rect: moved }).expect("se mueve");
                let found = last(&reopen(&library, &doc));
                assert!(found.drawn == Some(drawn) && (found.rect.x0 - 0.1).abs() < 0.01, "{kind:?} {found:?}");
            }
            assert!(amounts[1] < amounts[0] * 9 / 10, "la discontinua tiene huecos: {kind:?} {amounts:?}");
            assert_eq!(kind.is_some(), amounts[3] > amounts[0] * 2, "el relleno se ve: {kind:?} {amounts:?}");
        }
    }

    #[test]
    fn measures_are_one_thing_and_open_again() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let drawn = Drawn { dash: Dash::Dotted, ..Drawn::plain(Rgb(200, 0, 0), 1.5) };
        let distance = vec![(0.2, 0.7), (0.7, 0.75)];
        let area = vec![(0.2, 0.6), (0.6, 0.6), (0.4, 0.8)];
        for page in [0, 1] {
            for (points, is_area) in [(distance.clone(), false), (area.clone(), true)] {
                let doc = fixture(&library);
                let count = doc.annotations(page).expect("se leen").len();
                let scale = Scale { ratio: 2.5, unit: 2 };
                let measured = Measured {
                    points,
                    is_area,
                    label: "2,98 cm".into(),
                    ends: Ends::Ticks,
                    scale,
                    drawn,
                    size: 24.0,
                    is_above: false,
                };
                let add = |replaces| Edit::Measure { page, measured: measured.clone(), replaces };
                doc.apply(&add(None)).expect("se añade");
                let doc = reopen(&library, &doc);
                let all = doc.annotations(page).expect("se leen");
                assert_eq!((all.len(), all[count].kind), (count + 1, "Medida"));
                let read = all[count].measured.as_deref().expect("se lee");
                let near = |a: &(f32, f32), b: &(f32, f32)| (a.0 - b.0).abs() < 0.002 && (a.1 - b.1).abs() < 0.002;
                assert!(read.points.iter().zip(&measured.points).all(|(a, b)| near(a, b)), "{read:?}");
                assert_eq!(Measured { points: measured.points.clone(), ..read.clone() }, measured);
                doc.apply(&add(Some(all[count].index))).expect("se sustituye");
                assert_eq!(doc.annotations(page).expect("se leen").len(), count + 1);
            }
        }
    }

    /// El valor de un área va en el lado elegido, o en el otro si no cabe en la página, y nunca tapa la figura.
    #[test]
    fn area_values_stay_off_the_outline() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        for page in [0, 1] {
            for (top, is_above, is_below) in
                [(0.5, false, true), (0.5, true, false), (0.9, false, false), (0.01, true, true)]
            {
                let doc = fixture(&library);
                let points = vec![(0.4, top), (0.5, top + 0.02), (0.45, top + 0.09)];
                let measured = Measured {
                    points,
                    is_area: true,
                    label: "A = 0,78 cm² · P = 4,78 cm".into(),
                    ends: Ends::Plain,
                    scale: Scale { ratio: 1.0, unit: 0 },
                    drawn: Drawn::plain(Rgb(200, 0, 0), 1.5),
                    size: 24.0,
                    is_above,
                };
                doc.apply(&Edit::Measure { page, measured, replaces: None }).expect("se añade");
                let info = doc.annotations(page).expect("se leen").pop().expect("está");
                assert_eq!(info.measured.expect("se lee").is_above, is_above);
                let rect = info.rect;
                let (over, under) = (top - rect.y0, rect.y1 - (top + 0.09));
                let (near, far) = if is_below { (over, under) } else { (under, over) };
                assert!(near < 0.015 && far > 0.03, "{page} {top}: {rect:?}");
            }
        }
    }

    /// La línea va por debajo de las letras, también en una palabra sin letras que bajen.
    #[test]
    fn underlines_go_below_the_letters() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        for kind in [Markup::Underline, Markup::Squiggly] {
            let doc = fixture(&library);
            let text = doc.text(0).expect("hay texto");
            let (a, _) = text.find("Línea 3")[0];
            let word = text.rects(a, a + 4)[0];
            let before = draw(&doc, 0);
            doc.apply(&Edit::Markup { page: 0, kind, rects: vec![word], color: Rgb(255, 0, 0) }).expect("se aplica");
            let seen = difference(&before, &draw(&doc, 0), W as usize).expect("se ve");
            assert!(seen.y0 >= word.y1 - 0.001 && seen.y1 < word.y1 + 0.012, "{kind:?} {seen:?} {word:?}");
        }
    }

    #[test]
    fn text_is_upright_on_rotated_pages() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        let before = draw(&doc, 1);
        doc.apply(&Edit::Text {
            page: 1,
            at: (0.4, 0.5),
            lines: vec!["Texto horizontal".into()],
            style: style(14.0),
            frame: None,
        })
        .expect("se aplica");
        let r = difference(&before, &draw(&doc, 1), H as usize).expect("se ve");
        assert!((r.x1 - r.x0) * H as f32 > 4.0 * (r.y1 - r.y0) * W as f32, "{r:?}");
        assert!(r.x0 > 0.39 && r.y0 > 0.49, "{r:?}");
    }

    #[test]
    fn edits_existing_lines() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        let text = doc.text(0).expect("hay texto");
        let start = text.find("Línea 3")[0].0;
        let info = doc.line_info(0, start + 10).expect("hay línea");
        assert_eq!(info.text, "Línea 3: texto de ejemplo para seleccionar y copiar.");
        let edit = Edit::ReplaceLine {
            page: 0,
            first: info.first,
            last: info.last,
            text: "Línea cambiada con ¿signos?".into(),
            font: None,
            style: None,
        };
        doc.apply(&edit).expect("se aplica");
        let doc = reopen(&library, &doc);
        let after = doc.text(0).expect("hay texto");
        let hit = after.find("Línea cambiada con ¿signos?");
        assert_eq!(hit.len(), 1, "{}", after.slice(0, 9999));
        let r = after.rects(hit[0].0, hit[0].1)[0];
        assert!((r.y0 - info.rect.y0).abs() < 0.01 && (r.x0 - info.rect.x0).abs() < 0.01, "{r:?} {:?}", info.rect);
        assert!(after.find("Línea 3:").is_empty() && after.find("Línea 4:").len() == 1);
        // Con otro aspecto: más grande, roja y en negrita, en el mismo sitio.
        let line = doc.line_info(0, hit[0].0).expect("hay línea");
        let style = TextStyle { size: line.style.size * 1.5, bold: true, color: Rgb(200, 0, 0), ..line.style.clone() };
        let face = crate::fonts::face("Georgia", true, false, true).expect("viene con Windows");
        let (first, last, text) = (line.first, line.last, line.text.clone());
        let edit = Edit::ReplaceLine { page: 0, first, last, text, font: Some(face.data), style: Some(style.clone()) };
        doc.apply(&edit).expect("se aplica");
        let doc = reopen(&library, &doc);
        let new = doc.line_info(0, doc.text(0).expect("hay texto").find("Línea cambiada")[0].0).expect("hay línea");
        assert!((new.style.size - style.size).abs() < 0.1 && new.style.color == style.color, "{:?}", new.style);
        assert!(new.font.contains("Georgia") && new.style.bold, "{} {:?}", new.font, new.style);
        assert!((new.rect.x0 - line.rect.x0).abs() < 0.01 && new.rect.x1 > line.rect.x1, "{:?}", new.rect);
    }

    #[test]
    fn manages_pages() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        doc.apply(&Edit::InsertBlank { at: 1 }).expect("inserta");
        doc.apply(&Edit::MovePages { pages: vec![3], to: 0 }).expect("mueve");
        doc.apply(&Edit::InsertPdf { at: 4, data: doc.to_bytes().expect("se guarda") }).expect("fusiona");
        assert_eq!(doc.page_count(), 8);
        doc.apply(&Edit::DeletePages(vec![7, 6, 5, 4])).expect("elimina");
        let (w, h) = doc.page_size(0).expect("existe");
        doc.apply(&Edit::RotatePages(vec![0])).expect("gira");
        doc.apply(&Edit::Watermark { text: "BORRADOR".into(), color: Rgb(200, 0, 0), opacity: 60 }).expect("marca");
        doc.apply(&Edit::NumberPages(Numbers::default())).expect("numera");
        let doc = reopen(&library, &doc);
        assert_eq!(doc.page_size(0), Some((h, w)));
        assert!(doc.text(0).expect("texto").slice(0, 999).contains("Tercera"));
        for i in 0..4 {
            let t = doc.text(i).expect("texto");
            assert!(!t.find("BORRADOR").is_empty() && !t.find(&format!("{} / 4", i + 1)).is_empty(), "página {i}");
        }
        assert!(doc.apply(&Edit::DeletePages(vec![0, 1, 2, 3])).is_err());
    }

    #[test]
    fn moves_several_pages_together() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        doc.apply(&Edit::InsertPdf { at: 3, data: doc.to_bytes().expect("se guarda") }).expect("duplica");
        doc.apply(&Edit::NumberPages(Numbers::default())).expect("numera");
        let order = |doc: &Document| -> Vec<usize> {
            let was = |i| (1..=6).find(|n| !doc.text(i).expect("texto").find(&format!("{n} / 6")).is_empty());
            (0..6).map(|i| was(i).expect("está numerada")).collect()
        };
        assert_eq!(order(&doc), [1, 2, 3, 4, 5, 6]);
        doc.apply(&Edit::MovePages { pages: vec![1, 4], to: 3 }).expect("mueve");
        assert_eq!(order(&reopen(&library, &doc)), [1, 3, 4, 2, 5, 6]);
        doc.apply(&Edit::MovePages { pages: vec![4, 5], to: 0 }).expect("mueve");
        assert_eq!(order(&reopen(&library, &doc)), [5, 6, 1, 3, 4, 2]);
        assert!(doc.apply(&Edit::MovePages { pages: vec![0, 9], to: 0 }).is_err());
    }

    #[test]
    fn fills_forms_flattens_and_adds_ocr_text() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        let field = (0.35, 0.239);
        assert!(!doc.form_click(0, (0.8, 0.9)).expect("se consulta"));
        assert!(doc.form_click(0, field).expect("se consulta"));
        for c in "XYZ ".chars() {
            doc.form_char(0, c as u32).expect("escribe");
        }
        doc.form_commit();
        doc.apply(&Edit::Flatten).expect("aplana");
        let doc = reopen(&library, &doc);
        let text = doc.text(0).expect("texto").slice(0, 9999);
        assert!(text.contains("XYZ"), "{text}");

        let before = draw(&doc, 2);
        let word = OcrWord { rect: Rect { x0: 0.2, y0: 0.5, x1: 0.4, y1: 0.52 }, text: "Reconocido".into() };
        doc.add_ocr(2, &[word]).expect("añade");
        let doc = reopen(&library, &doc);
        assert_eq!(difference(&before, &draw(&doc, 2), W as usize), None, "la capa debe ser invisible");
        let text = doc.text(2).expect("texto");
        let hit = text.find("reconocido")[0];
        let r = text.rects(hit.0, hit.1)[0];
        assert!((r.x0 - 0.2).abs() < 0.02 && (r.x1 - 0.4).abs() < 0.03 && (r.y1 - 0.52).abs() < 0.02, "{r:?}");
    }

    /// Todos los alfabetos que ofrece el reconocimiento deben poder buscarse después.
    #[test]
    fn ocr_text_keeps_every_offered_alphabet() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        let words = ["Привет", "Ελλάδα", "Україна", "Tiếng", "Việt", "Čeština", "Ğüzel", "Łódź", "Română"];
        let placed: Vec<OcrWord> = words
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let y = 0.05 + i as f32 * 0.05;
                OcrWord { rect: Rect { x0: 0.2, y0: y, x1: 0.4, y1: y + 0.02 }, text: (*text).into() }
            })
            .collect();
        doc.add_ocr(2, &placed).expect("añade");
        let doc = reopen(&library, &doc);
        let text = doc.text(2).expect("texto");
        let lost: Vec<_> = words.iter().filter(|w| text.find(w).is_empty()).collect();
        assert!(lost.is_empty(), "no se encuentran {lost:?} en {}", text.slice(0, 999));
    }

    #[test]
    fn converts_images_and_reads_spans() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = library.images_to_pdf([red_square(), red_square()]).expect("se crea");
        let doc = reopen(&library, &doc);
        assert_eq!(doc.page_count(), 2);
        assert_eq!(doc.images(0).expect("hay imagen").len(), 1);
        assert_eq!(draw(&doc, 1)[W as usize * 300 + 300] & 0xFF_FFFF, 0xFF_0000);

        // La transparencia y el tamaño original se conservan.
        let half =
            Image::Pixels { data: [[0u8, 0, 255, 255], [0, 0, 0, 0]].concat().repeat(800), width: 40, height: 40 };
        let doc = library.images_to_pdf([half]).expect("se crea");
        let doc = reopen(&library, &doc);
        let Image::Pixels { data, width, .. } = &doc.images(0).expect("hay imagen")[0].1 else {
            panic!("no son píxeles")
        };
        assert!(*width >= 40);
        let alpha: Vec<u8> = data.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        assert!(alpha.contains(&0) && alpha.contains(&255), "se perdió la transparencia");

        let two = [[1u8; 4], [2; 4]].concat();
        assert_eq!(rotate(&two, 1, 2), [[2u8; 4], [1; 4]].concat());

        let doc = fixture(&library);
        let spans = doc.spans(0).expect("hay texto");
        let title = spans.iter().find(|s| s.text.contains("Análisis")).expect("hay título");
        assert_eq!(title.text, "Análisis clínico");
        assert!((title.style.size - 22.0).abs() < 0.1, "{title:?}");
        assert_eq!(spans.iter().find(|s| s.text.contains("Enlace")).map(|s| s.style.color), Some(Rgb(0, 0, 255)));
    }

    #[test]
    fn folios_follow_the_order_and_the_place() {
        assert_eq!(Folio::parse(" Folio 000125 "), Some(("Folio ".into(), 125, 6)));
        assert_eq!(Folio::parse("7"), Some((String::new(), 7, 1)));
        assert_eq!(Folio::parse("sin número"), None);
        assert_eq!(Folio::parse("99999999999"), None);
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        for (place, descending, wanted) in [
            (Place::TopRight, true, ["000127", "000126", "000125"]),
            (Place::BottomCenter, false, ["000125", "000126", "000127"]),
        ] {
            let doc = library.open(&path, None).expect("el PDF es válido");
            let folio = Folio {
                prefix: String::new(),
                first: 125,
                digits: 6,
                place,
                descending,
                in_words: true,
                ..Folio::default()
            };
            doc.apply(&Edit::Folio(folio)).expect("folia");
            // La página 2 está girada: el folio debe quedar igual de derecho y en el mismo sitio.
            for (page, number) in wanted.iter().enumerate() {
                let text = doc.text(page).expect("texto");
                let found = text.find(number);
                assert_eq!(found.len(), 1, "página {page}");
                let r = text.rects(found[0].0, found[0].1)[0];
                assert!(r.x1 - r.x0 > r.y1 - r.y0, "{r:?}");
                match place {
                    Place::TopRight => assert!(r.x0 > 0.85 && r.x1 < 1.0 && r.y1 < 0.08, "{r:?}"),
                    _ => assert!((r.x0 + r.x1 - 1.0).abs() < 0.02 && r.y0 > 0.9 && r.y1 < 1.0, "{r:?}"),
                }
            }
            assert!(!doc.text(0).expect("texto").find("ciento veinti").is_empty(), "falta el número en letras");
        }
    }

    #[test]
    fn numbers_come_in_many_styles() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let base = Numbers { first: 4, ..Numbers::default() };
        for (numbers, wanted) in [
            (base, "4 / 6"),
            (Numbers { around: Around::PageTotal, ..base }, "Página 4 de 6"),
            (Numbers { around: Around::Dashes, numerals: Numerals::Roman, ..base }, "- IV -"),
            (Numbers { around: Around::Total, numerals: Numerals::Letters, ..base }, "d de f"),
            (Numbers { around: Around::Page, numerals: Numerals::SmallRoman, ..base }, "Página iv"),
        ] {
            for (place, x, y) in
                [(Place::TopCenter, 0.5, 0.0), (Place::BottomLeft, 0.0, 1.0), (Place::TopRight, 1.0, 0.0)]
            {
                let doc = fixture(&library);
                doc.apply(&Edit::NumberPages(Numbers { place, ..numbers })).expect("numera");
                let text = doc.text(0).expect("texto");
                let found = text.find(wanted);
                assert_eq!(found.len(), 1, "{wanted}");
                let r = text.rects(found[0].0, found[0].1)[0];
                assert!(((r.x0 + r.x1) / 2.0 - x).abs() < 0.15 && (r.y0 - y).abs() < 0.08, "{place:?} {r:?}");
            }
        }
        let doc = fixture(&library);
        doc.apply(&Edit::NumberPages(Numbers { skips_first: true, ..base })).expect("numera");
        assert!(doc.text(0).expect("texto").find("4 / 6").is_empty());
        assert_eq!(doc.text(1).expect("texto").find("5 / 6").len(), 1, "la carátula cuenta");
        let doc = fixture(&library);
        let folio = Folio {
            first: 7,
            numerals: Numerals::Roman,
            around: Around::Total,
            prefix: "Folio ".into(),
            size: 16,
            place: Place::BottomLeft,
            ..Folio::default()
        };
        doc.apply(&Edit::Folio(folio)).expect("folia");
        assert_eq!(doc.text(2).expect("texto").find("Folio IX de IX").len(), 1);
    }

    #[test]
    fn header_and_footer_fill_their_data_on_every_page() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        let band = Band {
            header: "Oficina de Archivo".into(),
            footer: "Hoja {pagina} de {paginas}".into(),
            align: Align::Right,
            skips_first: true,
        };
        doc.apply(&Edit::Band(band)).expect("añade");
        let doc = reopen(&library, &doc);
        let total = doc.page_count();
        assert!(doc.text(0).expect("texto").find("Oficina de Archivo").is_empty(), "la primera se omite");
        // También en la página girada, derecho y en su sitio.
        for page in 1..total {
            let text = doc.text(page).expect("texto");
            for (what, is_top) in
                [("Oficina de Archivo".to_owned(), true), (format!("Hoja {} de {total}", page + 1), false)]
            {
                let hit = text.find(&what);
                assert_eq!(hit.len(), 1, "{what} en la página {page}");
                let r = text.rects(hit[0].0, hit[0].1)[0];
                assert!(r.x1 > 0.85 && r.x1 < 1.0 && if is_top { r.y1 < 0.08 } else { r.y0 > 0.92 }, "{r:?}");
            }
        }
    }

    #[test]
    fn replaces_text_everywhere_it_appears() {
        let _guard = TEST_LOCK.lock();
        let library = library();
        let doc = fixture(&library);
        let count = |doc: &Document, what: &str| -> usize {
            (0..doc.page_count()).map(|p| doc.text(p).expect("texto").find(what).len()).sum()
        };
        let before = count(&doc, "página");
        assert!(before > 0, "el documento de prueba contiene la palabra");
        let (seen, done) = doc.replace_text("página", "hoja", false).expect("reemplaza");
        assert_eq!((seen, done), (before, before));
        let doc = reopen(&library, &doc);
        assert_eq!(count(&doc, "página"), 0);
        assert!(count(&doc, "hoja") >= before);
        // Sin coincidencias no cambia nada, y al distinguir mayúsculas «HOJA» no es «hoja».
        assert_eq!(doc.replace_text("no aparece", "x", false).expect("busca"), (0, 0));
        assert_eq!(doc.replace_text("HOJA", "x", true).expect("busca"), (0, 0));
    }

    /// Las páginas copiadas deben seguir vivas cuando su documento de origen ya se cerró.
    #[test]
    fn copied_pages_outlive_their_source() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&crate::pdfium::test_dll()).expect("PDFium carga");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let doc = library.open(&path, None).expect("se abre");
        let count = doc.page_count();
        let data = std::fs::read(&path).expect("se lee");
        doc.apply(&Edit::InsertPdf { at: 0, data }).expect("inserta");
        doc.apply(&Edit::NumberPages(Numbers::default())).expect("numera");
        for page in 0..count * 2 {
            assert!(!doc.text(page).expect("texto").chars.is_empty());
            let region = doc.region_at(page, 40.0).expect("hay página");
            doc.render(region, crate::pdfium::Purpose::Screen).expect("se dibuja");
        }
    }

    /// Una página girada debe verse igual al ponerla junto a otra en una hoja.
    #[test]
    fn per_sheet_keeps_the_rotation() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&crate::pdfium::test_dll()).expect("PDFium carga");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        // Ancho entre alto de la zona con tinta, dentro de las columnas dadas.
        let shape = |doc: &Document, from: f32, to: f32| {
            let region = doc.region_at(0, 100.0).expect("hay página");
            let pixels = doc.render(region, crate::pdfium::Purpose::Print).expect("se dibuja");
            let (w, columns) = (region.w as usize, (region.w as f32 * from) as usize..(region.w as f32 * to) as usize);
            let is_ink = |i: &usize| pixels[*i] & 0xFF < 128 && columns.contains(&(i % w));
            let ink: Vec<usize> = (0..pixels.len()).filter(is_ink).collect();
            let xs = ink.iter().map(|i| i % w);
            let (left, right) = (xs.clone().min().expect("hay tinta"), xs.max().expect("hay tinta"));
            (right - left) as f32 / (ink[ink.len() - 1] / w - ink[0] / w) as f32
        };
        for turned in [false, true] {
            let doc = library.open(&path, None).expect("se abre");
            doc.apply(&Edit::DeletePages((1..doc.page_count()).collect())).expect("deja una");
            if turned {
                doc.apply(&Edit::RotatePages(vec![0])).expect("gira");
            }
            let expected = shape(&doc, 0.0, 1.0);
            let sheet = doc.per_sheet(&library, 4).expect("se crea");
            let found = shape(&sheet, 0.0, 0.5);
            assert!((found / expected - 1.0).abs() < 0.1, "girada: {turned}, {found} y {expected}");
        }
    }
}
