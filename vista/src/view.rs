//! Ventana que muestra las páginas una debajo de otra, al ancho del panel.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DEFAULT_GUI_FONT, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX,
    DT_WORDBREAK, DrawTextW, EndPaint, GetStockObject, HDC, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject,
    SetBkMode, SetTextColor, StretchDIBits, TRANSPARENT,
};
use windows::Win32::UI::Controls::SetScrollInfo;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect, GetScrollInfo, GetWindowLongPtrW,
    IDC_ARROW, LoadCursorW, RegisterClassW, SB_BOTTOM, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP,
    SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP, SB_VERT, SCROLLINFO, SIF_ALL, SIF_DISABLENOSCROLL, SIF_TRACKPOS,
    SetWindowLongPtrW, WINDOW_EX_STYLE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
    WM_PRINTCLIENT, WM_SIZE, WM_VSCROLL, WNDCLASSW, WS_CHILD, WS_VISIBLE, WS_VSCROLL,
};
use windows_core::{Result, w};

use crate::pdf::{Document, Place};

/// Separación entre páginas y con los bordes.
const GAP: i32 = 10;
const BACK: u32 = 0x00E4_E7EC;
const WHITE: u32 = 0x00FF_FFFF;
/// Texto sobre el fondo, con contraste de 13:1.
const INK: COLORREF = COLORREF(0x0027_1F1B);
const LINE: i32 = 48;

struct View {
    /// `None` si no se puede mostrar: se explica en la ventana.
    doc: Option<Document>,
    scroll: Cell<i32>,
    pixels: RefCell<Vec<u32>>,
}

impl View {
    /// Dónde va cada página sin desplazar, y el alto total.
    fn layout(&self, width: i32) -> (Vec<Place>, i32) {
        let w = (width - GAP * 2).max(1);
        let mut y = GAP;
        let sizes = self.doc.iter().flat_map(|d| &d.sizes);
        let places = sizes.map(|&(pw, ph)| {
            let h = ((w as f32 * ph / pw) as i32).clamp(1, 1 << 16);
            let place = Place { x: GAP, y, w, h };
            y = y.saturating_add(h + GAP);
            place
        });
        (places.collect(), y)
    }

    fn paint(&self, hwnd: HWND, dc: HDC) {
        let (w, h) = client(hwnd);
        let (Some(doc), true) = (&self.doc, w > 0 && h > 0) else {
            if self.doc.is_none() {
                explain(hwnd, dc);
            }
            return;
        };
        let mut pixels = self.pixels.borrow_mut();
        pixels.clear();
        pixels.resize(w as usize * h as usize, BACK);
        for (i, mut at) in self.layout(w).0.into_iter().enumerate() {
            at.y = at.y.saturating_sub(self.scroll.get());
            if at.y >= h || at.y + at.h <= 0 {
                continue;
            }
            for y in at.y.max(0)..(at.y + at.h).min(h) {
                let start = y as usize * w as usize + at.x.min(w) as usize;
                pixels[start..start + at.w.min(w - at.x.min(w)) as usize].fill(WHITE);
            }
            doc.draw(i, &mut pixels, (w, h), at);
        }
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        // SAFETY: los píxeles cubren el tamaño declarado en la cabecera.
        unsafe {
            StretchDIBits(dc, 0, 0, w, h, 0, 0, w, h, Some(pixels.as_ptr().cast()), &info, DIB_RGB_COLORS, SRCCOPY);
        }
    }

    fn scroll_to(&self, hwnd: HWND, y: i32) {
        let (w, h) = client(hwnd);
        let total = self.layout(w).1;
        let y = y.clamp(0, (total - h).max(0));
        self.scroll.set(y);
        let info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            // Siempre a la vista: al ocultarse cambiaría el ancho, y con él el alto, sin fin.
            fMask: SIF_ALL | SIF_DISABLENOSCROLL,
            nMax: total - 1,
            nPage: h.max(0) as u32,
            nPos: y,
            ..Default::default()
        };
        // SAFETY: ventana propia y estructura local.
        unsafe {
            SetScrollInfo(hwnd, SB_VERT, &info, true);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

fn client(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    // SAFETY: estructura local; si falla queda en cero.
    let _ = unsafe { GetClientRect(hwnd, &mut r) };
    (r.right, r.bottom)
}

fn explain(hwnd: HWND, dc: HDC) {
    let (w, h) = client(hwnd);
    let mut r = RECT { left: 12, top: h / 3, right: w - 12, bottom: h };
    let mut text: Vec<u16> =
        "Sin vista previa: el archivo pide contraseña o está dañado. Ábrelo con RustPDF para verlo."
            .encode_utf16()
            .collect();
    // SAFETY: contexto de dibujo válido durante la llamada; la fuente es de Windows y no se libera.
    unsafe {
        let old = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, INK);
        DrawTextW(dc, &mut text, &mut r, DT_CENTER | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(dc, old);
    }
}

/// Crea la vista dentro de la ventana que da Windows.
pub fn create(parent: HWND, r: RECT, instance: HINSTANCE, doc: Option<Document>) -> Result<HWND> {
    let class = w!("RustPDFVista");
    let view = Box::into_raw(Box::new(View { doc, scroll: Cell::new(0), pixels: RefCell::default() }));
    // SAFETY: `view` pasa a la ventana, que la libera en WM_NCDESTROY; si no llega a crearse, se libera aquí.
    unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let background = windows::Win32::Graphics::Gdi::CreateSolidBrush(COLORREF(0x00EC_E7E4));
        // Si ya estaba registrada, sirve la anterior.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class,
            hCursor: cursor,
            hbrBackground: background,
            ..Default::default()
        });
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let created = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Vista previa del PDF"),
            WS_CHILD | WS_VISIBLE | WS_VSCROLL,
            r.left,
            r.top,
            w,
            h,
            Some(parent),
            None,
            Some(instance),
            Some(view.cast()),
        );
        if created.is_err() && !TAKEN.replace(false) {
            drop(Box::from_raw(view));
        }
        TAKEN.set(false);
        created
    }
}

thread_local! {
    /// La ventana que se está creando ya se hizo cargo de su estado.
    static TAKEN: Cell<bool> = const { Cell::new(false) };
}

/// # Safety
/// Solo la llama Windows, con los parámetros de cada mensaje.
unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: el puntero guardado sale de `create` y vale hasta WM_NCDESTROY, que lo retira antes de liberarlo.
    unsafe {
        if message == WM_NCCREATE {
            let create = lp.0 as *const CREATESTRUCTW;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*create).lpCreateParams as isize);
            TAKEN.set(true);
            return DefWindowProcW(hwnd, message, wp, lp);
        }
        let view = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut View;
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !view.is_null() {
                drop(Box::from_raw(view));
            }
            return DefWindowProcW(hwnd, message, wp, lp);
        }
        let Some(view) = view.as_ref() else { return DefWindowProcW(hwnd, message, wp, lp) };
        let (now, page) = (view.scroll.get(), (client(hwnd).1 - LINE).max(LINE));
        let low = (wp.0 & 0xFFFF) as i32;
        let target = match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                view.paint(hwnd, dc);
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_PRINTCLIENT => {
                view.paint(hwnd, HDC(wp.0 as *mut _));
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let _ = SetFocus(Some(hwnd));
                return LRESULT(0);
            }
            WM_SIZE => now,
            WM_MOUSEWHEEL => now - i32::from((wp.0 >> 16) as u16 as i16) * LINE * 3 / 120,
            WM_KEYDOWN if low == i32::from(VK_DOWN.0) => now + LINE,
            WM_KEYDOWN if low == i32::from(VK_UP.0) => now - LINE,
            WM_KEYDOWN if low == i32::from(VK_NEXT.0) || low == i32::from(VK_SPACE.0) => now + page,
            WM_KEYDOWN if low == i32::from(VK_PRIOR.0) => now - page,
            WM_KEYDOWN if low == i32::from(VK_HOME.0) => 0,
            WM_KEYDOWN if low == i32::from(VK_END.0) => i32::MAX,
            WM_VSCROLL if low == SB_LINEDOWN.0 => now + LINE,
            WM_VSCROLL if low == SB_LINEUP.0 => now - LINE,
            WM_VSCROLL if low == SB_PAGEDOWN.0 => now + page,
            WM_VSCROLL if low == SB_PAGEUP.0 => now - page,
            WM_VSCROLL if low == SB_TOP.0 => 0,
            WM_VSCROLL if low == SB_BOTTOM.0 => i32::MAX,
            WM_VSCROLL if low == SB_THUMBTRACK.0 || low == SB_THUMBPOSITION.0 => {
                let size = size_of::<SCROLLINFO>() as u32;
                let mut info = SCROLLINFO { cbSize: size, fMask: SIF_TRACKPOS, ..Default::default() };
                if GetScrollInfo(hwnd, SB_VERT, &mut info).is_err() {
                    return LRESULT(0);
                }
                info.nTrackPos
            }
            _ => return DefWindowProcW(hwnd, message, wp, lp),
        };
        view.scroll_to(hwnd, target);
        LRESULT(0)
    }
}
