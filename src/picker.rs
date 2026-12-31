//! Lista de fuentes: una ventana pequeña con buscador y una muestra de cada letra.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::{ptr, thread};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, DeleteObject, EndPaint, GetMonitorInfoW, HBRUSH, HDC, HFONT,
    InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, OffsetViewportOrgEx, PAINTSTRUCT,
    RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SetBkColor, SetTextColor, SetViewportOrgEx,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_SETCUEBANNER, ODS_SELECTED, SetWindowTheme, WM_MOUSELEAVE};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, SetFocus, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EN_CHANGE, ES_AUTOHSCROLL,
    GW_OWNER, GetClientRect, GetMessageW, GetWindow, GetWindowTextW, IDC_ARROW, IsWindow, LB_ADDSTRING, LB_ERR,
    LB_GETCURSEL, LB_GETITEMRECT, LB_GETTOPINDEX, LB_ITEMFROMPOINT, LB_RESETCONTENT, LB_SETCURSEL, LB_SETITEMHEIGHT,
    LB_SETTOPINDEX, LBS_HASSTRINGS, LBS_NOINTEGRALHEIGHT, LBS_OWNERDRAWFIXED, LoadCursorW, MSG, PostMessageW,
    PostQuitMessage, RegisterClassExW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SendMessageW, ShowWindow, TranslateMessage,
    WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_DRAWITEM, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN,
    WM_PAINT, WM_RBUTTONDOWN, WM_SETFONT, WM_SETREDRAW, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_POPUP, WS_VISIBLE,
    WS_VSCROLL,
};

use crate::gfx::{self, Align, Canvas, inset, rect};
use crate::i18n::tr;
use crate::theme::{Theme, colorref, mix};
use crate::wide;

/// Fuentes que se ven a la vez.
const ROWS: i32 = 8;
const ROW_H: i32 = 30;
const WIDTH: i32 = 330;
/// Alto del buscador y del pie.
const HEAD_H: i32 = 54;
const FOOT_H: i32 = 30;
/// Hay una muestra lista: lleva su fuente.
const WM_SAMPLE: u32 = WM_APP + 1;
/// Hay que volver a dar el teclado al buscador.
const WM_REFOCUS: u32 = WM_APP + 2;
const SAMPLE: &str = "AaBbÑñ 123";

struct State {
    names: Vec<String>,
    /// Las que coinciden con lo escrito.
    shown: Vec<usize>,
    current: Option<usize>,
    samples: Arc<Samples>,
    /// Muestras ya pedidas.
    asked: HashSet<usize>,
    fonts: [HFONT; 3],
    theme: Theme,
    dpi: i32,
    field: HBRUSH,
    back: HBRUSH,
    search: HWND,
    list: HWND,
    chosen: Option<usize>,
    /// El botón del ratón se pulsó dentro de la lista: soltarlo elige.
    is_pressed: bool,
    is_done: bool,
}

/// Muestras de las fuentes que llegan a verse. Las prepara otro hilo: leer una del disco puede tardar, y mientras
/// tanto la lista debe responder.
#[derive(Default)]
struct Samples {
    pending: Mutex<Pending>,
    wakes: Condvar,
    ready: Mutex<HashMap<usize, isize>>,
}

#[derive(Default)]
struct Pending {
    rows: Vec<usize>,
    is_closed: bool,
}

impl Samples {
    fn start(names: Vec<String>, height: i32, window: HWND) -> Arc<Self> {
        let (samples, window) = (Arc::new(Self::default()), window as isize);
        let shared = Arc::clone(&samples);
        thread::spawn(move || {
            while let Some(i) = shared.next() {
                let font = gfx::font(&names[i], height, 400);
                // Medir obliga a Windows a cargarla ahora, en este hilo.
                gfx::plain_width(font, SAMPLE);
                shared.ready.lock().unwrap_or_else(PoisonError::into_inner).insert(i, font as isize);
                // SAFETY: solo se envían enteros; si la ventana ya no existe, el mensaje se descarta.
                unsafe { PostMessageW(window as HWND, WM_SAMPLE, i, 0) };
            }
        });
        samples
    }

    /// Espera a que se pida una. Primero la última, que es la que se está viendo.
    fn next(&self) -> Option<usize> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if pending.is_closed {
                return None;
            }
            if let Some(i) = pending.rows.pop() {
                return Some(i);
            }
            pending = self.wakes.wait(pending).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn ask(&self, i: usize) {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).rows.push(i);
        self.wakes.notify_one();
    }

    fn get(&self, i: usize) -> Option<HFONT> {
        self.ready.lock().unwrap_or_else(PoisonError::into_inner).get(&i).map(|f| *f as HFONT)
    }

    fn close(&self) {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).is_closed = true;
        self.wakes.notify_one();
    }
}

impl Drop for Samples {
    fn drop(&mut self) {
        for font in self.ready.get_mut().unwrap_or_else(PoisonError::into_inner).values() {
            // SAFETY: fuentes propias que ya nadie usa: se suelta el último que las compartía.
            unsafe { DeleteObject(*font as HFONT) };
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Usa el estado un momento. No debe enviar mensajes a las ventanas mientras tanto: Windows vuelve a llamar aquí.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

impl State {
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    /// Recuadro del buscador.
    fn field_rect(&self) -> RECT {
        rect(self.px(10), self.px(10), self.px(WIDTH - 20), self.px(34))
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.samples.close();
        // SAFETY: objetos propios; las ventanas que los usaban ya se destruyeron.
        unsafe {
            for font in &self.fonts {
                DeleteObject(*font);
            }
            DeleteObject(self.field);
            DeleteObject(self.back);
        }
    }
}

/// Posiciones de las fuentes que contienen todo lo escrito, sin distinguir mayúsculas ni tildes. Primero van las que
/// empiezan así.
fn matching(names: &[String], query: &str) -> Vec<usize> {
    let plain = |t: &str| crate::text::words(t).join(" ");
    let query = plain(query);
    let words: Vec<&str> = query.split(' ').collect();
    let fits = |n: &str| words.iter().all(|w| n.contains(w));
    let mut out: Vec<(bool, usize)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (i, plain(n)))
        .filter(|(_, n)| fits(n))
        .map(|(i, n)| (!n.starts_with(&query), i))
        .collect();
    out.sort_unstable();
    out.into_iter().map(|f| f.1).collect()
}

/// Deja elegir una fuente junto a un botón de `owner`, sin taparlo. `None` si se cierra sin elegir.
///
/// `steals_focus` pasa el teclado al buscador; las pruebas en pantalla lo evitan.
pub fn choose(
    owner: HWND,
    [x, y, _, foot]: [i32; 4],
    names: &[String],
    current: &str,
    theme: Theme,
    steals_focus: bool,
) -> Option<String> {
    let mut names = names.to_vec();
    names.sort_by_key(|n| n.to_lowercase());
    let current = names.iter().position(|n| n == current);
    // SAFETY: llamadas Win32 desde el hilo de la ventana, con punteros vivos durante cada una; la ventana y sus
    // controles se destruyen antes de soltar el estado.
    unsafe {
        let dpi = GetDpiForWindow(owner) as i32;
        let px = |v: i32| v * dpi / 96;
        let mut corner = POINT { x, y };
        ClientToScreen(owner, &mut corner);
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(MonitorFromPoint(corner, MONITOR_DEFAULTTONEAREST), &mut monitor);
        let work = monitor.rcWork;
        // Debajo del botón o encima, pero nunca sobre él: el clic que la abre se soltaría dentro y elegiría una.
        let bottom = corner.y + foot - y;
        let (below, above) = (work.bottom - bottom, corner.y - work.top);
        let fixed = px(HEAD_H + FOOT_H + 12);
        let is_below = below >= fixed + ROWS * px(ROW_H) || below >= above;
        let rows = ROWS.min((if is_below { below } else { above } - fixed) / px(ROW_H)).max(3);
        let (w, h) = (px(WIDTH), px(HEAD_H + FOOT_H) + rows * px(ROW_H));
        let left = corner.x.min(work.right - w - px(8)).max(work.left);
        let top = if is_below { bottom + px(4) } else { (corner.y - h - px(4)).max(work.top) };

        let instance = GetModuleHandleW(ptr::null());
        let class = wide("RustPDFFuentes");
        let info = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        // Si ya estaba registrada, sirve la misma.
        RegisterClassExW(&info);
        let title = wide(&tr("Tipo de letra"));
        let style = WS_POPUP | WS_CLIPCHILDREN;
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            style,
            left,
            top,
            w,
            h,
            owner,
            ptr::null_mut(),
            instance,
            ptr::null::<CREATESTRUCTW>().cast(),
        );
        if window.is_null() {
            return None;
        }
        let child = |kind: &str, name: &str, style: u32, r: RECT| {
            let (kind, name) = (wide(kind), wide(name));
            CreateWindowExW(
                0,
                kind.as_ptr(),
                name.as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                window,
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        let search = child("EDIT", "", ES_AUTOHSCROLL as u32, rect(px(44), px(18), px(WIDTH - 64), px(20)));
        let flags = LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT;
        let area = rect(px(6), px(HEAD_H), w - px(12), rows * px(ROW_H));
        let list = child("LISTBOX", &tr("Tipo de letra"), WS_VSCROLL | flags as u32, area);
        let fonts = [gfx::font("Segoe UI", px(14), 400), gfx::font("Segoe UI", px(12), 400), gfx::icon_font(px(14))];
        let state = State {
            shown: Vec::new(),
            samples: Samples::start(names.clone(), px(17), window),
            asked: HashSet::new(),
            names,
            current,
            fonts,
            theme,
            dpi,
            field: CreateSolidBrush(colorref(theme.raised)),
            back: CreateSolidBrush(colorref(theme.popover)),
            search,
            list,
            chosen: None,
            is_pressed: false,
            is_done: false,
        };
        STATE.set(Some(state));

        let round = DWMWCP_ROUND;
        // Windows 10 no redondea ventanas: allí queda recta.
        DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&raw const round).cast(), 4);
        let look = wide(if theme.is_dark { "DarkMode_Explorer" } else { "Explorer" });
        SetWindowTheme(list, look.as_ptr(), ptr::null());
        SendMessageW(search, WM_SETFONT, fonts[0] as usize, 0);
        SendMessageW(search, EM_SETCUEBANNER, 1, wide(&tr("Buscar una fuente")).as_ptr() as isize);
        SendMessageW(list, LB_SETITEMHEIGHT, 0, px(ROW_H) as isize);
        SetWindowSubclass(list, Some(list_proc), 1, 0);
        fill(window);

        let before = GetFocus();
        ShowWindow(window, if steals_focus { SW_SHOW } else { SW_SHOWNOACTIVATE });
        if steals_focus {
            SetFocus(search);
        }
        let mut msg = MSG::default();
        while with(|s| !s.is_done).unwrap_or(false) && IsWindow(window) != 0 {
            if GetMessageW(&mut msg, ptr::null_mut(), 0, 0) <= 0 {
                // El programa se está cerrando: que se entere también quien espera fuera.
                PostQuitMessage(0);
                break;
            }
            let is_ours = msg.hwnd == search || msg.hwnd == list || msg.hwnd == window;
            // Un clic en cualquier otro sitio la cierra, como a un menú, y no hace nada más.
            if !is_ours && matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_NCLBUTTONDOWN)
            {
                break;
            }
            // La ventana del documento mostraría la ayuda de sus botones por detrás.
            if !is_ours && msg.message == WM_MOUSEMOVE {
                continue;
            }
            if is_ours && msg.message == WM_KEYDOWN && on_key(msg.wParam as u16) {
                continue;
            }
            if msg.message == WM_MOUSEWHEEL && is_ours {
                msg.hwnd = list;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Primero el foco: al destruirse la ventana activa, Windows podría pasar a otro programa.
        if steals_focus {
            SetFocus(before);
        }
        DestroyWindow(window);
        let state = STATE.take()?;
        state.chosen.and_then(|i| state.names.get(i).cloned())
    }
}

/// Muestra las fuentes que coinciden con lo escrito.
fn fill(window: HWND) {
    let Some((search, list)) = with(|s| (s.search, s.list)) else { return };
    let mut text = [0u16; 128];
    // SAFETY: control vivo y búfer local con su tamaño real.
    let len = unsafe { GetWindowTextW(search, text.as_mut_ptr(), text.len() as i32) };
    let query = String::from_utf16_lossy(&text[..usize::try_from(len).unwrap_or(0)]);
    let found = with(|s| {
        s.shown = matching(&s.names, &query);
        let at = s.shown.iter().position(|i| Some(*i) == s.current).unwrap_or(0);
        (s.shown.iter().map(|i| wide(&s.names[*i])).collect::<Vec<_>>(), at)
    });
    let Some((names, at)) = found else { return };
    // SAFETY: control vivo; cada nombre termina en NUL y Windows lo copia.
    unsafe {
        SendMessageW(list, WM_SETREDRAW, 0, 0);
        SendMessageW(list, LB_RESETCONTENT, 0, 0);
        for name in &names {
            SendMessageW(list, LB_ADDSTRING, 0, name.as_ptr() as isize);
        }
        // La que está en uso queda a la vista, con algunas encima.
        SendMessageW(list, LB_SETTOPINDEX, at.saturating_sub(4), 0);
        SendMessageW(list, LB_SETCURSEL, at, 0);
        SendMessageW(list, WM_SETREDRAW, 1, 0);
        ShowWindow(list, if names.is_empty() { SW_HIDE } else { SW_SHOWNOACTIVATE });
        InvalidateRect(list, ptr::null(), 1);
        InvalidateRect(window, ptr::null(), 0);
    }
}

/// Atiende las teclas que mueven la lista, elegir y cerrar.
fn on_key(key: u16) -> bool {
    let Some((list, count)) = with(|s| (s.list, s.shown.len() as isize)) else { return false };
    // SAFETY: control vivo y mensaje sin punteros.
    let at = unsafe { SendMessageW(list, LB_GETCURSEL, 0, 0) };
    let to = match key {
        VK_ESCAPE => {
            with(|s| s.is_done = true);
            return true;
        }
        VK_RETURN => {
            choose_at(at);
            return true;
        }
        VK_TAB => return true,
        VK_UP => at - 1,
        VK_DOWN => at + 1,
        VK_PRIOR => at - ROWS as isize,
        VK_NEXT => at + ROWS as isize,
        // En un campo vacío o lleno, Inicio y Fin son del texto.
        VK_HOME | VK_END => return false,
        _ => return false,
    };
    if count > 0 {
        // SAFETY: como arriba.
        at_once(list, || unsafe {
            SendMessageW(list, LB_SETCURSEL, to.clamp(0, count - 1) as usize, 0);
        });
    }
    true
}

/// Mueve la lista de una vez: la animación de Windows deja huecos mientras se pintan las filas.
fn at_once(list: HWND, change: impl FnOnce()) {
    // SAFETY: control vivo y mensajes sin punteros.
    unsafe {
        SendMessageW(list, WM_SETREDRAW, 0, 0);
        change();
        SendMessageW(list, WM_SETREDRAW, 1, 0);
        RedrawWindow(list, ptr::null(), ptr::null_mut(), RDW_INVALIDATE | RDW_FRAME);
    }
}

fn choose_at(row: isize) {
    with(|s| {
        if let Some(i) = usize::try_from(row).ok().and_then(|r| s.shown.get(r)) {
            s.chosen = Some(*i);
            s.is_done = true;
        }
    });
}

/// Fila bajo un punto de la lista.
fn row_at(list: HWND, point: LPARAM) -> Option<usize> {
    // SAFETY: control vivo y mensaje sin punteros.
    let found = unsafe { SendMessageW(list, LB_ITEMFROMPOINT, 0, point) } as usize;
    (found >> 16 == 0).then_some(found & 0xFFFF)
}

/// La lista marca la fila bajo el ratón y elige con un clic.
///
/// # Safety
/// Solo la llama Windows, para el control que la registró.
unsafe extern "system" fn list_proc(list: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    // SAFETY: control vivo; los mensajes no llevan punteros propios.
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                let now = SendMessageW(list, LB_GETCURSEL, 0, 0);
                if let Some(row) = row_at(list, lp).filter(|r| *r as isize != now) {
                    let top = SendMessageW(list, LB_GETTOPINDEX, 0, 0);
                    SendMessageW(list, LB_SETCURSEL, row, 0);
                    // Marcar una fila cortada la mostraría entera y la lista se movería sola.
                    SendMessageW(list, LB_SETTOPINDEX, top as usize, 0);
                }
                return 0;
            }
            // El control capturaría el ratón y pasaría el teclado a la lista.
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                with(|s| s.is_pressed = true);
                return 0;
            }
            WM_LBUTTONUP => {
                let was_pressed = with(|s| std::mem::take(&mut s.is_pressed)).unwrap_or(false);
                if let Some(row) = row_at(list, lp).filter(|_| was_pressed) {
                    choose_at(row as isize);
                }
                return 0;
            }
            WM_MOUSEWHEEL => {
                /// Filas que avanza cada paso de la rueda.
                const STEP: isize = 3;
                let turned = isize::from((wp >> 16) as i16) * STEP / 120;
                let top = SendMessageW(list, LB_GETTOPINDEX, 0, 0);
                at_once(list, || {
                    SendMessageW(list, LB_SETTOPINDEX, (top - turned).max(0) as usize, 0);
                });
                return 0;
            }
            WM_MOUSELEAVE => return 0,
            _ => {}
        }
        DefSubclassProc(list, msg, wp, lp)
    }
}

fn paint_row(item: &DRAWITEMSTRUCT) {
    let (w, h) = (item.rcItem.right - item.rcItem.left, item.rcItem.bottom - item.rcItem.top);
    with(|s| {
        let Some(&i) = s.shown.get(item.itemID as usize) else { return };
        let (t, px) = (s.theme, |v: i32| v * s.dpi / 96);
        let sample = s.samples.get(i);
        if sample.is_none() && s.asked.insert(i) {
            s.samples.ask(i);
        }
        // SAFETY: contexto que Windows entrega para dibujar la fila; el origen se repone al terminar.
        let mut origin = POINT::default();
        unsafe { OffsetViewportOrgEx(item.hDC, item.rcItem.left, item.rcItem.top, &mut origin) };
        {
            let c = Canvas::new(item.hDC, w, h);
            c.fill(rect(0, 0, w, h), t.popover);
            let is_current = s.current == Some(i);
            if item.itemState & ODS_SELECTED != 0 {
                c.round(inset(rect(0, 0, w, h), px(1)), px(7), Some(t.hover), None);
            }
            if is_current {
                c.round(rect(px(3), px(8), px(3), h - px(16)), px(1), Some(t.accent), None);
            }
            let middle = w * 56 / 100;
            let ink = if is_current { t.accent } else { t.text };
            c.plain(s.fonts[0], &s.names[i], RECT { left: px(14), top: 0, right: middle, bottom: h }, ink, Align::Left);
            let area = RECT { left: middle + px(8), top: 0, right: w - px(6), bottom: h };
            if let Some(sample) = sample {
                c.clipped(area, || c.plain(sample, SAMPLE, area, t.text, Align::Left));
            }
            c.present();
        }
        // SAFETY: como arriba.
        unsafe { SetViewportOrgEx(item.hDC, origin.x, origin.y, ptr::null_mut()) };
    });
}

fn paint(window: HWND, dc: HDC) {
    let mut r = RECT::default();
    // SAFETY: ventana viva y estructura local.
    unsafe { GetClientRect(window, &mut r) };
    with(|s| {
        let (t, px) = (s.theme, |v: i32| s.px(v));
        let c = Canvas::new(dc, r.right, r.bottom);
        c.fill(r, t.popover);
        c.round(r, px(8), None, Some(t.border));
        let field = s.field_rect();
        c.round(field, px(8), Some(t.raised), Some(t.border));
        c.text(s.fonts[2], "\u{E721}", RECT { right: field.left + px(32), ..field }, t.muted, Align::Center);
        let foot = RECT { top: r.bottom - px(FOOT_H), left: px(16), right: r.right - px(16), ..r };
        c.line(
            &[(px(10) as f32, foot.top as f32 + 0.5), ((r.right - px(10)) as f32, foot.top as f32 + 0.5)],
            mix(t.popover, t.border, 200),
            1.0,
        );
        let count = match s.shown.len() {
            1 => "1 fuente".to_owned(),
            n => format!("{n} fuentes"),
        };
        c.text(s.fonts[1], &count, foot, t.muted, Align::Left);
        if s.shown.is_empty() {
            let area = RECT { top: px(HEAD_H), bottom: px(HEAD_H + 80), ..foot };
            c.text(s.fonts[0], "No hay ninguna fuente con ese nombre", area, t.muted, Align::Center);
        }
        c.present();
    });
}

/// # Safety
/// Solo la llama Windows, para la ventana de la lista.
unsafe extern "system" fn window_proc(window: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: cada puntero es el que Windows documenta para su mensaje y vive durante la llamada.
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut ps);
                paint(window, dc);
                EndPaint(window, &ps);
                return 0;
            }
            WM_ERASEBKGND => return 1,
            WM_DRAWITEM => {
                if let Some(item) = (lp as *const DRAWITEMSTRUCT).as_ref() {
                    paint_row(item);
                }
                return 1;
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let is_field = msg == WM_CTLCOLOREDIT;
                let look = with(|s| {
                    let (brush, back) = if is_field { (s.field, s.theme.raised) } else { (s.back, s.theme.popover) };
                    (brush, colorref(back), colorref(s.theme.text))
                });
                if let Some((brush, back, ink)) = look {
                    SetBkColor(wp as HDC, back);
                    SetTextColor(wp as HDC, ink);
                    return brush as isize;
                }
            }
            WM_SAMPLE => {
                let found = with(|s| (s.list, s.shown.iter().position(|i| *i == wp)));
                if let Some((list, Some(row))) = found {
                    let mut r = RECT::default();
                    if SendMessageW(list, LB_GETITEMRECT, row, (&raw mut r) as isize) != LB_ERR as isize {
                        InvalidateRect(list, &r, 0);
                    }
                }
                return 0;
            }
            WM_COMMAND if (wp >> 16) as u32 == EN_CHANGE => fill(window),
            // Al pasar a otro programa se cierra. Si solo es la ventana del documento la que reclama el teclado, se
            // recupera: cerrarla entonces la haría desaparecer nada más abrirse.
            WM_ACTIVATE if wp & 0xFFFF == 0 => {
                if lp != 0 && lp as HWND == GetWindow(window, GW_OWNER) {
                    PostMessageW(window, WM_REFOCUS, 0, 0);
                } else {
                    with(|s| s.is_done = true);
                }
            }
            WM_REFOCUS => {
                if let Some(search) = with(|s| s.search) {
                    SetFocus(search);
                }
                return 0;
            }
            WM_CLOSE => {
                with(|s| s.is_done = true);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(window, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_fonts_by_any_part_of_the_name() {
        let names: Vec<String> =
            ["Arial", "Arial Narrow", "Bahnschrift Light", "Calibri Light", "Light Años"].map(str::to_owned).into();
        let find = |q: &str| matching(&names, q).into_iter().map(|i| names[i].as_str()).collect::<Vec<_>>();
        assert_eq!(find("").len(), 5);
        assert_eq!(find("ARI"), ["Arial", "Arial Narrow"]);
        assert_eq!(find("light"), ["Light Años", "Bahnschrift Light", "Calibri Light"], "primero las que empiezan así");
        assert_eq!(find("light cal"), ["Calibri Light"]);
        assert_eq!(find("AÑOS"), ["Light Años"]);
        assert!(find("xyz").is_empty());
    }
}
