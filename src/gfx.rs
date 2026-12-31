//! Dibujo de la interfaz: formas suavizadas con GDI+ y texto con GDI.

use std::ptr;

use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CLEARTYPE_QUALITY, COLORONCOLOR, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, FillRect, GetTextExtentPoint32W, GetTextFaceW, GetTextMetricsW,
    HALFTONE, HBITMAP, HDC, HFONT, HGDIOBJ, IntersectClipRect, SRCCOPY, SelectClipRgn, SelectObject, SetBkMode,
    SetStretchBltMode, SetTextColor, StretchDIBits, TEXTMETRICW, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    CombineModeReplace, DashCapRound, FillModeAlternate, FlushIntentionSync, GdipAddPathArcI, GdipAddPathEllipse,
    GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush,
    GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDrawLines, GdipDrawPath, GdipFillPath, GdipFlush,
    GdipSetClipRectI, GdipSetPenLineCap197819, GdipSetPenLineJoin, GdipSetSmoothingMode, GdiplusStartup,
    GdiplusStartupInput, GpGraphics, GpPath, GpPen, GpSolidFill, LineCapRound, LineJoinRound, PointF,
    SmoothingModeAntiAlias, UnitPixel,
};

use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DestroyIcon, DrawIconEx, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
};

use crate::i18n::tr;
use crate::print::bitmap_info;
use crate::theme::{Color, colorref};
use crate::wide;

/// Prepara GDI+ para todo el proceso.
pub fn start() {
    let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
    let mut token = 0usize;
    // SAFETY: punteros locales. No se apaga: Windows libera todo al terminar el proceso.
    unsafe { GdiplusStartup(&mut token, &input, ptr::null_mut()) };
}

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn inset(r: RECT, d: i32) -> RECT {
    RECT { left: r.left + d, top: r.top + d, right: r.right - d, bottom: r.bottom - d }
}

pub fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub fn font(name: &str, height: i32, weight: i32) -> HFONT {
    styled_font(name, height, weight, false)
}

pub fn styled_font(name: &str, height: i32, weight: i32, italic: bool) -> HFONT {
    ruled_font(name, height, weight, italic, (false, false))
}

/// Como [`styled_font`], con subrayado o tachado.
pub fn ruled_font(name: &str, height: i32, weight: i32, italic: bool, (under, strike): (bool, bool)) -> HFONT {
    let (under, strike) = (under.into(), strike.into());
    let (name, italic) = (wide(name), italic.into());
    // SAFETY: `name` termina en NUL y vive durante la llamada.
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            italic,
            under,
            strike,
            1,
            0,
            0,
            CLEARTYPE_QUALITY.into(),
            0,
            name.as_ptr(),
        )
    }
}

/// Distancia de lo alto de una línea a la base de la letra, en píxeles.
pub fn ascent(font: HFONT) -> i32 {
    let mut m = TEXTMETRICW::default();
    // SAFETY: el contexto temporal y la selección se deshacen aquí mismo.
    unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        let old = SelectObject(dc, font);
        GetTextMetricsW(dc, &mut m);
        SelectObject(dc, old);
        DeleteDC(dc);
    }
    m.tmAscent
}

/// Fuente de iconos: la de Windows 11 o, si falta, la de Windows 10.
pub fn icon_font(height: i32) -> HFONT {
    const NEW: &str = "Segoe Fluent Icons";
    let candidate = font(NEW, height, 400);
    let mut face = [0u16; 64];
    // SAFETY: el contexto temporal y la selección se deshacen aquí mismo.
    let n = unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        let old = SelectObject(dc, candidate);
        let n = GetTextFaceW(dc, face.len() as i32, face.as_mut_ptr());
        SelectObject(dc, old);
        DeleteDC(dc);
        n
    };
    // La longitud incluye el NUL final.
    if String::from_utf16_lossy(&face[..(n.max(1) - 1) as usize]) == NEW {
        return candidate;
    }
    // SAFETY: fuente recién creada y sin seleccionar.
    unsafe { DeleteObject(candidate) };
    font("Segoe MDL2 Assets", height, 400)
}

/// Mide un texto ya traducido, fuera del lienzo: en una línea o repartido en el ancho dado.
fn measured(font: HFONT, text: &str, width: Option<i32>) -> (i32, i32) {
    if text.is_empty() {
        return (0, 0);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut r = RECT { right: width.unwrap_or(0), ..RECT::default() };
    let format = if width.is_some() { DT_WORDBREAK } else { DT_SINGLELINE };
    // SAFETY: el contexto temporal y la selección se deshacen aquí mismo; la longitud acompaña al puntero.
    unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        let old = SelectObject(dc, font);
        DrawTextW(dc, units.as_ptr(), units.len() as i32, &mut r, format | DT_NOPREFIX | DT_CALCRECT);
        SelectObject(dc, old);
        DeleteDC(dc);
    }
    (r.right, r.bottom)
}

pub fn text_width(font: HFONT, text: &str) -> i32 {
    measured(font, &tr(text), None).0
}

/// Ancho de un texto que no es del programa.
pub fn plain_width(font: HFONT, text: &str) -> i32 {
    measured(font, text, None).0
}

pub fn text_height(font: HFONT, text: &str, width: i32) -> i32 {
    plain_height(font, &tr(text), width)
}

/// Alto de un texto que no es del programa, repartido en el ancho dado.
pub fn plain_height(font: HFONT, text: &str, width: i32) -> i32 {
    measured(font, text, Some(width)).1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    /// Varias líneas desde arriba.
    Wrap,
}

/// Lienzo en memoria que se copia de una vez a la ventana.
pub struct Canvas {
    target: HDC,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    g: *mut GpGraphics,
    /// Lo que se dibuja y se muestra.
    zone: RECT,
}

impl Canvas {
    /// `target` debe seguir abierto hasta soltar el lienzo.
    pub fn new(target: HDC, w: i32, h: i32) -> Self {
        Self::within(target, (w, h), RECT { left: 0, top: 0, right: w, bottom: h })
    }

    /// Lienzo de ese tamaño en el que solo se dibuja, y solo se muestra, una zona.
    pub fn within(target: HDC, (w, h): (i32, i32), zone: RECT) -> Self {
        // SAFETY: los objetos creados se liberan en `Drop`.
        unsafe {
            let dc = CreateCompatibleDC(target);
            let bitmap = CreateCompatibleBitmap(target, w, h);
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT as i32);
            let mut g = ptr::null_mut();
            GdipCreateFromHDC(dc, &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let c = Self { target, dc, bitmap, old, g, zone };
            c.limit(zone);
            c
        }
    }

    pub fn fill(&self, r: RECT, color: Color) {
        // SAFETY: contexto propio; la brocha se libera aquí mismo.
        unsafe {
            let brush = CreateSolidBrush(colorref(color));
            FillRect(self.dc, &r, brush);
            DeleteObject(brush);
        }
    }

    /// Rellena con transparencia (0 a 255).
    pub fn tint(&self, r: RECT, color: Color, alpha: u8) {
        self.path(|p| add_round(p, r, 0), Some((color, alpha)), None);
    }

    pub fn round(&self, r: RECT, radius: i32, fill: Option<Color>, border: Option<Color>) {
        // Medio píxel de borde queda fuera: se recorta para que no lo tape el vecino.
        let r = if border.is_some() { RECT { right: r.right - 1, bottom: r.bottom - 1, ..r } } else { r };
        self.path(|p| add_round(p, r, radius), fill.map(|c| (c, 255)), border.map(|c| (c, 1.0)));
    }

    pub fn ellipse(&self, r: RECT, fill: Option<Color>, border: Option<(Color, f32)>) {
        let (x, y) = (r.left as f32, r.top as f32);
        let (w, h) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
        // SAFETY: `path` entrega un trazado válido.
        let add = |p| unsafe {
            GdipAddPathEllipse(p, x, y, w, h);
        };
        self.path(add, fill.map(|c| (c, 255)), border);
    }

    /// Sombra suave alrededor de un recuadro, algo caída. `strength` es su opacidad máxima.
    pub fn shadow(&self, r: RECT, radius: i32, size: i32, strength: u8) {
        const LAYERS: i32 = 8;
        // Las capas se superponen: cada una aporta una parte y el borde se desvanece.
        let alpha = (i32::from(strength) / LAYERS).max(1) as u8;
        for i in (1..=LAYERS).rev() {
            let d = (size * i / LAYERS).max(1);
            let drop = size / 4;
            let layer = RECT { top: r.top + drop, bottom: r.bottom + drop, ..r };
            self.path(|p| add_round(p, inset(layer, -d), radius + d), Some((0x0A_1020, alpha)), None);
        }
    }

    /// Contorno con esquinas redondeadas.
    pub fn ring(&self, r: RECT, radius: i32, color: Color, width: f32) {
        self.path(|p| add_round(p, r, radius), None, Some((color, width)));
    }

    pub fn outline(&self, r: RECT, color: Color, width: f32) {
        self.path(|p| add_round(p, r, 0), None, Some((color, width)));
    }

    fn path(&self, add: impl FnOnce(*mut GpPath), fill: Option<(Color, u8)>, border: Option<(Color, f32)>) {
        // SAFETY: cada objeto de GDI+ se crea, se usa y se libera aquí.
        unsafe {
            let mut path = ptr::null_mut();
            GdipCreatePath(FillModeAlternate, &mut path);
            add(path);
            if let Some((color, alpha)) = fill {
                let mut brush: *mut GpSolidFill = ptr::null_mut();
                GdipCreateSolidFill(u32::from(alpha) << 24 | color, &mut brush);
                GdipFillPath(self.g, brush.cast(), path);
                GdipDeleteBrush(brush.cast());
            }
            if let Some((color, width)) = border {
                let pen = pen(color, width);
                GdipDrawPath(self.g, pen, path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(path);
            GdipFlush(self.g, FlushIntentionSync);
        }
    }

    pub fn line(&self, points: &[(f32, f32)], color: Color, width: f32) {
        if points.len() < 2 {
            return;
        }
        let points: Vec<PointF> = points.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
        // SAFETY: la lista vive durante la llamada; la pluma se libera aquí.
        unsafe {
            let pen = pen(color, width);
            GdipDrawLines(self.g, pen, points.as_ptr(), points.len() as i32);
            GdipDeletePen(pen);
            GdipFlush(self.g, FlushIntentionSync);
        }
    }

    /// Escribe un texto del programa en el idioma elegido.
    pub fn text(&self, font: HFONT, text: &str, r: RECT, color: Color, align: Align) {
        self.plain(font, &tr(text), r, color, align);
    }

    /// Escribe un texto tal cual: nombres de archivo y demás datos de la persona.
    pub fn plain(&self, font: HFONT, text: &str, mut r: RECT, color: Color, align: Align) {
        if text.is_empty() {
            // Un `Vec` vacío da un puntero que `DrawTextW` lee aunque la longitud sea cero.
            return;
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        let format = match align {
            Align::Left => DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            Align::Center => DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            Align::Wrap => DT_LEFT | DT_WORDBREAK,
        };
        // SAFETY: contexto y fuente válidos; la longitud acompaña al puntero y se restaura la fuente.
        unsafe {
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, colorref(color));
            DrawTextW(self.dc, units.as_ptr(), units.len() as i32, &mut r, format | DT_NOPREFIX | DT_END_ELLIPSIS);
            SelectObject(self.dc, old);
        }
    }

    pub fn measure(&self, font: HFONT, text: &str) -> i32 {
        let units: Vec<u16> = tr(text).encode_utf16().collect();
        let mut size = SIZE::default();
        if units.is_empty() {
            return 0;
        }
        // SAFETY: contexto y fuente válidos; la fuente original se restaura.
        unsafe {
            let old = SelectObject(self.dc, font);
            GetTextExtentPoint32W(self.dc, units.as_ptr(), units.len() as i32, &mut size);
            SelectObject(self.dc, old);
        }
        size.cx
    }

    /// El logo del programa: el icono 1 que incrusta `build.rs`.
    pub fn logo(&self, r: RECT) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        // SAFETY: el icono sale del propio ejecutable, se comprueba y se libera tras dibujarlo.
        unsafe {
            let module = GetModuleHandleW(ptr::null());
            let icon = LoadImageW(module, ptr::without_provenance(1), IMAGE_ICON, w, h, LR_DEFAULTCOLOR);
            if !icon.is_null() {
                DrawIconEx(self.dc, r.left, r.top, icon, w, h, 0, ptr::null_mut(), DI_NORMAL);
                DestroyIcon(icon);
            }
        }
    }

    /// Dibuja píxeles BGRX estirados al destino. `smooth` cuida la calidad al reducir.
    pub fn image(&self, pixels: &[u32], (w, h): (i32, i32), dest: RECT, smooth: bool) {
        if pixels.len() < w.max(0) as usize * h.max(0) as usize {
            return;
        }
        let info = bitmap_info(w, h);
        // SAFETY: `pixels` tiene al menos w*h píxeles de 32 bits, como indica `info`.
        unsafe {
            SetStretchBltMode(self.dc, if smooth { HALFTONE } else { COLORONCOLOR });
            StretchDIBits(
                self.dc,
                dest.left,
                dest.top,
                dest.right - dest.left,
                dest.bottom - dest.top,
                0,
                0,
                w,
                h,
                pixels.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }

    /// Limita el dibujo a una zona mientras se ejecuta `draw`.
    pub fn clipped(&self, r: RECT, draw: impl FnOnce()) {
        let z = self.zone;
        let (left, top) = (r.left.max(z.left), r.top.max(z.top));
        self.limit(RECT { left, top, right: r.right.min(z.right).max(left), bottom: r.bottom.min(z.bottom).max(top) });
        draw();
        self.limit(z);
    }

    fn limit(&self, r: RECT) {
        // SAFETY: contexto y gráficos propios.
        unsafe {
            SelectClipRgn(self.dc, ptr::null_mut());
            IntersectClipRect(self.dc, r.left, r.top, r.right, r.bottom);
            GdipSetClipRectI(self.g, r.left, r.top, r.right - r.left, r.bottom - r.top, CombineModeReplace);
        }
    }

    pub fn present(&self) {
        // SAFETY: ambos contextos siguen abiertos.
        let z = self.zone;
        unsafe {
            BitBlt(self.target, z.left, z.top, z.right - z.left, z.bottom - z.top, self.dc, z.left, z.top, SRCCOPY)
        };
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: objetos creados en `new`; se restaura el original antes de borrar.
        unsafe {
            GdipDeleteGraphics(self.g);
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn pen(color: Color, width: f32) -> *mut GpPen {
    let mut pen = ptr::null_mut();
    // SAFETY: quien llama libera la pluma.
    unsafe {
        GdipCreatePen1(0xFF00_0000 | color, width, UnitPixel, &mut pen);
        GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapRound);
        GdipSetPenLineJoin(pen, LineJoinRound);
    }
    pen
}

fn add_round(path: *mut GpPath, r: RECT, radius: i32) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    // Un arco de 1 píxel equivale a una esquina recta.
    let d = (radius * 2).min(w).min(h).max(1);
    // SAFETY: trazado válido creado por `Canvas::path`.
    unsafe {
        GdipAddPathArcI(path, r.left, r.top, d, d, 180.0, 90.0);
        GdipAddPathArcI(path, r.right - d, r.top, d, d, 270.0, 90.0);
        GdipAddPathArcI(path, r.right - d, r.bottom - d, d, d, 0.0, 90.0);
        GdipAddPathArcI(path, r.left, r.bottom - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
    }
}
