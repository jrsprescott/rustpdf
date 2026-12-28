//! Lo mínimo de PDFium para dibujar páginas.

use std::ffi::{c_char, c_int, c_void};
use std::path::Path;
use std::ptr;
use std::sync::{Mutex, OnceLock};

use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_core::{HSTRING, PCSTR};

type Handle = *mut c_void;

/// PDFium no admite dos llamadas a la vez, y Windows puede mostrar varias vistas en el mismo proceso.
static TURN: Mutex<()> = Mutex::new(());
static API: OnceLock<Option<Api>> = OnceLock::new();

#[repr(C)]
#[derive(Default)]
struct Size {
    w: f32,
    h: f32,
}

macro_rules! api {
    ($($name:ident: $symbol:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Api {
            fn load(dll: &Path) -> Option<Self> {
                let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
                // SAFETY: ruta absoluta del pdfium.dll que acompaña a este componente; las firmas
                // son las de sus cabeceras públicas y la biblioteca no se descarga nunca.
                unsafe {
                    let module = LoadLibraryExW(&HSTRING::from(dll), None, flags).ok()?;
                    let api = Self { $($name: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "C" fn($($arg),*) $(-> $ret)?,
                    >(GetProcAddress(module, PCSTR(concat!(stringify!($symbol), "\0").as_ptr()))?),)* };
                    (api.init)();
                    Some(api)
                }
            }
        }
    };
}

api! {
    init: FPDF_InitLibrary();
    load: FPDF_LoadMemDocument64(*const c_void, usize, *const c_char) -> Handle;
    close: FPDF_CloseDocument(Handle);
    count: FPDF_GetPageCount(Handle) -> c_int;
    size: FPDF_GetPageSizeByIndexF(Handle, c_int, *mut Size) -> c_int;
    page: FPDF_LoadPage(Handle, c_int) -> Handle;
    page_close: FPDF_ClosePage(Handle);
    bitmap: FPDFBitmap_CreateEx(c_int, c_int, c_int, *mut c_void, c_int) -> Handle;
    bitmap_close: FPDFBitmap_Destroy(Handle);
    render: FPDF_RenderPageBitmap(Handle, Handle, c_int, c_int, c_int, c_int, c_int, c_int);
}

/// Zona de la ventana que ocupa una página, en píxeles. Puede salirse de ella.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Documento abierto. Solo lo usa el hilo que lo creó.
pub struct Document {
    api: &'static Api,
    handle: Handle,
    /// PDFium lee de aquí mientras el documento está abierto.
    _data: Vec<u8>,
    /// Ancho y alto de cada página, en puntos.
    pub sizes: Vec<(f32, f32)>,
}

impl Document {
    /// `None` si está dañado, pide contraseña o falta PDFium.
    pub fn open(dll: &Path, data: Vec<u8>) -> Option<Self> {
        let _turn = TURN.lock().ok()?;
        let api = API.get_or_init(|| Api::load(dll)).as_ref()?;
        // SAFETY: `data` se guarda en el documento y mover el `Vec` no mueve su contenido.
        let handle = unsafe { (api.load)(data.as_ptr().cast(), data.len(), ptr::null()) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: documento abierto; estructura local.
        let sizes = unsafe {
            (0..(api.count)(handle))
                .map(|i| {
                    let mut size = Size::default();
                    (api.size)(handle, i, &mut size);
                    // Una página sin medidas ocupa como un A4 en vez de desaparecer.
                    if size.w > 0.0 && size.h > 0.0 { (size.w, size.h) } else { (595.0, 842.0) }
                })
                .collect()
        };
        Some(Self { api, handle, _data: data, sizes })
    }

    /// Dibuja una página sobre `pixels`, de `w` × `h` píxeles BGRX.
    pub fn draw(&self, page: usize, pixels: &mut [u32], (w, h): (i32, i32), at: Place) {
        const BGRX: c_int = 3;
        const ANNOTATIONS: c_int = 1;
        let (Ok(index), Ok(width), Ok(height)) = (c_int::try_from(page), usize::try_from(w), usize::try_from(h)) else {
            return;
        };
        if pixels.len() < width * height || pixels.is_empty() {
            return;
        }
        let Ok(_turn) = TURN.lock() else { return };
        // SAFETY: el lienzo cubre `w` × `h` píxeles, comprobado arriba, y todo se cierra al terminar.
        unsafe {
            let page = (self.api.page)(self.handle, index);
            let bitmap = (self.api.bitmap)(w, h, BGRX, pixels.as_mut_ptr().cast(), w * 4);
            if !page.is_null() && !bitmap.is_null() {
                (self.api.render)(bitmap, page, at.x, at.y, at.w, at.h, 0, ANNOTATIONS);
            }
            if !bitmap.is_null() {
                (self.api.bitmap_close)(bitmap);
            }
            if !page.is_null() {
                (self.api.page_close)(page);
            }
        }
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        let _turn = TURN.lock();
        // SAFETY: el documento sigue abierto y no quedan páginas suyas abiertas.
        unsafe { (self.api.close)(self.handle) };
    }
}
