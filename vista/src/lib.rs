//! Vista previa de PDF en el panel del Explorador de Windows.
//!
//! Windows la carga en `prevhost.exe`, un proceso aparte y con pocos permisos: si falla, el Explorador
//! sigue funcionando. El archivo llega como flujo de datos, sin acceso al disco.

mod pdf;
mod view;

use std::cell::{Cell, RefCell};
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER, E_UNEXPECTED, HINSTANCE, HMODULE, HWND, RECT,
    S_FALSE,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl, IStream};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW,
};
use windows::Win32::System::Ole::{IObjectWithSite, IObjectWithSite_Impl, IOleWindow, IOleWindow_Impl};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithStream, IInitializeWithStream_Impl};
use windows::Win32::UI::Shell::{IPreviewHandler, IPreviewHandler_Impl, IPreviewHandlerFrame};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SetParent, SetWindowPos,
};
use windows_core::{BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result, implement};

/// Identificador de este componente; el instalador lo registra con el mismo valor.
const CLASS: GUID = GUID::from_u128(0x3f1c7a52_8d0e_4b6a_9c41_5e2d7b90a6f3);
/// Un archivo mayor tardaría demasiado en mostrarse y ocuparía mucha memoria.
const MAX_FILE: usize = 300 << 20;

/// Este mismo componente ya cargado, y su carpeta.
fn module() -> Option<(HINSTANCE, PathBuf)> {
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    let mut module = HMODULE::default();
    let mut path = [0u16; 32_768 / 8];
    // SAFETY: con este indicador la dirección no se lee como texto; los búferes son locales.
    let len = unsafe {
        GetModuleHandleExW(flags, PCWSTR(module_address()), &mut module).ok()?;
        GetModuleFileNameW(Some(module), &mut path) as usize
    };
    if len == 0 || len >= path.len() {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(&path[..len]));
    Some((module.into(), path.parent()?.to_owned()))
}

fn module_address() -> *const u16 {
    module as fn() -> _ as *const u16
}

// `Agile = false`: si el objeto se declara apto para cualquier hilo, Windows lo llama desde uno de trabajo, que no
// atiende mensajes, y la ventana se queda en blanco y sin responder.
#[implement(IPreviewHandler, IInitializeWithStream, IObjectWithSite, IOleWindow, Agile = false)]
#[derive(Default)]
struct Preview {
    stream: RefCell<Option<IStream>>,
    site: RefCell<Option<IUnknown>>,
    parent: Cell<HWND>,
    rect: Cell<RECT>,
    window: Cell<HWND>,
}

impl Preview {
    fn close(&self) {
        let window = self.window.take();
        if !window.is_invalid() {
            // SAFETY: ventana creada por este objeto; si su padre ya la destruyó, solo devuelve error.
            let _ = unsafe { DestroyWindow(window) };
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.close();
    }
}

fn read(stream: &IStream) -> Result<Vec<u8>> {
    const PIECE: usize = 1 << 20;
    let mut data = Vec::new();
    loop {
        let start = data.len();
        if start > MAX_FILE {
            return Err(E_FAIL.into());
        }
        data.resize(start + PIECE, 0);
        let mut got = 0;
        // SAFETY: el búfer tiene `PIECE` bytes libres desde `start`.
        unsafe { stream.Read(data[start..].as_mut_ptr().cast(), PIECE as u32, Some(&mut got)) }.ok()?;
        data.truncate(start + (got as usize).min(PIECE));
        if got == 0 {
            return Ok(data);
        }
    }
}

impl IInitializeWithStream_Impl for Preview_Impl {
    fn Initialize(&self, stream: Ref<IStream>, _mode: u32) -> Result<()> {
        *self.stream.borrow_mut() = Some(stream.ok()?.clone());
        Ok(())
    }
}

impl IPreviewHandler_Impl for Preview_Impl {
    fn SetWindow(&self, parent: HWND, rect: *const RECT) -> Result<()> {
        self.parent.set(parent);
        let window = self.window.get();
        if !window.is_invalid() {
            // SAFETY: ventana propia y nueva ventana madre que da Windows.
            unsafe { SetParent(window, Some(parent)) }?;
        }
        self.SetRect(rect)
    }

    fn SetRect(&self, rect: *const RECT) -> Result<()> {
        // SAFETY: Windows pasa un rectángulo válido o nulo.
        let r = unsafe { rect.as_ref() }.copied().ok_or(E_POINTER)?;
        self.rect.set(r);
        let window = self.window.get();
        if window.is_invalid() {
            return Ok(());
        }
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        // SAFETY: ventana propia.
        unsafe { SetWindowPos(window, None, r.left, r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE) }
    }

    fn DoPreview(&self) -> Result<()> {
        if !self.window.get().is_invalid() {
            return Ok(());
        }
        let stream = self.stream.borrow_mut().take().ok_or(E_UNEXPECTED)?;
        let (instance, folder) = module().ok_or(E_FAIL)?;
        let doc = pdf::Document::open(&folder.join("pdfium.dll"), read(&stream)?);
        self.window.set(view::create(self.parent.get(), self.rect.get(), instance, doc)?);
        Ok(())
    }

    fn Unload(&self) -> Result<()> {
        self.close();
        self.stream.take();
        Ok(())
    }

    fn SetFocus(&self) -> Result<()> {
        let window = self.window.get();
        // SAFETY: ventana propia, comprobada antes.
        if window.is_invalid() { Err(S_FALSE.into()) } else { unsafe { SetFocus(Some(window)) }.map(|_| ()) }
    }

    fn QueryFocus(&self) -> Result<HWND> {
        // SAFETY: consulta sin parámetros.
        let focus = unsafe { GetFocus() };
        if focus.is_invalid() { Err(E_FAIL.into()) } else { Ok(focus) }
    }

    fn TranslateAccelerator(&self, message: *const MSG) -> Result<()> {
        // Las teclas que no son nuestras, como el tabulador, vuelven al Explorador.
        let frame = self.site.borrow().as_ref().and_then(|s| s.cast::<IPreviewHandlerFrame>().ok());
        match frame {
            // SAFETY: el mensaje lo da Windows y vale durante la llamada.
            Some(frame) => unsafe { frame.TranslateAccelerator(message) },
            None => Err(S_FALSE.into()),
        }
    }
}

impl IObjectWithSite_Impl for Preview_Impl {
    fn SetSite(&self, site: Ref<IUnknown>) -> Result<()> {
        *self.site.borrow_mut() = site.cloned();
        Ok(())
    }

    fn GetSite(&self, id: *const GUID, out: *mut *mut c_void) -> Result<()> {
        let site = self.site.borrow().clone().ok_or(E_FAIL)?;
        // SAFETY: COM pasa punteros válidos; `query` escribe el resultado o nulo.
        unsafe { site.query(id, out) }.ok()
    }
}

impl IOleWindow_Impl for Preview_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        let window = self.window.get();
        if window.is_invalid() { Err(E_FAIL.into()) } else { Ok(window) }
    }

    fn ContextSensitiveHelp(&self, _enter: BOOL) -> Result<()> {
        Err(windows::Win32::Foundation::E_NOTIMPL.into())
    }
}

#[implement(IClassFactory, Agile = false)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, id: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if out.is_null() || id.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: `out` no es nulo; COM exige dejarlo nulo si hay error.
        unsafe { *out = std::ptr::null_mut() };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let preview: IUnknown = Preview::default().into();
        // SAFETY: punteros comprobados arriba.
        unsafe { preview.query(id, out) }.ok()
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Punto de entrada con el que Windows pide el componente.
///
/// # Safety
/// `class` e `id` deben apuntar a identificadores y `out` a un puntero que se pueda escribir.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(class: *const GUID, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if class.is_null() || id.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: no son nulos y quien llama garantiza que son válidos.
    unsafe {
        *out = std::ptr::null_mut();
        if *class != CLASS {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        IUnknown::from(Factory).query(id, out)
    }
}

/// PDFium no se puede volver a iniciar tras descargarse, así que el componente queda cargado hasta que
/// Windows cierra su proceso.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetPixel, ReleaseDC, SelectObject,
    };
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, SendMessageW, WINDOW_EX_STYLE, WM_KEYDOWN, WM_PRINTCLIENT, WS_POPUP,
    };
    use windows_core::w;

    const W: i32 = 300;
    const H: i32 = 420;

    /// Píxeles oscuros y, de ellos, los de color, de lo que muestra la ventana, sin enseñarla.
    fn ink(window: HWND) -> (usize, usize) {
        // SAFETY: los objetos de dibujo se crean y liberan aquí.
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, W, H);
            let old = SelectObject(dc, bitmap.into());
            SendMessageW(window, WM_PRINTCLIENT, Some(WPARAM(dc.0 as usize)), Some(LPARAM(0)));
            let dark = (0..W * H).map(|i| GetPixel(dc, i % W, i / W).0.to_le_bytes()).filter(|p| p[0] < 100);
            let colour = |p: &[u8; 4]| p[..3].iter().max().zip(p[..3].iter().min()).is_some_and(|(a, b)| a - b > 60);
            let (mut total, mut coloured) = (0, 0);
            for p in dark {
                total += 1;
                coloured += usize::from(colour(&p));
            }
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            (total, coloured)
        }
    }

    #[test]
    fn stays_in_the_thread_that_attends_its_window() {
        let preview: IUnknown = Preview::default().into();
        assert!(preview.cast::<windows_core::imp::IAgileObject>().is_err());
        assert!(IUnknown::from(Factory).cast::<windows_core::imp::IAgileObject>().is_err());
    }

    #[test]
    fn previews_through_com_without_showing_a_window() {
        // PDFium debe estar junto al componente, como en la instalación.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let (_, folder) = module().expect("se encuentra a sí mismo");
        std::fs::copy(root.join("vendor/pdfium/pdfium.dll"), folder.join("pdfium.dll")).expect("se copia");
        let rect = RECT { left: 0, top: 0, right: W, bottom: H };
        for (name, scrolls) in [("basico.pdf", true), ("clave.pdf", false)] {
            let data = std::fs::read(root.join("tests/fixtures").join(name)).expect("se lee");
            // SAFETY: llamadas como las que hace Windows, con punteros locales y una ventana madre oculta.
            unsafe {
                let mut out = std::ptr::null_mut();
                DllGetClassObject(&CLASS, &IClassFactory::IID, &mut out).ok().expect("hay fábrica");
                let factory = IClassFactory::from_raw(out);
                let start: IInitializeWithStream = factory.CreateInstance(None).expect("se crea");
                start.Initialize(&SHCreateMemStream(Some(&data)).expect("hay flujo"), 0).expect("se inicia");
                let parent = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    W,
                    H,
                    None,
                    None,
                    None,
                    None,
                )
                .expect("se crea");
                let handler: IPreviewHandler = start.cast().expect("es vista previa");
                handler.SetWindow(parent, &rect).expect("acepta la ventana");
                handler.DoPreview().expect("se muestra");
                let window = handler.cast::<IOleWindow>().expect("tiene ventana").GetWindow().expect("existe");
                let (first, coloured) = ink(window);
                assert!(coloured * 10 < first, "{name}: el texto negro sale de color ({coloured} de {first})");
                assert!(first > 30, "{name}: {first} píxeles oscuros");
                SendMessageW(window, WM_KEYDOWN, Some(WPARAM(0x23)), Some(LPARAM(0)));
                assert_eq!(ink(window).0 != first, scrolls, "{name}: Fin baja hasta el final");
                handler.Unload().expect("se cierra");
                let _ = DestroyWindow(parent);
            }
        }
    }
}
