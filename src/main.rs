//! RustPDF: lector y editor de PDF ligero para Windows.
#![windows_subsystem = "windows"]

mod access;
mod app;
mod archive;
mod assistant;
mod audit;
mod batch;
mod cleanup;
mod comments;
mod compare;
mod compress;
mod console;
mod contents;
mod convert;
mod crypt;
mod cutout;
mod details;
mod dossier;
mod download;
mod emblem;
mod fields;
mod finder;
mod fonts;
mod forms;
mod gfx;
mod headings;
mod i18n;
mod languages;
mod layout;
mod links;
mod log;
mod lots;
mod measure;
mod merge;
mod numbering;
mod objects;
mod ocr;
mod office;
mod orders;
mod pdfium;
mod phrase;
mod picker;
mod print;
mod raster;
mod recovery;
mod relayout;
mod repair;
mod resize;
mod ribbon;
mod scan;
mod seals;
mod settings;
mod sfnt;
mod sign;
mod signature;
mod stamps;
mod tables;
mod text;
mod theme;
mod threats;
mod timestamp;
mod translate;
mod trust;
mod update;
mod voice;
mod watch;
mod worker;

use std::cell::{Cell, RefCell};
use std::env;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::{mem, ptr};

use windows_sys::Win32::Foundation::{GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFOHEADER, BeginPaint, ClientToScreen, CreateSolidBrush, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE,
    DeleteObject, DrawTextW, EndPaint, GetDC, GetMonitorInfoW, HDC, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromWindow, PAINTSTRUCT, ReleaseDC, ScreenToClient, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows_sys::Win32::System::DataExchange::{
    COPYDATASTRUCT, CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OPENFILENAMEW, PD_NOSELECTION, PD_PAGENUMS, PD_RETURNDC,
    PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW, PrintDlgW,
};
use windows_sys::Win32::UI::Controls::SetWindowTheme;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GMMP_USE_DISPLAY_POINTS, GetKeyState, GetMouseMovePointsEx, IsWindowEnabled, MOUSEMOVEPOINT, ReleaseCapture,
    SetCapture, VK_CONTROL, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F3, VK_F5, VK_F6, VK_F11, VK_LEFT, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_NONEWFOLDERBUTTON, BIF_RETURNONLYFSDIRS, BROWSEINFOW, DefSubclassProc, DragAcceptFiles,
    DragFinish, DragQueryFileW, GPFIDL_DEFAULT, HDROP, SHBrowseForFolderW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
    SHChangeNotify, SHGetPathFromIDListEx, SetWindowSubclass, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CS_DBLCLKS, CW_USEDEFAULT, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, EN_CHANGE, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_CENTER, ES_MULTILINE,
    ES_NUMBER, ES_PASSWORD, ES_WANTRETURN, FindWindowW, GWL_STYLE, GetClientRect, GetCursorPos, GetMessageTime,
    GetMessageW, GetWindowLongPtrW, GetWindowPlacement, GetWindowTextLengthW, GetWindowThreadProcessId, HTCLIENT,
    HWND_TOP, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENWSE, IDC_SIZEWE, IDNO,
    IDYES, IsIconic, KillTimer, LoadCursorW, LoadIconW, MB_ICONERROR, MB_ICONQUESTION, MB_YESNO, MB_YESNOCANCEL,
    MF_CHECKED, MF_STRING, MINMAXINFO, MSG, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SMTO_ABORTIFHUNG, SW_RESTORE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SendMessageW, SetCursor, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, SetWindowTextW, ShowWindow, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_VERTICAL, TPMPARAMS, TrackPopupMenuEx, TranslateMessage, WINDOWPLACEMENT, WM_ACTIVATE, WM_APP,
    WM_CHAR, WM_CLEAR, WM_CLOSE, WM_COMMAND, WM_COPYDATA, WM_CTLCOLOREDIT, WM_CUT, WM_DESTROY, WM_DPICHANGED,
    WM_DROPFILES, WM_ENDSESSION, WM_ERASEBKGND, WM_GETFONT, WM_GETMINMAXINFO, WM_GETOBJECT, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_PASTE,
    WM_QUERYENDSESSION, WM_SETCURSOR, WM_SETTEXT, WM_SIZE, WM_TIMER, WM_UNDO, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN,
    WS_OVERLAPPEDWINDOW,
};

use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

use app::{Action, App, Controls, Look, Pointer};
use convert::{Export, IMAGE_EXTENSIONS, extension};
use i18n::tr;
use pdfium::Edit;
use ribbon::{Cmd, Kind};
use settings::Settings;
use theme::{Theme, colorref};
use worker::{Change, PrintJob, Source, Worker};

const WM_WORKER: u32 = WM_APP + 1;
/// Hay archivos recibidos de otra ejecución del programa.
const WM_OPEN: u32 = WM_APP + 2;
/// Petición de un lector de pantalla.
const WM_ACCESS: u32 = WM_APP + 3;
/// Espera a que se cierre un cuadro de diálogo para abrir lo recibido.
const TIMER_OPEN: usize = 3;
/// Identifica las rutas que se pasan entre ejecuciones.
const OPEN_FILE: usize = 0x5250_4446;
const MK_SHIFT: usize = 0x4;
const MK_CONTROL: usize = 0x8;
const WHEEL_DELTA: f64 = 120.0;
/// Posición «x,y» para depurar sin robar el foco ni invadir otro monitor.
const DEBUG_POSITION: &str = "RUSTPDF_POS";
/// Con la posición anterior, usa el teclado como en el uso real.
const DEBUG_FOCUS: &str = "RUSTPDF_FOCO";

thread_local! {
    /// Último punto y momento atendidos de un trazo a mano.
    static TRACED: Cell<(i32, i32, u32)> = const { Cell::new((0, 0, 0)) };
    /// Color de la sugerencia del buscador.
    static HINT: Cell<u32> = const { Cell::new(0) };
    static DESK: RefCell<Desk> = const { RefCell::new(Desk { tabs: Vec::new(), at: 0, next: 0 }) };
    /// Acciones que llegaron con un cuadro de diálogo abierto, con su pestaña.
    static DEFERRED: RefCell<Vec<(usize, Action)>> = const { RefCell::new(Vec::new()) };
    /// Carpeta vigilada: sigue aunque se cierre la pestaña que la eligió.
    static WATCH: RefCell<Option<watch::Watch>> = const { RefCell::new(None) };
    static INBOX: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    /// Aspecto de los campos de texto: vive fuera del estado porque Windows lo pide en cualquier momento.
    static FIELD: Cell<(u32, u32, isize)> = const { Cell::new((0, 0x00FF_FFFF, 0)) };
    static SHOWN: RefCell<(String, Option<Theme>)> = const { RefCell::new((String::new(), None)) };
    /// Idioma en el que están nombrados los campos.
    static NAMED: Cell<usize> = const { Cell::new(usize::MAX) };
    static PLACEMENT: RefCell<WINDOWPLACEMENT> = RefCell::new(WINDOWPLACEMENT::default());
}

/// Documentos abiertos, cada uno con su número para distinguir sus avisos.
struct Desk {
    tabs: Vec<(usize, App)>,
    at: usize,
    next: usize,
}

/// Texto UTF-16 terminado en NUL.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Usa el estado si está libre. Windows puede reentrar en `wndproc`; esas llamadas se omiten.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    DESK.with(|d| {
        let mut desk = d.try_borrow_mut().ok()?;
        let at = desk.at;
        desk.tabs.get_mut(at).map(|t| f(&mut t.1))
    })
}

/// Usa una pestaña concreta, se vea o no.
fn with_tab<R>(id: usize, f: impl FnOnce(&mut App) -> R) -> Option<R> {
    DESK.with(|d| d.try_borrow_mut().ok()?.tabs.iter_mut().find(|t| t.0 == id).map(|t| f(&mut t.1)))
}

/// Crea una pestaña vacía al final, sin mostrarla. Devuelve su posición.
fn add_tab(hwnd: HWND, controls: Controls, settings: Rc<RefCell<Settings>>) -> usize {
    let id = DESK.with_borrow_mut(|d| {
        d.next += 1;
        d.next
    });
    let dll = env::current_exe().map(|p| p.with_file_name("pdfium.dll")).unwrap_or_default();
    let target = hwnd as isize;
    let worker = Worker::spawn(dll, ocr::folder(), move || {
        // SAFETY: solo se envían enteros; si la ventana ya no existe, el mensaje se descarta.
        unsafe { PostMessageW(target as HWND, WM_WORKER, id, 0) };
    });
    // SAFETY: ventana propia.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let app = App::new(hwnd, controls, worker, dpi, settings);
    DESK.with_borrow_mut(|d| {
        d.tabs.push((id, app));
        d.tabs.len() - 1
    })
}

/// Muestra otra pestaña. Antes confirma lo que se estuviera escribiendo en la actual.
fn activate(hwnd: HWND, index: usize) {
    if let Some(action) = with(App::commit_inline).flatten() {
        run(hwnd, action);
    }
    if with(|a| a.is_presenting()).unwrap_or(false) {
        toggle_slides(hwnd);
    }
    // SAFETY: ventana propia.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    DESK.with(|d| {
        let Ok(mut desk) = d.try_borrow_mut() else { return };
        let at = desk.at;
        if index >= desk.tabs.len() || index == at {
            return;
        }
        let full_screen = desk.tabs[at].1.is_full_screen();
        desk.tabs[at].1.park();
        desk.at = index;
        desk.tabs[index].1.resume(dpi, full_screen);
    });
    refresh(hwnd);
}

/// Quita la pestaña que se ve. La ventana siempre conserva una.
fn remove_tab(hwnd: HWND) {
    let Some((controls, settings)) = with(|a| a.shared()) else { return };
    let (at, count) = DESK.with_borrow(|d| (d.at, d.tabs.len()));
    if count == 1 {
        add_tab(hwnd, controls, settings);
    }
    activate(hwnd, if at + 1 < count.max(2) { at + 1 } else { at - 1 });
    let removed = DESK.with_borrow_mut(|d| {
        let removed = d.tabs.remove(at);
        d.at -= usize::from(d.at > at);
        removed
    });
    // Se suelta sin el préstamo: cerrar un documento puede tardar un momento.
    drop(removed);
    refresh(hwnd);
}

/// Texto UTF-16 terminado en NUL.
fn main() {
    log::install();
    let mut arguments = env::args_os().skip(1).peekable();
    if arguments.next_if(|a| a == console::ORDER).is_some() {
        std::process::exit(console::run(arguments));
    }
    // Lo pone el propio programa al abrir la segunda ventana.
    let second =
        arguments.next_if(|a| a.to_string_lossy().starts_with(SECOND)).and_then(|a| place(&a.to_string_lossy()));
    let path = arguments.next().map(|p| std::path::absolute(&p).unwrap_or_else(|_| p.into()));
    // La carpeta actual suele ser la del PDF: ningún programa debe buscarse ahí.
    let _ = env::set_current_dir(windows_folder());
    let debug = env::var(DEBUG_POSITION).ok().and_then(|v| {
        let (x, y) = v.split_once(',')?;
        Some((x.trim().parse::<i32>().ok()?, y.trim().parse::<i32>().ok()?))
    });
    if debug.is_none() && second.is_none() && hand_over(path.as_deref()) {
        return;
    }
    gfx::start();
    // SAFETY: llamadas Win32 desde el hilo principal, con punteros vivos durante cada una.
    unsafe {
        // Lo usan el selector de carpetas, los lectores de pantalla y la apertura de programas.
        CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32);
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(ptr::null());
        let class = wide("RustPDF");
        let info = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            // El icono 1 es el que incrusta `build.rs`.
            hIcon: LoadIconW(instance, ptr::without_provenance(1)),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&info);
        let (x, y, w, h) =
            second.or(debug.map(|(x, y)| (x, y, 1240, 900))).unwrap_or((CW_USEDEFAULT, 0, CW_USEDEFAULT, 0));
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null(),
        );
        if hwnd.is_null() {
            show_error(ptr::null_mut(), "No se pudo crear la ventana.");
            return;
        }
        DragAcceptFiles(hwnd, 1);

        let edit = |style: i32| {
            CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                ptr::null(),
                WS_CHILD | style as u32,
                0,
                0,
                0,
                0,
                hwnd,
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        let controls = Controls {
            page: edit(ES_NUMBER | ES_CENTER | ES_AUTOHSCROLL),
            search: edit(ES_AUTOHSCROLL),
            password: edit(ES_PASSWORD | ES_AUTOHSCROLL),
            input: edit(ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN),
            ask: edit(ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN),
        };
        SetWindowSubclass(controls.search, Some(search_proc), 1, 0);
        let mut settings = Settings::load();
        settings.is_second = second.is_some();
        let reopens = settings.reopens && !settings.is_second;
        if settings.version != env!("CARGO_PKG_VERSION") {
            settings.version = env!("CARGO_PKG_VERSION").into();
            settings.save();
            // El Explorador recuerda los iconos de la versión anterior: se le pide que los vuelva a leer.
            SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, ptr::null(), ptr::null());
        }
        i18n::set(settings.language);
        if let Err(e) = languages::activate(&settings.ocr) {
            log::error("idiomas", &e);
        }
        add_tab(hwnd, controls, Rc::new(RefCell::new(settings)));
        ShowWindow(hwnd, if debug.is_some() { SW_SHOWNOACTIVATE } else { SW_SHOWNORMAL });
        with(|a| a.resume(GetDpiForWindow(hwnd), false));
        refresh(hwnd);
        if second.is_none() {
            with(App::start_updates);
            recover(hwnd);
        }
        if reopens {
            reopen(hwnd);
        }
        if let Some(path) = path {
            open(hwnd, path);
        }
        if let Some(r) = second {
            HALF.set(r);
            SetTimer(hwnd, TIMER_PLACE, 800, None);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_KEYDOWN && on_key(hwnd, msg.hwnd, msg.wParam as u16) {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Abre un archivo: los PDF directamente; lo demás se ofrece convertir.
fn open(hwnd: HWND, path: PathBuf) {
    let path = std::path::absolute(&path).unwrap_or(path);
    let kind = extension(&path);
    if IMAGE_EXTENSIONS.contains(&kind.as_str()) || office::OFFICE_EXTENSIONS.contains(&kind.as_str()) {
        combine(hwnd, vec![path]);
        return;
    }
    open_tab(hwnd, Source { path, password: None, orphan: None });
}

/// Abre un PDF en su pestaña: la que ya lo tiene, la vacía o una nueva.
fn open_tab(hwnd: HWND, source: Source) {
    let open = DESK.with_borrow(|d| d.tabs.iter().position(|t| t.1.is_opening_or_open(&source.path)));
    if let Some(index) = open.filter(|_| source.orphan.is_none()) {
        activate(hwnd, index);
        return;
    }
    if !with(|a| a.is_free()).unwrap_or(false) {
        let Some((controls, settings)) = with(|a| a.shared()) else { return };
        let index = add_tab(hwnd, controls, settings);
        activate(hwnd, index);
    }
    with(|a| a.open(source));
    refresh(hwnd);
}

/// Ofrece lo que quedó sin guardar en un cierre inesperado.
fn recover(hwnd: HWND) {
    let orphans = recovery::folder().map(|f| recovery::orphans(&f)).unwrap_or_default();
    if orphans.is_empty() {
        return;
    }
    let names: Vec<String> = orphans
        .iter()
        .take(8)
        .map(|o| format!("• {}", o.original.file_name().unwrap_or_default().to_string_lossy()))
        .collect();
    let more = orphans.len().saturating_sub(names.len());
    let more = if more > 0 { format!("\n• {}", tr(&format!("y {more} más"))) } else { String::new() };
    let question = format!(
        "El programa se cerró sin guardar estos documentos:\n\n{}{more}\n\n¿Recuperarlos?\n\n\
         Sí: abrirlos ahora.\nNo: borrar las copias.\nCancelar: preguntar la próxima vez.",
        names.join("\n")
    );
    match ask(hwnd, &question, MB_YESNOCANCEL) {
        IDYES => {
            for orphan in orphans {
                open_tab(hwnd, Source { path: orphan.original.clone(), password: None, orphan: Some(orphan) });
            }
        }
        IDNO => orphans.iter().for_each(recovery::Orphan::discard),
        _ => {}
    }
}

/// Si el programa ya está abierto, le pasa el archivo y devuelve `true`.
fn hand_over(path: Option<&Path>) -> bool {
    /// Tiempo que se espera a la otra ventana, en milisegundos.
    const TIMEOUT: u32 = 5000;
    // SAFETY: cadenas y bloque vivos durante las llamadas; la otra ventana recibe una copia.
    unsafe {
        let other = FindWindowW(wide("RustPDF").as_ptr(), ptr::null());
        if other.is_null() {
            return false;
        }
        let units: Vec<u16> = path.map(|p| p.as_os_str().encode_wide().collect()).unwrap_or_default();
        let data = COPYDATASTRUCT {
            dwData: OPEN_FILE,
            cbData: mem::size_of_val(units.as_slice()) as u32,
            lpData: units.as_ptr().cast_mut().cast(),
        };
        // Sin este permiso Windows no deja que la otra ventana pase al frente.
        let mut process = 0;
        GetWindowThreadProcessId(other, &mut process);
        AllowSetForegroundWindow(process);
        let (mut answer, block) = (0, (&raw const data) as isize);
        let sent = SendMessageTimeoutW(other, WM_COPYDATA, 0, block, SMTO_ABORTIFHUNG, TIMEOUT, &mut answer);
        sent != 0 && answer == OPEN_FILE
    }
}

/// Carpeta de Windows.
fn windows_folder() -> PathBuf {
    let mut buf = [0u16; 260];
    // SAFETY: búfer local con su tamaño real.
    let n = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    OsString::from_wide(buf.get(..n).unwrap_or_default()).into()
}

/// Pone al día el título y los colores de la ventana si cambiaron.
fn refresh(hwnd: HWND) {
    let names = DESK.with(|d| d.try_borrow().map(|d| (d.tabs.iter().map(|t| t.1.doc_name()).collect(), d.at)).ok());
    if let Some((names, at)) = names {
        with(|a| a.set_docs(names, at));
    }
    if NAMED.replace(i18n::current()) != i18n::current() {
        name_controls();
    }
    let Some((title, theme)) = with(|a| (a.title(), a.theme)) else { return };
    let (old_title, old_theme) = SHOWN.replace((title.clone(), Some(theme)));
    // SAFETY: ventana propia; los atributos son enteros de 4 bytes vivos durante cada llamada.
    unsafe {
        if old_title != title {
            SetWindowTextW(hwnd, wide(&title).as_ptr());
        }
        if old_theme == Some(theme) {
            return;
        }
        HINT.set(colorref(theme.muted));
        let old = FIELD.replace((colorref(theme.text), colorref(theme.raised), {
            CreateSolidBrush(colorref(theme.raised)) as isize
        }));
        if old.2 != 0 {
            DeleteObject(old.2 as *mut _);
        }
        // Windows 10 no conoce los colores del título: ahí basta con el modo oscuro.
        let attributes = [
            (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(theme.is_dark)),
            (DWMWA_CAPTION_COLOR, colorref(theme.surface)),
            (DWMWA_TEXT_COLOR, colorref(theme.text)),
        ];
        for (attribute, value) in attributes {
            DwmSetWindowAttribute(hwnd, attribute as u32, (&raw const value).cast(), 4);
        }
        let style = wide(if theme.is_dark { "DarkMode_Explorer" } else { "Explorer" });
        for child in
            with(|a| [a.controls.page, a.controls.search, a.controls.password, a.controls.input, a.controls.ask])
                .into_iter()
                .flatten()
        {
            SetWindowTheme(child, style.as_ptr(), ptr::null());
            InvalidateRect(child, ptr::null(), 1);
        }
        InvalidateRect(hwnd, ptr::null(), 0);
    }
}

/// Nombra los campos de texto en el idioma elegido, para los lectores de pantalla.
fn name_controls() {
    let Some((controls, _)) = with(|a| a.shared()) else { return };
    let names = [
        (controls.page, "Página"),
        (controls.search, "Buscar en el documento"),
        (controls.password, "Contraseña del PDF"),
        (controls.input, "Texto"),
        (controls.ask, "Pregunta para el asistente"),
    ];
    let names = names.map(|(window, name)| (window, tr(name)));
    access::name_fields(&names.each_ref().map(|(window, name)| (*window, &**name)));
}

fn command(hwnd: HWND, cmd: Cmd) {
    let action = with(|a| a.command(cmd)).flatten();
    after(hwnd, action);
}

/// Ejecuta la acción pendiente, si la hay, y pone al día la ventana.
fn after(hwnd: HWND, action: Option<Action>) {
    if let Some(action) = action {
        run(hwnd, action);
    }
    refresh(hwnd);
}

/// Atiende el teclado antes que los controles. Devuelve `true` si consumió la tecla.
fn on_key(hwnd: HWND, focus: HWND, key: u16) -> bool {
    // SAFETY: consultas sin punteros.
    let (ctrl, shift) = unsafe { (GetKeyState(VK_CONTROL.into()) < 0, GetKeyState(VK_SHIFT.into()) < 0) };
    #[derive(PartialEq)]
    enum Field {
        Page,
        Search,
        Password,
        Input,
        Ask,
    }
    let field = with(|a| {
        let c = &a.controls;
        let known = [
            (c.page, Field::Page),
            (c.search, Field::Search),
            (c.password, Field::Password),
            (c.input, Field::Input),
            (c.ask, Field::Ask),
        ];
        known.into_iter().find(|(h, _)| *h == focus).map(|(_, f)| f)
    })
    .flatten();
    let modal = with(|a| a.has_modal()).unwrap_or(false);
    if !modal && with(|a| a.is_presenting()).unwrap_or(false) {
        let action = with(|a| a.slide_key(key)).flatten();
        after(hwnd, action);
        return true;
    }
    // Quien escribe en un campo ya no está en un botón: ni Intro ni la barra deben pulsarlo.
    if field.is_some() {
        with(App::clear_focus_ring);
    }
    let ring = with(|a| a.has_focus_ring()).unwrap_or(false);
    // Tabulador y F6 recorren botones; las flechas solo cuando ya se está en uno.
    let in_form = with(|a| a.is_filling()).unwrap_or(false);
    let step = match key {
        VK_TAB if !ctrl && !in_form && (modal || field != Some(Field::Input)) => Some(!shift),
        VK_F6 => Some(!shift),
        VK_RIGHT | VK_DOWN if ring => Some(true),
        VK_LEFT | VK_UP if ring => Some(false),
        _ => None,
    };
    if let Some(forward) = step {
        with(|a| a.step_focus(forward));
        return true;
    }
    if ring && matches!(key, VK_RETURN | VK_SPACE) {
        let action = with(App::press_focus).flatten();
        after(hwnd, action);
        return true;
    }

    if modal
        && field == Some(Field::Input)
        && matches!(key, VK_UP | VK_DOWN)
        && with(|a| a.step_function(key == VK_DOWN)).unwrap_or(false)
    {
        return true;
    }
    if field == Some(Field::Input) || modal {
        let accepts = key == VK_RETURN && (ctrl || !with(|a| a.input_is_multiline()).unwrap_or(true));
        // El texto propio del documento no se puede subrayar así.
        let is_paragraph = with(|a| a.input_is_multiline()).unwrap_or(false);
        let look = match u8::try_from(key) {
            Ok(b'B') => Some(Look::Bold),
            Ok(b'I') => Some(Look::Italic),
            Ok(b'U') => Some(Look::Underline),
            _ => None,
        };
        if let Some(look) = look.filter(|_| ctrl && !shift && !modal && (key != u16::from(b'U') || is_paragraph)) {
            with(|a| a.set_look(look));
        } else if key == VK_RETURN && !ctrl && !modal && with(App::continue_list).unwrap_or(false) {
            // La lista sigue en la línea nueva.
        } else if key == VK_ESCAPE {
            command(hwnd, Cmd::Escape);
        } else if accepts && modal {
            let action = with(|a| a.close_modal(true)).flatten();
            after(hwnd, action);
        } else if accepts {
            let action = with(App::commit_inline).flatten();
            after(hwnd, action);
        } else {
            return false;
        }
        return true;
    }

    let letter = |c: u8| key == u16::from(c);
    let cmd = match (ctrl, key) {
        (true, _) if letter(b'O') => Some(Cmd::Open),
        (true, _) if letter(b'S') => Some(if shift { Cmd::SaveAs } else { Cmd::Save }),
        (true, _) if letter(b'W') => Some(Cmd::CloseTab),
        (true, VK_TAB) => Some(if shift { Cmd::PrevTab } else { Cmd::NextTab }),
        (true, _) if letter(b'P') => Some(Cmd::Print),
        (true, _) if letter(b'F') => Some(if shift { Cmd::FindInFolder } else { Cmd::Find }),
        (true, _) if letter(b'H') => Some(Cmd::Replace),
        (true, _) if letter(b'K') => Some(Cmd::Functions),
        (true, _) if letter(b'R') => Some(Cmd::RotateView),
        (true, _) if letter(b'0') => Some(Cmd::FitPage),
        (true, _) if letter(b'1') => Some(Cmd::ActualSize),
        (true, _) if letter(b'2') => Some(Cmd::FitWidth),
        // Tecla + del teclado principal y del numérico.
        (true, 0xBB | 0x6B) => Some(Cmd::ZoomIn),
        (true, 0xBD | 0x6D) => Some(Cmd::ZoomOut),
        (true, VK_PRIOR) => Some(Cmd::PrevPage),
        (true, VK_NEXT) => Some(Cmd::NextPage),
        (true, _) if letter(b'Z') && field.is_none() => Some(if shift { Cmd::Redo } else { Cmd::Undo }),
        (true, _) if letter(b'Y') && field.is_none() => Some(Cmd::Redo),
        (true, _) if letter(b'C') && field.is_none() => Some(Cmd::Copy),
        (true, _) if letter(b'A') && field.is_none() => Some(Cmd::SelectPage),
        (false, VK_F3) => Some(if shift { Cmd::PrevHit } else { Cmd::NextHit }),
        (false, VK_F5) => Some(Cmd::Slides),
        (true, _) if letter(b'L') => Some(Cmd::Slides),
        (false, VK_F11) => Some(Cmd::FullScreen),
        (false, VK_ESCAPE) => Some(Cmd::Escape),
        (false, VK_RETURN) if field == Some(Field::Search) => Some(if shift { Cmd::PrevHit } else { Cmd::NextHit }),
        _ => None,
    };
    if let Some(cmd) = cmd {
        command(hwnd, cmd);
        return true;
    }
    match field {
        Some(Field::Page) if key == VK_RETURN => with(App::submit_page).is_some(),
        Some(Field::Password) if key == VK_RETURN => with(App::submit_password).is_some(),
        Some(Field::Ask) if key == VK_RETURN && !shift => with(App::send_question).is_some(),
        Some(_) => false,
        None if with(|a| a.key(key)).unwrap_or(false) => true,
        None if key == VK_DELETE => {
            command(hwnd, Cmd::Delete);
            true
        }
        None => false,
    }
}

/// Menú de Windows en un punto de la ventana. Devuelve cuál se eligió.
fn pick(hwnd: HWND, button: app::Zone, names: &[String], current: Option<usize>) -> Option<usize> {
    let [left, top, _, bottom] = button;
    let mut point = POINT { x: left, y: bottom };
    // SAFETY: menú propio, que se destruye aquí; cada texto vive durante la llamada que lo copia.
    let chosen = unsafe {
        ClientToScreen(hwnd, &mut point);
        let menu = CreatePopupMenu();
        for (i, name) in names.iter().enumerate() {
            // Un «&» del nombre subrayaría la letra siguiente.
            let text = wide(&name.replace('&', "&&"));
            let state = if current == Some(i) { MF_CHECKED } else { 0 };
            AppendMenuW(menu, MF_STRING | state, i + 1, text.as_ptr());
        }
        // Si no cabe debajo va encima, sin tapar el botón: el clic que lo abre se soltaría sobre una opción.
        let tall = bottom - top;
        let area = RECT { left: point.x, top: point.y - tall, right: point.x + 1, bottom: point.y };
        let limits = TPMPARAMS { cbSize: size_of::<TPMPARAMS>() as u32, rcExclude: area };
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_VERTICAL;
        let chosen = TrackPopupMenuEx(menu, flags, point.x, point.y, hwnd, &limits);
        DestroyMenu(menu);
        chosen
    };
    usize::try_from(chosen).ok()?.checked_sub(1).filter(|i| *i < names.len())
}

const PDF: (&str, &str) = ("Documentos PDF", "*.pdf");

fn patterns(extensions: &[&str]) -> String {
    extensions.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";")
}

/// Ejecuta acciones que abren ventanas; nunca se llama con el estado prestado.
fn run(hwnd: HWND, action: Action) {
    let images = patterns(&IMAGE_EXTENSIONS);
    match action {
        Action::OpenDialog => {
            for path in choose_files(hwnd, PDF, true) {
                open(hwnd, path);
            }
        }
        Action::OpenPath(path) => open(hwnd, path),
        Action::Activate(index) => activate(hwnd, index),
        Action::NextTab { forward } => {
            let (at, count) = DESK.with_borrow(|d| (d.at, d.tabs.len()));
            activate(hwnd, (at + if forward { 1 } else { count - 1 }) % count);
        }
        Action::CloseTab(index) => {
            if let Some(index) = index {
                activate(hwnd, index);
            }
            if can_leave(hwnd, &Action::CloseTab(None)) {
                with(App::remember_page);
                remove_tab(hwnd);
            }
        }
        Action::Close => close_all(hwnd, &Action::Close),
        Action::OfferInstall(installer) => {
            let question = "La versión nueva está lista. RustPDF se cerrará para instalarla.\n\n¿Continuar?";
            if ask(hwnd, question, MB_YESNO) == IDYES {
                close_all(hwnd, &Action::Install(installer));
            }
        }
        Action::Install(_) => close_all(hwnd, &action),
        Action::Save => {
            commit(hwnd);
            if accepts_marks(hwnd) {
                with(|a| a.save(None, None));
            }
        }
        Action::SaveAs => {
            if !accepts_marks(hwnd) {
                return;
            }
            if let Some(path) = choose_output(hwnd, PDF, "pdf", "") {
                let is_other = DESK.with_borrow(|d| {
                    d.tabs.iter().enumerate().any(|(i, t)| i != d.at && t.1.is_opening_or_open(&path))
                });
                if is_other {
                    show_error(hwnd, "Elige otro nombre: ese archivo está abierto en otra pestaña.");
                    return;
                }
                commit(hwnd);
                with(|a| a.save(Some(path), None));
            }
        }
        Action::PrintDialog => {
            if accepts_marks(hwnd) {
                print_dialog(hwnd);
            }
        }
        Action::FullScreen => toggle_full_screen(hwnd),
        Action::Slides => toggle_slides(hwnd),
        Action::Copy(text) => copy(hwnd, &text),
        Action::CopyImage(w, h, pixels) => {
            let is_done = copy_image(hwnd, (w, h), &pixels);
            with(|a| {
                if is_done {
                    a.tell("Zona copiada como imagen. Pégala donde quieras");
                } else {
                    a.warn("No se pudo copiar la imagen");
                }
            });
        }
        Action::TwoWindows => two_windows(hwnd),
        Action::Reopen => reopen(hwnd),
        Action::Browse(uri) => browse(hwnd, &uri),
        Action::ShowError(e) => {
            log::error("aviso", &e);
            show_error(hwnd, &e);
        }
        Action::ChooseBatch => {
            if let Some(folder) = choose_folder(hwnd) {
                with(|a| a.ask_batch(folder));
            }
        }
        Action::Scan { with_text } => {
            if let Some(output) = choose_output_for(hwnd, PDF, "pdf", "Escaneo", None) {
                if is_open(&output) {
                    show_error(hwnd, "Elige otro nombre: ese archivo está abierto en una pestaña.");
                    return;
                }
                with(|a| a.worker.scan(output, with_text));
            }
        }
        Action::Compare(look) => {
            let Some(old) = choose_files(hwnd, ("Versión anterior del documento", "*.pdf"), false).pop() else {
                return;
            };
            let Some(output) = choose_output(hwnd, PDF, "pdf", " comparado") else { return };
            if app::is_same_file(&output, &old) || is_open(&output) {
                show_error(hwnd, "Elige otro nombre: ese archivo es uno de los originales.");
                return;
            }
            with(|a| a.worker.compare(old, output, look));
        }
        Action::Redact => {
            let question = "Se borrará para siempre lo que hay bajo las marcas.\n\n\
                            • Las páginas marcadas pasan a ser una imagen; el texto que queda a la vista se podrá \
                            seguir buscando.\n\
                            • De todo el documento se quitan también el autor y demás propiedades, el índice, los \
                            adjuntos y los campos de formulario, porque podrían repetir el dato.\n\n¿Aplicar la censura?";
            if ask(hwnd, question, MB_YESNO) == IDYES {
                // Primero se atiende lo que llegó mientras tanto: puede haber quitado las marcas.
                let waiting = with(App::drain_events).unwrap_or_default();
                with(App::redact);
                for action in waiting {
                    run(hwnd, action);
                }
            }
        }
        Action::ShowLog => match log::file().filter(|f| f.exists()) {
            Some(file) => shell(hwnd, &wide(&file.to_string_lossy()), None),
            None => {
                with(|a| a.tell("No hay errores anotados en este equipo"));
            }
        },
        Action::ChooseStamp { is_signature } => {
            if let Some(path) = choose_files(hwnd, ("Imágenes", &images), false).pop() {
                match convert::load_image(&path) {
                    Ok(image) => {
                        with(|a| a.prepare_image(image, is_signature));
                    }
                    Err(e) => show_error(hwnd, &e),
                }
            }
        }
        Action::PickFont(at) => {
            let Some((current, theme)) = with(|a| (a.letter().0.to_owned(), a.theme)) else { return };
            let is_debug = env::var_os(DEBUG_POSITION).is_some() && env::var_os(DEBUG_FOCUS).is_none();
            if let Some(name) = picker::choose(hwnd, at, fonts::families(), &current, theme, !is_debug) {
                with(|a| a.set_look(Look::Font(name)));
            }
        }
        Action::PickTab(at) => {
            let Some(tabs) = with(|a| a.hidden_tabs()) else { return };
            let names: Vec<String> = tabs.iter().map(|t| i18n::tr(t.1).into_owned()).collect();
            if let Some(i) = pick(hwnd, at, &names, None) {
                with(|a| a.open_tab(tabs[i].0));
            }
        }
        Action::PickSize(at) => {
            let Some(current) = with(|a| a.letter().1) else { return };
            let names = app::SIZES.map(|s| s.to_string());
            let now = app::SIZES.iter().position(|s| f32::from(*s) == current);
            if let Some(size) = pick(hwnd, at, &names, now) {
                with(|a| a.set_look(Look::Size(app::SIZES[size].into())));
            }
        }
        Action::InsertPdf => insert_pages(hwnd),
        Action::Export(kind) => export(hwnd, kind),
        Action::Make(kind) => make(hwnd, kind),
        Action::ChooseCertificate => match sign::choose(hwnd) {
            Ok(Some(certificate)) => {
                with(|a| a.ask_signing(certificate, Vec::new()));
            }
            Ok(None) => {}
            Err(e) => show_error(hwnd, &e),
        },
        Action::ChooseToSign => {
            let files = choose_files(hwnd, PDF, true);
            if files.is_empty() {
                return;
            }
            match sign::choose(hwnd) {
                Ok(Some(certificate)) => {
                    with(|a| a.ask_signing(certificate, files));
                }
                Ok(None) => {}
                Err(e) => show_error(hwnd, &e),
            }
        }
        Action::ChooseBook => {
            let filter = ("Libro de Excel", "*.xlsx;*.xlsm;*.xls;*.ods");
            let Some(path) = choose_files(hwnd, filter, false).pop() else { return };
            match merge::read(&path) {
                Ok(book) => {
                    let folder = path.parent().map(Path::to_owned).unwrap_or_default();
                    with(|a| a.ask_merge(book, folder));
                }
                Err(e) => show_error(hwnd, &e),
            }
        }
        Action::ChooseForms => {
            let files = choose_files(hwnd, PDF, true);
            let Some(first) = files.first() else { return };
            let filter = ("Libro de Excel", "*.xlsx");
            let Some(output) = choose_output_for(hwnd, filter, "xlsx", " datos", Some(first)) else { return };
            with(|a| a.worker.form_data(files, output));
        }
        Action::Sign(signing, files) if files.is_empty() => make(hwnd, orders::Make::Signed(signing)),
        Action::Sign(signing, files) => {
            with(|a| a.worker.sign_all(files, signing));
        }
        Action::ChooseEmblem(mut signing, files) => {
            if let Some(path) = choose_files(hwnd, ("Imágenes", &images), false).pop() {
                match emblem::Emblem::choose(&path) {
                    Ok(logo) => {
                        signing.emblem = Some(logo);
                        run(hwnd, Action::Sign(signing, files));
                    }
                    Err(e) => show_error(hwnd, &e),
                }
            }
        }
        Action::ChooseDossier => {
            let all = format!("*.pdf;{images};{}", patterns(&office::OFFICE_EXTENSIONS));
            let files = choose_files(hwnd, ("PDF, imágenes y Office", &all), true);
            if !files.is_empty() {
                with(|a| a.ask_dossier(files));
            }
        }
        Action::Dossier(inputs, dossier) => {
            let Some(output) = choose_output_for(hwnd, PDF, "pdf", "Expediente", inputs.first().map(PathBuf::as_path))
            else {
                return;
            };
            if inputs.iter().any(|i| app::is_same_file(i, &output)) || is_open(&output) {
                show_error(hwnd, "Elige otro nombre: ese archivo es uno de los originales.");
                return;
            }
            with(|a| a.worker.dossier(inputs, dossier, output));
        }
        Action::SplitLot { marker, template } => {
            if let Some(folder) = choose_folder(hwnd) {
                let source = with(|a| a.path().map(dossier::display_name)).flatten().unwrap_or_default();
                with(|a| a.worker.order(orders::Order::SplitLot { marker, template, source, folder }));
            }
        }
        Action::Sheets(names) => {
            if let Some(output) = choose_output_for(hwnd, PDF, "pdf", "Hojas separadoras", None) {
                if is_open(&output) {
                    show_error(hwnd, "Elige otro nombre: ese archivo está abierto en una pestaña.");
                    return;
                }
                with(|a| a.worker.sheets(names, output));
            }
        }
        Action::ChooseSearchFolder => {
            if let Some(folder) = choose_folder(hwnd) {
                with(|a| a.ask_search(folder));
            }
        }
        Action::OpenHit { path, query } => {
            open(hwnd, path);
            with(|a| a.search_when_ready(query));
        }
        Action::ToggleWatch => {
            if let Some(watch) = WATCH.take() {
                let name = watch.folder.file_name().unwrap_or(watch.folder.as_os_str()).to_string_lossy().into_owned();
                with(|a| a.tell(&format!("Se dejó de vigilar «{name}»")));
            } else if let Some(folder) = choose_folder(hwnd) {
                with(|a| a.ask_watch(folder));
            }
        }
        Action::Watch(folder, task) => {
            let watch = with(|a| {
                a.tell("Carpeta vigilada: los archivos que lleguen se guardarán en «Procesados»");
                a.worker.watch(folder, task)
            });
            WATCH.set(watch);
        }
        Action::Repair => {
            let Some(input) = choose_files(hwnd, PDF, false).pop() else { return };
            let Some(output) = choose_output_for(hwnd, PDF, "pdf", " reparado", Some(&input)) else { return };
            if app::is_same_file(&output, &input) || is_open(&output) {
                show_error(hwnd, "Elige otro nombre: el archivo dañado se conserva tal como está.");
                return;
            }
            with(|a| a.worker.repair(input, output));
        }
        Action::ChooseAttachment => {
            if let Some(path) = choose_files(hwnd, ("Todos los archivos", "*.*"), false).pop() {
                with(|a| a.worker.order(orders::Order::Attach(path)));
            }
        }
        Action::ChooseModel => {
            if let Some(path) = choose_files(hwnd, ("Modelo del asistente", "*.gguf"), false).pop() {
                with(|a| a.worker.install_model(Err(path)));
            }
        }
        Action::SaveAttachment { at, name } => {
            let name = details::safe_name(&name);
            let kind = extension(Path::new(&name));
            let stem = name.strip_suffix(&format!(".{kind}")).unwrap_or(&name).to_owned();
            let kind = if kind.is_empty() { "bin".to_owned() } else { kind };
            let folder = with(|a| a.path().map(|p| p.with_file_name(&stem).with_extension("x"))).flatten();
            let source = folder.unwrap_or_else(|| PathBuf::from(format!("{stem}.x")));
            let pattern = format!("*.{kind}");
            if let Some(path) = choose_output_for(hwnd, ("Archivo adjunto", &pattern), &kind, "", Some(&source)) {
                with(|a| a.worker.order(orders::Order::Extract { at, path }));
            }
        }
        Action::FromOffice(kind) => {
            let filter = match kind {
                Kind::Word => ("Documentos de Word", "*.docx;*.doc;*.rtf;*.odt"),
                Kind::Excel => ("Libros de Excel", "*.xlsx;*.xls;*.csv"),
                Kind::PowerPoint => ("Presentaciones", "*.pptx;*.ppt;*.pps"),
            };
            combine(hwnd, choose_files(hwnd, filter, true));
        }
        Action::FromImages => combine(hwnd, choose_files(hwnd, ("Imágenes", &images), true)),
        Action::Merge => {
            let all = format!("*.pdf;{images};{}", patterns(&office::OFFICE_EXTENSIONS));
            combine(hwnd, choose_files(hwnd, ("PDF, imágenes y Office", &all), true));
        }
        Action::Confirm(question, edit) => {
            if ask(hwnd, question, MB_YESNO) == IDYES {
                with(|a| a.worker.edit(*edit));
            }
        }
        Action::MissingFont { version, edit, font } => {
            let question = format!(
                "El documento no incluye todas las letras de la fuente «{}» y no está instalada en este equipo.\n\n\
                 ¿Buscarla en Google Fonts e instalarla para tu usuario?\n\nSi eliges No, se usará una fuente parecida.",
                font.family
            );
            match ask(hwnd, &question, MB_YESNOCANCEL) {
                IDYES => {
                    with(|a| a.worker.edit_with_download(version, *edit, font));
                }
                IDNO => {
                    with(|a| a.worker.change(Change::EditVersion(version, *edit)));
                }
                _ => {}
            }
        }
        Action::Launch(path) => launch(hwnd, &path),
        Action::Reveal(path) => {
            let argument = wide(&format!("/select,\"{}\"", path.display()));
            let explorer = windows_folder().join("explorer.exe");
            shell(hwnd, &wide(&explorer.to_string_lossy()), Some(&argument));
        }
    }
}

/// Aplica lo que se estuviera escribiendo sobre la página.
fn commit(hwnd: HWND) {
    if let Some(action) = with(App::commit_inline).flatten() {
        run(hwnd, action);
    }
}

/// Avisa si quedan marcas de censura sin aplicar: lo que hay debajo seguiría a la vista.
fn accepts_marks(hwnd: HWND) -> bool {
    match with(|a| a.unapplied_marks()).unwrap_or(0) {
        0 => true,
        n => {
            let question = format!(
                "Hay {n} zonas marcadas para censurar que todavía NO se han censurado: su contenido seguirá visible.\n\n\
                 ¿Continuar sin censurar?"
            );
            ask(hwnd, &question, MB_YESNO) == IDYES
        }
    }
}

/// Si el archivo está abierto en alguna pestaña.
fn is_open(path: &Path) -> bool {
    DESK.with_borrow(|d| d.tabs.iter().any(|t| t.1.is_opening_or_open(path)))
}

/// Cierra el programa, preguntando por cada documento con cambios.
/// Cierra todos los documentos y termina. Si `then` es una instalación, la inicia justo antes de salir.
/// Archivos abiertos, por orden de pestaña.
fn open_paths() -> Vec<PathBuf> {
    DESK.with_borrow(|d| d.tabs.iter().filter_map(|t| t.1.path().map(Path::to_owned)).collect())
}

fn remember_session(session: Vec<PathBuf>) {
    if let Some((_, settings)) = with(|a| a.shared())
        && !settings.borrow().is_second
    {
        settings.borrow_mut().session = session;
        settings.borrow().save();
    }
}

/// Abre lo que quedó abierto la última vez. Lo que ya no está se pasa por alto.
fn reopen(hwnd: HWND) {
    let session = with(|a| a.shared().1.borrow().session.clone()).unwrap_or_default();
    let found: Vec<PathBuf> = session.into_iter().filter(|p| p.is_file()).collect();
    if found.is_empty() {
        with(|a| a.tell("Esos documentos ya no están en su sitio"));
    }
    for path in found {
        open(hwnd, path);
    }
}

/// Sitio de la segunda ventana, tal como lo recibe el programa.
const SECOND: &str = "--ventana=";
/// Hay organizadores de ventanas que centran toda la que aparece: al poco rato vuelve a su mitad, una sola vez.
const TIMER_PLACE: usize = 5;

thread_local! {
    static HALF: Cell<(i32, i32, i32, i32)> = const { Cell::new((0, 0, 0, 0)) };
}

fn place(argument: &str) -> Option<(i32, i32, i32, i32)> {
    let numbers: Vec<i32> = argument.strip_prefix(SECOND)?.split(',').filter_map(|n| n.parse().ok()).collect();
    let [x, y, w, h] = numbers[..] else { return None };
    (w > 0 && h > 0).then_some((x, y, w, h))
}

/// Pasa el documento a otra ventana y pone las dos una junto a otra.
fn two_windows(hwnd: HWND) {
    let Some(path) = with(|a| a.path().map(Path::to_owned)).flatten() else { return };
    let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: ventana propia y estructura local con su tamaño.
    let r = unsafe {
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor);
        monitor.rcWork
    };
    let (half, height) = ((r.right - r.left) / 2, r.bottom - r.top);
    let started = env::current_exe().and_then(|exe| {
        let place = format!("{SECOND}{},{},{half},{height}", r.left + half, r.top);
        std::process::Command::new(exe).arg(place).arg(&path).spawn()
    });
    if started.is_err() {
        show_error(hwnd, "No se pudo abrir otra ventana.");
        return;
    }
    // SAFETY: ventana propia.
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        SetWindowPos(hwnd, ptr::null_mut(), r.left, r.top, half, height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    // Con otros documentos abiertos, este se queda solo en la ventana nueva.
    if DESK.with_borrow(|d| d.tabs.len()) > 1 {
        run(hwnd, Action::CloseTab(None));
    }
}

fn close_all(hwnd: HWND, then: &Action) {
    commit(hwnd);
    let session = open_paths();
    loop {
        let waiting = |a: &App| a.is_dirty() || a.is_saving() || a.worker.is_busy() || a.worker.is_printing();
        let Some(index) = DESK.with_borrow(|d| d.tabs.iter().position(|t| waiting(&t.1))) else { break };
        activate(hwnd, index);
        if !can_leave(hwnd, then) {
            return;
        }
        // Ya se decidió descartarlo: no se vuelve a preguntar por él.
        remove_tab(hwnd);
    }
    with(App::remember_page);
    if let Action::Install(installer) = then
        && let Err(e) = installer.run(&windows_folder())
    {
        log::error("actualización", &e);
        show_error(hwnd, &e);
        return;
    }
    remember_session(session);
    // SAFETY: ventana propia, desde su hilo.
    unsafe { DestroyWindow(hwnd) };
}

/// Pregunta por los cambios sin guardar. Si se eligen guardar, `then` seguirá al terminar.
fn can_leave(hwnd: HWND, then: &Action) -> bool {
    commit(hwnd);
    // Un guardado a medias se deja terminar; después se sigue cerrando.
    if with(|a| a.after_saving(then)).unwrap_or(false) {
        return false;
    }
    let state = with(|a| (a.is_dirty(), a.worker.is_busy() || a.worker.is_printing()));
    let Some((dirty, busy)) = state else { return false };
    if busy {
        let question = "Hay un trabajo en curso. Si cierras ahora, quedará incompleto.\n\n¿Cerrar de todos modos?";
        if ask(hwnd, question, MB_YESNO) != IDYES {
            return false;
        }
    }
    if !dirty {
        return true;
    }
    let name = with(|a| a.file_name()).unwrap_or_default();
    match ask(hwnd, &format!("¿Guardar los cambios de «{name}»?"), MB_YESNOCANCEL) {
        IDYES => {
            if accepts_marks(hwnd) {
                with(|a| a.save(None, Some(then.clone())));
            }
            false
        }
        IDNO => true,
        _ => false,
    }
}

fn ask(hwnd: HWND, question: &str, buttons: u32) -> i32 {
    // SAFETY: cadenas terminadas en NUL, vivas durante la llamada.
    unsafe { MessageBoxW(hwnd, wide(&tr(question)).as_ptr(), wide("RustPDF").as_ptr(), buttons | MB_ICONQUESTION) }
}

fn show_error(hwnd: HWND, text: &str) {
    // SAFETY: cadenas terminadas en NUL, vivas durante la llamada.
    unsafe { MessageBoxW(hwnd, wide(&tr(text)).as_ptr(), wide("RustPDF").as_ptr(), MB_ICONERROR) };
}

/// Elige uno o varios archivos, ordenados por nombre. Vacío si se cancela.
fn choose_files(hwnd: HWND, (label, pattern): (&str, &str), several: bool) -> Vec<PathBuf> {
    let mut buf = vec![0u16; 65_536];
    let filter = wide(&format!("{}\0{pattern}\0{}\0*.*\0", tr(label), tr("Todos los archivos")));
    let multiple = if several { OFN_ALLOWMULTISELECT } else { 0 };
    let mut info = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_EXPLORER | multiple,
        ..Default::default()
    };
    // SAFETY: los búferes viven durante la llamada y se declara su tamaño real.
    if unsafe { GetOpenFileNameW(&mut info) } == 0 {
        return Vec::new();
    }
    selected_paths(&buf)
}

/// Interpreta la respuesta del diálogo: una ruta, o una carpeta seguida de varios nombres.
fn selected_paths(buf: &[u16]) -> Vec<PathBuf> {
    let mut parts: Vec<PathBuf> =
        buf.split(|&c| c == 0).take_while(|p| !p.is_empty()).map(|p| OsString::from_wide(p).into()).collect();
    if parts.len() > 1 {
        let folder = parts.remove(0);
        parts.iter_mut().for_each(|name| *name = folder.join(&name));
        parts.sort();
    }
    parts
}

/// Elige una carpeta.
fn choose_folder(hwnd: HWND) -> Option<PathBuf> {
    let title = wide(&tr("Carpeta con los archivos"));
    let info = BROWSEINFOW {
        hwndOwner: hwnd,
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_NONEWFOLDERBUTTON,
        ..Default::default()
    };
    let mut buf = [0u16; 32_768];
    // SAFETY: estructura y búfer locales; la lista que devuelve Windows se libera una vez.
    let found = unsafe {
        let list = SHBrowseForFolderW(&info);
        if list.is_null() {
            return None;
        }
        let found = SHGetPathFromIDListEx(list, buf.as_mut_ptr(), buf.len() as u32, GPFIDL_DEFAULT) != 0;
        CoTaskMemFree(list.cast());
        found
    };
    found.then(|| selected_paths(&buf).pop()).flatten()
}

/// Pide dónde guardar, con un nombre propuesto a partir del documento abierto.
fn choose_output(hwnd: HWND, (label, pattern): (&str, &str), kind: &str, suffix: &str) -> Option<PathBuf> {
    let current = with(|a| a.path().map(Path::to_owned)).flatten();
    choose_output_for(hwnd, (label, pattern), kind, suffix, current.as_deref())
}

fn choose_output_for(
    hwnd: HWND,
    (label, pattern): (&str, &str),
    kind: &str,
    suffix: &str,
    source: Option<&Path>,
) -> Option<PathBuf> {
    let stem = source.and_then(Path::file_stem).unwrap_or_default().to_string_lossy();
    let folder = source.and_then(Path::parent).map(|p| wide(&p.to_string_lossy()));
    let mut buf = vec![0u16; 32_768];
    let suffix = match suffix.strip_prefix(' ') {
        Some(word) => format!(" {}", tr(word)),
        None => tr(suffix).into_owned(),
    };
    for (slot, c) in buf.iter_mut().zip(format!("{stem}{suffix}.{kind}").encode_utf16()) {
        *slot = c;
    }
    let (filter, extension) = (wide(&format!("{}\0{pattern}\0", tr(label))), wide(kind));
    let mut info = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        lpstrInitialDir: folder.as_ref().map_or(ptr::null(), |f| f.as_ptr()),
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_OVERWRITEPROMPT | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    // SAFETY: los búferes viven durante la llamada y se declara su tamaño real.
    let chosen = unsafe { GetSaveFileNameW(&mut info) } != 0;
    chosen.then(|| selected_paths(&buf).pop()).flatten()
}

/// Exporta el documento abierto. No se permite escribir encima del propio original.
fn export(hwnd: HWND, kind: Export) {
    if !accepts_marks(hwnd) {
        return;
    }
    let (filter, extension, suffix) = match &kind {
        Export::Word => (("Documento de Word", "*.docx"), "docx", ""),
        Export::Excel => (("Libro de Excel", "*.xlsx"), "xlsx", ""),
        Export::PowerPoint => (("Presentación de PowerPoint", "*.pptx"), "pptx", ""),
        Export::Text => (("Archivo de texto", "*.txt"), "txt", ""),
        Export::Images => (("Imágenes JPG", "*.jpg"), "jpg", ""),
        Export::Extract(_) => (PDF, "pdf", " extracto"),
        Export::Split => (PDF, "pdf", " página"),
        Export::Ranges(_) => (PDF, "pdf", " páginas"),
        Export::Protect(_) => (PDF, "pdf", " protegido"),
        Export::Unlock => (PDF, "pdf", " sin contraseña"),
    };
    if let Some(output) = choose_output(hwnd, filter, extension, suffix) {
        if is_open(&output) {
            show_error(hwnd, "Elige otro nombre: ese archivo está abierto en una pestaña.");
            return;
        }
        with(|a| a.worker.export(kind, output));
    }
}

/// Crea un archivo nuevo a partir del documento abierto.
fn make(hwnd: HWND, kind: orders::Make) {
    use orders::{Make, Order, TranslatedAs};
    if !accepts_marks(hwnd) {
        return;
    }
    let (filter, extension, suffix) = match kind {
        Make::Compressed(_) => (PDF, "pdf", " comprimido"),
        Make::PerSheet(_) => (PDF, "pdf", " varias por hoja"),
        Make::Archive => (PDF, "pdf", " PDFA"),
        Make::Comments => (("Hoja de cálculo", "*.csv"), "csv", " comentarios"),
        Make::Translated(.., TranslatedAs::SameLook | TranslatedAs::Both) => (PDF, "pdf", " traducido"),
        Make::Handwriting => (("Archivo de texto", "*.txt"), "txt", " transcripción"),
        Make::Translated(..) => (("Documento de Word", "*.docx"), "docx", " traducido"),
        Make::Signed(_) => (PDF, "pdf", " firmado"),
        Make::Validation(..) => (("Página web", "*.html"), "html", " validación"),
        Make::Audit(_) => (("Página web", "*.html"), "html", " accesibilidad"),
    };
    let Some(output) = choose_output(hwnd, filter, extension, suffix) else { return };
    if is_open(&output) {
        show_error(hwnd, "Elige otro nombre: ese archivo está abierto en una pestaña.");
        return;
    }
    with(|a| a.worker.order(Order::Make(kind, output)));
}

fn combine(hwnd: HWND, inputs: Vec<PathBuf>) {
    let Some(first) = inputs.first() else { return };
    if with(|a| a.worker.is_busy()).unwrap_or(true) {
        show_error(hwnd, "Espera a que termine el trabajo en curso.");
        return;
    }
    let suffix = if inputs.len() > 1 { " unido" } else { "" };
    if let Some(output) = choose_output_for(hwnd, PDF, "pdf", suffix, Some(first)) {
        if inputs.iter().any(|i| app::is_same_file(i, &output)) || is_open(&output) {
            show_error(hwnd, "Elige otro nombre: ese archivo es uno de los originales.");
            return;
        }
        with(|a| {
            a.worker.combine(inputs, output);
            a.redraw();
        });
    }
}

/// Inserta las páginas de otro PDF después de la actual.
fn insert_pages(hwnd: HWND) {
    let Some(path) = choose_files(hwnd, PDF, false).pop() else { return };
    match std::fs::read(&path) {
        Ok(data) => {
            with(|a| a.worker.edit(Edit::InsertPdf { at: a.current_page() + 1, data }));
        }
        Err(e) => show_error(hwnd, &format!("No se pudo leer «{}»: {e}", path.display())),
    }
}

/// Abre un resultado: los PDF en una pestaña y lo demás con su programa.
fn launch(hwnd: HWND, path: &Path) {
    if extension(path) == "pdf" {
        open(hwnd, path.to_owned());
    } else {
        shell(hwnd, &wide(&path.to_string_lossy()), None);
    }
}

fn shell(hwnd: HWND, file: &[u16], argument: Option<&[u16]>) {
    let argument = argument.map_or(ptr::null(), <[u16]>::as_ptr);
    // SAFETY: cadenas terminadas en NUL, vivas durante la llamada.
    unsafe { ShellExecuteW(hwnd, wide("open").as_ptr(), file.as_ptr(), argument, ptr::null(), SW_SHOWNORMAL) };
}

fn print_dialog(hwnd: HWND) {
    let Some((count, current, title)) = with(|a| (a.page_count(), a.current_page(), a.file_name())) else { return };
    let limit = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
    let mut info = PRINTDLGW {
        lStructSize: size_of::<PRINTDLGW>() as u32,
        hwndOwner: hwnd,
        Flags: PD_RETURNDC | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE,
        nFromPage: limit(current + 1),
        nToPage: limit(current + 1),
        nMinPage: 1,
        nMaxPage: limit(count),
        nCopies: 1,
        ..Default::default()
    };
    // SAFETY: estructura local bien dimensionada; los bloques devueltos se liberan una vez.
    let accepted = unsafe {
        let ok = PrintDlgW(&mut info) != 0;
        for block in [info.hDevMode, info.hDevNames] {
            if !block.is_null() {
                GlobalFree(block);
            }
        }
        ok && !info.hDC.is_null()
    };
    if !accepted {
        return;
    }
    let pages = if info.Flags & PD_PAGENUMS != 0 {
        let (from, to) = (usize::from(info.nFromPage), usize::from(info.nToPage));
        from.min(to).max(1) - 1..from.max(to).min(count)
    } else {
        0..count
    };
    // SAFETY: `PrintDlgW` acaba de crear este contexto y nadie más lo usa.
    match unsafe { print::Printer::start(info.hDC, &title, None) } {
        Ok(printer) => {
            with(|a| a.worker.print(PrintJob { printer, pages }));
        }
        Err(e) => show_error(hwnd, &e),
    }
}

fn browse(hwnd: HWND, uri: &str) {
    let lower = uri.to_ascii_lowercase();
    if !["http://", "https://", "mailto:"].iter().any(|p| lower.starts_with(p)) {
        show_error(hwnd, "Este enlace no es una dirección web ni de correo, así que se bloqueó.");
        return;
    }
    if ask(hwnd, &format!("¿Abrir este enlace?\n\n{uri}"), MB_YESNO) == IDYES {
        shell(hwnd, &wide(uri), None);
    }
}

/// Copia unos píxeles BGRX, de arriba abajo, como imagen.
fn copy_image(hwnd: HWND, (w, h): (i32, i32), pixels: &[u32]) -> bool {
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: h,
        biPlanes: 1,
        biBitCount: 32,
        // 300 puntos por pulgada: así mantiene su tamaño al pegarla.
        biXPelsPerMeter: 11_811,
        biYPelsPerMeter: 11_811,
        ..Default::default()
    };
    // SAFETY: el bloque tiene sitio para la cabecera y todas las filas, que van de abajo arriba; pasa a ser de
    // Windows si `SetClipboardData` lo acepta.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, size_of::<BITMAPINFOHEADER>() + mem::size_of_val(pixels));
        let data = if block.is_null() { ptr::null_mut() } else { GlobalLock(block).cast::<BITMAPINFOHEADER>() };
        if data.is_null() {
            return false;
        }
        data.write_unaligned(header);
        let mut row = data.add(1).cast::<u32>();
        for line in pixels.chunks_exact(w as usize).rev() {
            ptr::copy_nonoverlapping(line.as_ptr(), row, line.len());
            row = row.add(line.len());
        }
        GlobalUnlock(block);
        let mut is_done = false;
        if OpenClipboard(hwnd) != 0 {
            EmptyClipboard();
            is_done = !SetClipboardData(CF_DIB.into(), block).is_null();
            CloseClipboard();
        }
        if !is_done {
            GlobalFree(block);
        }
        is_done
    }
}

fn copy(hwnd: HWND, text: &str) {
    let units = wide(text);
    // SAFETY: el bloque tiene el tamaño del texto; pasa a ser de Windows si `SetClipboardData` lo acepta.
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return;
        }
        EmptyClipboard();
        let block = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
        if !block.is_null() {
            let data = GlobalLock(block).cast::<u16>();
            if !data.is_null() {
                ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
                GlobalUnlock(block);
            }
            if data.is_null() || SetClipboardData(CF_UNICODETEXT.into(), block).is_null() {
                GlobalFree(block);
            }
        }
        CloseClipboard();
    }
}

/// Empieza o termina la presentación en el monitor donde está la ventana.
fn toggle_slides(hwnd: HWND) {
    let Some((is_on, is_full)) = with(|a| (a.is_presenting(), a.is_full_screen())) else { return };
    let state = if is_on {
        if with(App::stop_slides) == Some(false) {
            toggle_full_screen(hwnd);
        }
        ES_CONTINUOUS
    } else {
        if with(|a| a.page_count()).unwrap_or(0) == 0 {
            return;
        }
        commit(hwnd);
        if !is_full {
            toggle_full_screen(hwnd);
        }
        with(|a| a.start_slides(is_full));
        ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
    };
    // SAFETY: solo indicadores. Evita que la pantalla se apague mientras se expone.
    unsafe { SetThreadExecutionState(state) };
}

fn toggle_full_screen(hwnd: HWND) {
    let Some(on) = with(|a| !a.is_full_screen()) else { return };
    // SAFETY: ventana propia y estructuras locales con su tamaño declarado.
    unsafe {
        let frame = WS_OVERLAPPEDWINDOW as isize;
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if on {
            let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            GetWindowPlacement(hwnd, &mut placement);
            PLACEMENT.set(placement);
            let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor);
            let r = monitor.rcMonitor;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style & !frame);
            SetWindowPos(
                hwnd,
                HWND_TOP,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        } else {
            SetWindowLongPtrW(hwnd, GWL_STYLE, style | frame);
            PLACEMENT.with_borrow(|p| SetWindowPlacement(hwnd, p));
            SetWindowPos(
                hwnd,
                ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        }
    }
    with(|a| a.set_full_screen(on));
}

/// Atiende lo que llegó de otras ejecuciones y de los documentos. Con un cuadro abierto se espera: cambiar de pestaña
/// debajo de él haría que se aplicara al documento equivocado.
fn receive(hwnd: HWND) {
    const RETRY_MS: u32 = 500;
    // SAFETY: ventana propia.
    unsafe {
        if IsWindowEnabled(hwnd) == 0 {
            SetTimer(hwnd, TIMER_OPEN, RETRY_MS, None);
            return;
        }
    }
    // De una en una: cada acción puede abrir un cuadro, y entonces las demás vuelven a esperar.
    while let Some((id, action)) = DEFERRED.with_borrow_mut(|d| (!d.is_empty()).then(|| d.remove(0))) {
        // Lo pendiente de una pestaña oculta se hace sobre ella, no sobre la que se ve.
        if !matches!(action, Action::ShowError(_)) {
            let Some(index) = DESK.with_borrow(|d| d.tabs.iter().position(|t| t.0 == id)) else { continue };
            activate(hwnd, index);
        }
        run(hwnd, action);
    }
    for path in INBOX.take() {
        open(hwnd, path);
    }
}

/// Puntos por los que pasó el ratón desde el último aviso. Windows los junta en uno cuando va deprisa, y sin ellos un
/// trazo a mano sale recto a tramos.
fn passed(hwnd: HWND, lp: LPARAM) -> Vec<(i32, i32)> {
    const MOST: usize = 64;
    let now = (low(lp), high(lp));
    // SAFETY: estructuras locales con su tamaño real y ventana propia.
    unsafe {
        let time = GetMessageTime() as u32;
        let (x, y, before) = TRACED.replace((now.0, now.1, time));
        let mut at = POINT { x: now.0, y: now.1 };
        ClientToScreen(hwnd, &mut at);
        // Windows guarda las coordenadas en 16 bits: a la izquierda del monitor principal son negativas.
        let seen = MOUSEMOVEPOINT { x: at.x & 0xFFFF, y: at.y & 0xFFFF, time, dwExtraInfo: 0 };
        let mut all = [MOUSEMOVEPOINT::default(); MOST];
        let size = size_of::<MOUSEMOVEPOINT>() as u32;
        let count = GetMouseMovePointsEx(size, &seen, all.as_mut_ptr(), MOST as i32, GMMP_USE_DISPLAY_POINTS);
        let mut out = Vec::new();
        // Van del más reciente al más antiguo, y el primero es el del propio aviso.
        for p in all.iter().take(usize::try_from(count).unwrap_or(0)).skip(1) {
            let mut at = POINT { x: i32::from(p.x as i16), y: i32::from(p.y as i16) };
            ScreenToClient(hwnd, &mut at);
            // El reloj da la vuelta cada 49 días.
            let is_old = (p.time.wrapping_sub(before) as i32) < 0;
            if is_old || (p.time == before && (at.x, at.y) == (x, y)) {
                break;
            }
            out.push((at.x, at.y));
        }
        out.reverse();
        out
    }
}

fn low(v: isize) -> i32 {
    i32::from(v as i16)
}

fn high(v: isize) -> i32 {
    i32::from((v >> 16) as i16)
}

/// # Safety
/// Solo la llama Windows, con los parámetros propios de cada mensaje.
/// Buscador que muestra una sugerencia mientras está vacío. La de Windows casi no se lee en el tema oscuro.
///
/// # Safety
/// Solo debe llamarla Windows, como subclase del campo.
unsafe extern "system" fn search_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: argumentos tal como los entrega Windows; el contexto de dibujo se devuelve siempre y la fuente
    // pertenece al programa y sigue viva mientras el campo la use.
    unsafe {
        let result = DefSubclassProc(hwnd, msg, wp, lp);
        match msg {
            WM_PAINT if GetWindowTextLengthW(hwnd) == 0 => {
                let dc = GetDC(hwnd);
                if !dc.is_null() {
                    let old = SelectObject(dc, SendMessageW(hwnd, WM_GETFONT, 0, 0) as HGDIOBJ);
                    SetTextColor(dc, HINT.get());
                    SetBkMode(dc, TRANSPARENT as i32);
                    let mut area = RECT::default();
                    GetClientRect(hwnd, &mut area);
                    let text: Vec<u16> = tr("Buscar (Ctrl+F)").encode_utf16().collect();
                    let format = DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
                    DrawTextW(dc, text.as_ptr(), text.len() as i32, &mut area, format);
                    SelectObject(dc, old);
                    ReleaseDC(hwnd, dc);
                }
            }
            // La sugerencia aparece o desaparece entera al cambiar el texto.
            WM_CHAR | WM_KEYDOWN | WM_SETTEXT | WM_PASTE | WM_CUT | WM_CLEAR | WM_UNDO => {
                InvalidateRect(hwnd, ptr::null(), 1);
            }
            _ => {}
        }
        result
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: cada rama interpreta `wp` y `lp` según la documentación de su mensaje.
    unsafe {
        match msg {
            WM_WORKER => {
                let actions = with_tab(wp, App::drain_events).unwrap_or_default();
                if !actions.is_empty() {
                    DEFERRED.with_borrow_mut(|d| d.extend(actions.into_iter().map(|a| (wp, a))));
                    receive(hwnd);
                }
                refresh(hwnd);
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                with(|a| a.paint(dc, ps.rcPaint));
                EndPaint(hwnd, &ps);
                access::update(|| with(|a| a.tree()));
            }
            WM_GETOBJECT => {
                let answer = access::on_get_object(hwnd, WM_ACCESS, wp, lp, || with(|a| a.tree()));
                return answer.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp));
            }
            // Con un cuadro abierto la ventana no atiende clics, tampoco por esta vía.
            WM_ACCESS if IsWindowEnabled(hwnd) == 0 => {}
            WM_ACCESS => {
                let action = with(|a| a.on_request(lp as u64, wp == 1)).flatten();
                after(hwnd, action);
            }
            WM_ACTIVATE => {
                access::set_focused(wp & 0xFFFF != 0);
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_COPYDATA => {
                let Some(data) = (lp as *const COPYDATASTRUCT).as_ref() else { return 0 };
                if data.dwData != OPEN_FILE || data.cbData % 2 != 0 || data.cbData > 65_536 {
                    return 0;
                }
                if data.cbData > 0 && !data.lpData.is_null() {
                    // Los bytes llegan sin garantía de alineación.
                    let units: Vec<u16> = (0..data.cbData as usize / 2)
                        .map(|i| data.lpData.cast::<u16>().add(i).read_unaligned())
                        .collect();
                    INBOX.with_borrow_mut(|b| b.push(OsString::from_wide(&units).into()));
                }
                // Se abre después de responder, para no hacer esperar a quien lo envía.
                PostMessageW(hwnd, WM_OPEN, 0, 0);
                return OPEN_FILE as isize;
            }
            WM_OPEN => {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                if env::var_os(DEBUG_POSITION).is_none() {
                    SetForegroundWindow(hwnd);
                }
                receive(hwnd);
            }
            WM_TIMER if wp == TIMER_OPEN => {
                KillTimer(hwnd, TIMER_OPEN);
                receive(hwnd);
            }
            WM_QUERYENDSESSION => {
                commit(hwnd);
                let dirty = DESK.with(|d| {
                    d.try_borrow().map_or(0, |d| {
                        let tabs = d.tabs.iter().filter(|t| t.1.is_dirty() || t.1.is_saving());
                        tabs.inspect(|t| t.1.worker.back_up_now()).count()
                    })
                });
                if dirty > 0 {
                    ShutdownBlockReasonCreate(hwnd, wide(&tr("Hay documentos sin guardar.")).as_ptr());
                    return 0;
                }
                return 1;
            }
            WM_ENDSESSION if wp != 0 => remember_session(open_paths()),
            WM_ENDSESSION => {
                ShutdownBlockReasonDestroy(hwnd);
            }
            WM_ERASEBKGND => return 1,
            WM_SIZE => {
                with(App::resize);
            }
            WM_DPICHANGED => {
                with(|a| a.set_dpi((wp & 0xFFFF) as u32));
                let r = *(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                with(App::resize);
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lp as *mut MINMAXINFO);
                let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                info.ptMinTrackSize = POINT { x: 960 * dpi / 96, y: 560 * dpi / 96 };
            }
            WM_TIMER if wp == TIMER_PLACE => {
                KillTimer(hwnd, TIMER_PLACE);
                let (x, y, w, h) = HALF.get();
                SetWindowPos(hwnd, ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_TIMER => {
                with(|a| a.on_timer(wp));
            }
            WM_CHAR => {
                with(|a| a.character(wp as u32));
            }
            WM_CLOSE => run(hwnd, Action::Close),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let mut p = POINT { x: low(lp), y: high(lp) };
                ScreenToClient(hwnd, &mut p);
                let notches = f64::from(high(wp as isize)) / WHEEL_DELTA;
                let tilt = msg == WM_MOUSEHWHEEL;
                let notches = if tilt { -notches } else { notches };
                with(|a| a.wheel(notches, (p.x, p.y), wp & MK_CONTROL != 0 && !tilt, tilt || wp & MK_SHIFT != 0));
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                TRACED.set((low(lp), high(lp), GetMessageTime() as u32));
                let action = with(|a| {
                    if msg == WM_LBUTTONDOWN {
                        a.mouse_down(low(lp), high(lp))
                    } else {
                        a.double_click(low(lp), high(lp))
                    }
                });
                match action.flatten() {
                    None => {
                        SetCapture(hwnd);
                        refresh(hwnd);
                    }
                    action => after(hwnd, action),
                }
            }
            WM_MOUSEMOVE => {
                let missed = if with(|a| a.is_tracing()).unwrap_or(false) { passed(hwnd, lp) } else { Vec::new() };
                with(|a| {
                    missed.into_iter().for_each(|(x, y)| a.mouse_move(x, y));
                    a.mouse_move(low(lp), high(lp));
                });
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                with(App::mouse_up);
            }
            WM_SETCURSOR if (lp & 0xFFFF) as u32 == HTCLIENT && wp as HWND == hwnd => {
                let mut p = POINT::default();
                GetCursorPos(&mut p);
                ScreenToClient(hwnd, &mut p);
                let shape = match with(|a| a.cursor(p.x, p.y)) {
                    Some(Pointer::Hand) => IDC_HAND,
                    Some(Pointer::Text) => IDC_IBEAM,
                    Some(Pointer::Cross) => IDC_CROSS,
                    Some(Pointer::Move) => IDC_SIZEALL,
                    Some(Pointer::Widen) => IDC_SIZEWE,
                    Some(Pointer::Resize { rising: true }) => IDC_SIZENESW,
                    Some(Pointer::Resize { rising: false }) => IDC_SIZENWSE,
                    _ => IDC_ARROW,
                };
                SetCursor(LoadCursorW(ptr::null_mut(), shape));
                return 1;
            }
            WM_COMMAND if (wp >> 16) as u32 == EN_CHANGE => {
                with(|a| {
                    if lp as HWND == a.controls.search {
                        a.search_changed();
                    } else if lp as HWND == a.controls.input {
                        a.input_changed();
                    }
                });
            }
            WM_CTLCOLOREDIT => {
                if let Some(brush) = app::field_on_page(lp as HWND, wp as HDC) {
                    return brush;
                }
                let (text, back, brush) = FIELD.get();
                SetTextColor(wp as HDC, text);
                SetBkColor(wp as HDC, back);
                return brush;
            }
            WM_DROPFILES => {
                let drop = wp as HDROP;
                let count = DragQueryFileW(drop, u32::MAX, ptr::null_mut(), 0);
                let mut paths = Vec::new();
                for i in 0..count {
                    let mut buf = vec![0u16; DragQueryFileW(drop, i, ptr::null_mut(), 0) as usize + 1];
                    let n = DragQueryFileW(drop, i, buf.as_mut_ptr(), buf.len() as u32) as usize;
                    paths.push(PathBuf::from(OsString::from_wide(&buf[..n])));
                }
                DragFinish(drop);
                // Los PDF van a su pestaña; lo demás se convierte junto en un solo PDF.
                let (pdfs, others): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| extension(p) == "pdf");
                match <[PathBuf; 1]>::try_from(others) {
                    Ok([one]) => open(hwnd, one),
                    Err(others) => combine(hwnd, others),
                }
                for path in pdfs {
                    open(hwnd, path);
                }
            }
            WM_DESTROY => {
                let tabs = DESK.with(|d| d.try_borrow_mut().map(|mut d| mem::take(&mut d.tabs)).ok());
                drop(tabs);
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_answer_of_the_file_dialog() {
        let units = |s: &str| s.encode_utf16().chain([0, 0, 0]).collect::<Vec<u16>>();
        assert_eq!(selected_paths(&units("C:\\a b\\x.pdf")), [PathBuf::from("C:\\a b\\x.pdf")]);
        let several = selected_paths(&units("C:\\docs\0b.pdf\0a.pdf"));
        assert_eq!(several, [PathBuf::from("C:\\docs\\a.pdf"), PathBuf::from("C:\\docs\\b.pdf")]);
        assert!(selected_paths(&[0; 8]).is_empty());
    }
}
