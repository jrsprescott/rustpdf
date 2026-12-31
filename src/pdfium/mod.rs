//! Envoltorio seguro y mínimo sobre `pdfium.dll`.
//!
//! PDFium no admite uso concurrente. Los tipos contienen punteros y `Rc`, así que no son `Send`:
//! todo ocurre en el hilo que llamó a [`Library::load`].

mod edit;

pub use edit::{
    Align, AnnotInfo, Around, Band, Dash, Drawn, Edit, Ends, Family, Flow, Flush, Folio, IMAGE, Image, LineInfo,
    MEASURE_SIZE, Markup, Measured, Numbers, Numerals, OcrWord, Place, Rgb, Shape, Target, TextSpan, TextStyle, Typed,
    Written,
};

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_int, c_ulong, c_void};
use std::fmt;
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::{thread, time};

use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use crate::crypt::Rights;
use crate::text::{PageText, Rect, TextChar};

type Handle = *mut c_void;

const BITMAP_BGRX: c_int = 3;
const RENDER_ANNOTATIONS: c_int = 0x01;
const RENDER_PRINTING: c_int = 0x800;
const ERROR_PASSWORD: c_ulong = 4;
const ACTION_GOTO: c_ulong = 1;
const ACTION_URI: c_ulong = 3;
/// Resolución con la que se normalizan coordenadas de página a 0..1.
const NORMAL_SPAN: c_int = 1 << 20;
/// Tope de caracteres por página: evita que un PDF malicioso agote la memoria.
const MAX_PAGE_CHARS: c_int = 2_000_000;
const MAX_PAGE_LINKS: usize = 10_000;
/// Píxeles de un dibujo: unos 400 MB.
const MAX_PIXELS: usize = 100_000_000;

#[repr(C)]
struct FileAccess {
    len: c_ulong,
    get_block: unsafe extern "C" fn(*mut c_void, c_ulong, *mut u8, c_ulong) -> c_int,
    param: *mut c_void,
}

#[repr(C)]
#[derive(Default)]
struct SizeF {
    width: f32,
    height: f32,
}

#[repr(C)]
#[derive(Default)]
struct RectF {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

/// Interfaz que PDFium exige para dibujar los campos de formulario.
///
/// Solo se dibuja: no se envían eventos, así que las funciones no hacen nada, pero deben existir
/// porque PDFium no comprueba si son nulas.
#[repr(C)]
struct FormInfo {
    version: c_int,
    release: Option<unsafe extern "C" fn(*mut FormInfo)>,
    invalidate: unsafe extern "C" fn(*mut FormInfo, Handle, f64, f64, f64, f64),
    output_selected_rect: unsafe extern "C" fn(*mut FormInfo, Handle, f64, f64, f64, f64),
    set_cursor: unsafe extern "C" fn(*mut FormInfo, c_int),
    set_timer: unsafe extern "C" fn(*mut FormInfo, c_int, *mut c_void) -> c_int,
    kill_timer: unsafe extern "C" fn(*mut FormInfo, c_int),
    local_time: unsafe extern "C" fn(*mut FormInfo) -> SystemTime,
    on_change: unsafe extern "C" fn(*mut FormInfo),
    page: unsafe extern "C" fn(*mut FormInfo, Handle, c_int) -> Handle,
    current_page: unsafe extern "C" fn(*mut FormInfo, Handle) -> Handle,
    rotation: unsafe extern "C" fn(*mut FormInfo, Handle) -> c_int,
    named_action: unsafe extern "C" fn(*mut FormInfo, *const c_char),
    text_focus: unsafe extern "C" fn(*mut FormInfo, *const u16, u32, c_int),
    uri_action: unsafe extern "C" fn(*mut FormInfo, *const c_char),
    goto_action: unsafe extern "C" fn(*mut FormInfo, c_int, c_int, *mut f32, c_int),
    js_platform: *mut c_void,
    xfa_disabled: c_int,
    /// Campos de la versión 2, que la versión 1 no lee; se reservan por prudencia.
    version_2: [*mut c_void; 20],
}

#[repr(C)]
#[derive(Default)]
struct SystemTime([u16; 8]);

impl FormInfo {
    fn read_only() -> Self {
        unsafe extern "C" fn rect(_: *mut FormInfo, _: Handle, _: f64, _: f64, _: f64, _: f64) {}
        unsafe extern "C" fn number(_: *mut FormInfo, _: c_int) {}
        unsafe extern "C" fn timer(_: *mut FormInfo, _: c_int, _: *mut c_void) -> c_int {
            0
        }
        unsafe extern "C" fn time(_: *mut FormInfo) -> SystemTime {
            SystemTime::default()
        }
        unsafe extern "C" fn change(_: *mut FormInfo) {}
        unsafe extern "C" fn page(_: *mut FormInfo, _: Handle, _: c_int) -> Handle {
            ptr::null_mut()
        }
        unsafe extern "C" fn current(_: *mut FormInfo, _: Handle) -> Handle {
            ptr::null_mut()
        }
        unsafe extern "C" fn rotation(_: *mut FormInfo, _: Handle) -> c_int {
            0
        }
        unsafe extern "C" fn text(_: *mut FormInfo, _: *const c_char) {}
        unsafe extern "C" fn focus(_: *mut FormInfo, _: *const u16, _: u32, _: c_int) {}
        unsafe extern "C" fn goto(_: *mut FormInfo, _: c_int, _: c_int, _: *mut f32, _: c_int) {}
        Self {
            version: 1,
            release: None,
            invalidate: rect,
            output_selected_rect: rect,
            set_cursor: number,
            set_timer: timer,
            kill_timer: number,
            local_time: time,
            on_change: change,
            page,
            current_page: current,
            rotation,
            named_action: text,
            text_focus: focus,
            uri_action: text,
            goto_action: goto,
            js_platform: ptr::null_mut(),
            xfa_disabled: 1,
            version_2: [ptr::null_mut(); 20],
        }
    }
}

/// Destino de guardado que PDFium llena por bloques. `base` debe ir primero.
#[repr(C)]
struct FileWrite {
    version: c_int,
    write: unsafe extern "C" fn(*mut FileWrite, *const c_void, c_ulong) -> c_int,
    out: *mut dyn std::io::Write,
    error: Option<std::io::Error>,
}

/// # Safety
/// Solo la llama PDFium durante `save_copy`, con el `FileWrite` y un bloque legible.
unsafe extern "C" fn write_block(this: *mut FileWrite, data: *const c_void, size: c_ulong) -> c_int {
    // SAFETY: `this` y su destino viven durante toda la llamada a `save_copy`.
    let (this, data) = unsafe { (&mut *this, std::slice::from_raw_parts(data.cast::<u8>(), size as usize)) };
    // SAFETY: igual que arriba; nadie más usa el destino mientras tanto.
    match unsafe { (*this.out).write_all(data) } {
        Ok(()) => 1,
        Err(e) => {
            this.error = Some(e);
            0
        }
    }
}

macro_rules! pdfium_api {
    ($($name:ident: $symbol:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }

        impl Api {
            /// # Safety
            /// `module` debe ser un `pdfium.dll` cargado, con las firmas declaradas aquí.
            unsafe fn resolve(module: *mut c_void) -> Result<Self, PdfError> {
                $(
                    // SAFETY: `module` es válido y el nombre termina en NUL.
                    let $name = unsafe {
                        GetProcAddress(module, concat!(stringify!($symbol), "\0").as_ptr())
                    }.ok_or(PdfError::Library)?;
                )*
                // SAFETY: las firmas son las de las cabeceras públicas de PDFium.
                Ok(unsafe { Self { $($name: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "C" fn($($arg),*) $(-> $ret)?,
                >($name),)* } })
            }
        }
    };
}

pdfium_api! {
    init: FPDF_InitLibrary();
    load_document: FPDF_LoadCustomDocument(*mut FileAccess, *const c_char) -> Handle;
    last_error: FPDF_GetLastError() -> c_ulong;
    close_document: FPDF_CloseDocument(Handle);
    page_count: FPDF_GetPageCount(Handle) -> c_int;
    rights: FPDF_GetDocPermissions(Handle) -> c_ulong;
    reader_rights: FPDF_GetDocUserPermissions(Handle) -> c_ulong;
    page_size: FPDF_GetPageSizeByIndexF(Handle, c_int, *mut SizeF) -> c_int;
    load_page: FPDF_LoadPage(Handle, c_int) -> Handle;
    close_page: FPDF_ClosePage(Handle);
    bitmap_create: FPDFBitmap_CreateEx(c_int, c_int, c_int, *mut c_void, c_int) -> Handle;
    bitmap_destroy: FPDFBitmap_Destroy(Handle);
    render: FPDF_RenderPageBitmap(Handle, Handle, c_int, c_int, c_int, c_int, c_int, c_int);
    form_init: FPDFDOC_InitFormFillEnvironment(Handle, *mut FormInfo) -> Handle;
    form_exit: FPDFDOC_ExitFormFillEnvironment(Handle);
    form_page_loaded: FORM_OnAfterLoadPage(Handle, Handle);
    form_page_closing: FORM_OnBeforeClosePage(Handle, Handle);
    form_highlight: FPDF_SetFormFieldHighlightAlpha(Handle, u8);
    form_draw: FPDF_FFLDraw(Handle, Handle, Handle, c_int, c_int, c_int, c_int, c_int, c_int);
    page_to_device: FPDF_PageToDevice(Handle, c_int, c_int, c_int, c_int, c_int, f64, f64, *mut c_int, *mut c_int) -> c_int;
    text_load: FPDFText_LoadPage(Handle) -> Handle;
    text_close: FPDFText_ClosePage(Handle);
    text_count: FPDFText_CountChars(Handle) -> c_int;
    text_unicode: FPDFText_GetUnicode(Handle, c_int) -> u32;
    text_loose_box: FPDFText_GetLooseCharBox(Handle, c_int, *mut RectF) -> c_int;
    text_box: FPDFText_GetCharBox(Handle, c_int, *mut f64, *mut f64, *mut f64, *mut f64) -> c_int;
    link_next: FPDFLink_Enumerate(Handle, *mut c_int, *mut Handle) -> c_int;
    link_rect: FPDFLink_GetAnnotRect(Handle, *mut RectF) -> c_int;
    link_dest: FPDFLink_GetDest(Handle, Handle) -> Handle;
    link_action: FPDFLink_GetAction(Handle) -> Handle;
    action_type: FPDFAction_GetType(Handle) -> c_ulong;
    action_dest: FPDFAction_GetDest(Handle, Handle) -> Handle;
    action_uri: FPDFAction_GetURIPath(Handle, Handle, *mut c_void, c_ulong) -> c_ulong;
    dest_page: FPDFDest_GetDestPageIndex(Handle, Handle) -> c_int;
    device_to_page: FPDF_DeviceToPage(Handle, c_int, c_int, c_int, c_int, c_int, c_int, c_int, *mut f64, *mut f64) -> c_int;
    load_memory: FPDF_LoadMemDocument64(*const c_void, usize, *const c_char) -> Handle;
    new_document: FPDF_CreateNewDocument() -> Handle;
    save_copy: FPDF_SaveAsCopy(Handle, *mut FileWrite, u32) -> c_int;
    import_pages: FPDF_ImportPagesByIndex(Handle, Handle, *const c_int, c_ulong, c_int) -> c_int;
    import_several: FPDF_ImportNPagesToOne(Handle, f32, f32, usize, usize) -> Handle;
    move_pages: FPDF_MovePages(Handle, *const c_int, c_ulong, c_int) -> c_int;
    page_new: FPDFPage_New(Handle, c_int, f64, f64) -> Handle;
    page_delete: FPDFPage_Delete(Handle, c_int);
    page_rotation: FPDFPage_GetRotation(Handle) -> c_int;
    page_set_rotation: FPDFPage_SetRotation(Handle, c_int);
    page_generate: FPDFPage_GenerateContent(Handle) -> c_int;
    page_flatten: FPDFPage_Flatten(Handle, c_int) -> c_int;
    page_insert: FPDFPage_InsertObject(Handle, Handle) -> c_int;
    page_remove: FPDFPage_RemoveObject(Handle, Handle) -> c_int;
    page_object: FPDFPage_GetObject(Handle, c_int) -> Handle;
    page_objects: FPDFPage_CountObjects(Handle) -> c_int;
    annot_create: FPDFPage_CreateAnnot(Handle, c_int) -> Handle;
    annot_get: FPDFPage_GetAnnot(Handle, c_int) -> Handle;
    annot_close: FPDFPage_CloseAnnot(Handle);
    annot_remove: FPDFPage_RemoveAnnot(Handle, c_int) -> c_int;
    annot_count: FPDFPage_GetAnnotCount(Handle) -> c_int;
    annot_subtype: FPDFAnnot_GetSubtype(Handle) -> c_int;
    annot_color: FPDFAnnot_SetColor(Handle, c_int, u32, u32, u32, u32) -> c_int;
    annot_quad: FPDFAnnot_AppendAttachmentPoints(Handle, *const [f32; 8]) -> c_int;
    annot_quad_count: FPDFAnnot_CountAttachmentPoints(Handle) -> usize;
    annot_quad_at: FPDFAnnot_GetAttachmentPoints(Handle, usize, *mut [f32; 8]) -> c_int;
    annot_set_rect: FPDFAnnot_SetRect(Handle, *const RectF) -> c_int;
    annot_rect: FPDFAnnot_GetRect(Handle, *mut RectF) -> c_int;
    annot_ink: FPDFAnnot_AddInkStroke(Handle, *const [f32; 2], usize) -> c_int;
    annot_ink_count: FPDFAnnot_GetInkListCount(Handle) -> c_ulong;
    annot_ink_path: FPDFAnnot_GetInkListPath(Handle, c_ulong, *mut [f32; 2], c_ulong) -> c_ulong;
    annot_ink_clear: FPDFAnnot_RemoveInkList(Handle) -> c_int;
    annot_border: FPDFAnnot_SetBorder(Handle, f32, f32, f32) -> c_int;
    annot_flags: FPDFAnnot_SetFlags(Handle, c_int) -> c_int;
    annot_set_string: FPDFAnnot_SetStringValue(Handle, *const c_char, *const u16) -> c_int;
    annot_string: FPDFAnnot_GetStringValue(Handle, *const c_char, *mut u16, c_ulong) -> c_ulong;
    annot_append: FPDFAnnot_AppendObject(Handle, Handle) -> c_int;
    annot_objects: FPDFAnnot_GetObjectCount(Handle) -> c_int;
    annot_object: FPDFAnnot_GetObject(Handle, c_int) -> Handle;
    annot_set_ap: FPDFAnnot_SetAP(Handle, c_int, *const u16) -> c_int;
    object_destroy: FPDFPageObj_Destroy(Handle);
    object_type: FPDFPageObj_GetType(Handle) -> c_int;
    object_bounds: FPDFPageObj_GetBounds(Handle, *mut f32, *mut f32, *mut f32, *mut f32) -> c_int;
    object_transform: FPDFPageObj_Transform(Handle, f64, f64, f64, f64, f64, f64);
    object_matrix: FPDFPageObj_GetMatrix(Handle, *mut [f32; 6]) -> c_int;
    object_active: FPDFPageObj_SetIsActive(Handle, c_int) -> c_int;
    object_fill: FPDFPageObj_SetFillColor(Handle, u32, u32, u32, u32) -> c_int;
    object_get_fill: FPDFPageObj_GetFillColor(Handle, *mut u32, *mut u32, *mut u32, *mut u32) -> c_int;
    object_stroke: FPDFPageObj_SetStrokeColor(Handle, u32, u32, u32, u32) -> c_int;
    object_stroke_width: FPDFPageObj_SetStrokeWidth(Handle, f32) -> c_int;
    object_dash: FPDFPageObj_SetDashArray(Handle, *const f32, usize, f32) -> c_int;
    object_cap: FPDFPageObj_SetLineCap(Handle, c_int) -> c_int;
    object_join: FPDFPageObj_SetLineJoin(Handle, c_int) -> c_int;
    path_new: FPDFPageObj_CreateNewPath(f32, f32) -> Handle;
    path_line: FPDFPath_LineTo(Handle, f32, f32) -> c_int;
    path_close: FPDFPath_Close(Handle) -> c_int;
    rect_new: FPDFPageObj_CreateNewRect(f32, f32, f32, f32) -> Handle;
    path_mode: FPDFPath_SetDrawMode(Handle, c_int, c_int) -> c_int;
    text_new: FPDFPageObj_CreateTextObj(Handle, Handle, f32) -> Handle;
    text_set: FPDFText_SetText(Handle, *const u16) -> c_int;
    text_render_mode: FPDFTextObj_SetTextRenderMode(Handle, c_int) -> c_int;
    text_get_render_mode: FPDFTextObj_GetTextRenderMode(Handle) -> c_int;
    text_size: FPDFTextObj_GetFontSize(Handle, *mut f32) -> c_int;
    text_font: FPDFTextObj_GetFont(Handle) -> Handle;
    text_object: FPDFText_GetTextObject(Handle, c_int) -> Handle;
    font_standard: FPDFText_LoadStandardFont(Handle, *const c_char) -> Handle;
    font_load: FPDFText_LoadFont(Handle, *const u8, u32, c_int, c_int) -> Handle;
    font_close: FPDFFont_Close(Handle);
    font_name: FPDFFont_GetBaseFontName(Handle, *mut c_char, usize) -> usize;
    font_flags: FPDFFont_GetFlags(Handle) -> c_int;
    font_weight: FPDFFont_GetWeight(Handle) -> c_int;
    image_new: FPDFPageObj_NewImageObj(Handle) -> Handle;
    image_jpeg: FPDFImageObj_LoadJpegFileInline(*mut Handle, c_int, Handle, *mut FileAccess) -> c_int;
    image_bitmap: FPDFImageObj_SetBitmap(*mut Handle, c_int, Handle, Handle) -> c_int;
    image_get_bitmap: FPDFImageObj_GetBitmap(Handle) -> Handle;
    image_rendered: FPDFImageObj_GetRenderedBitmap(Handle, Handle, Handle) -> Handle;
    image_raw: FPDFImageObj_GetImageDataRaw(Handle, *mut c_void, c_ulong) -> c_ulong;
    bitmap_buffer: FPDFBitmap_GetBuffer(Handle) -> *mut c_void;
    bitmap_stride: FPDFBitmap_GetStride(Handle) -> c_int;
    bitmap_width: FPDFBitmap_GetWidth(Handle) -> c_int;
    bitmap_height: FPDFBitmap_GetHeight(Handle) -> c_int;
    bitmap_format: FPDFBitmap_GetFormat(Handle) -> c_int;
    bookmark_child: FPDFBookmark_GetFirstChild(Handle, Handle) -> Handle;
    bookmark_next: FPDFBookmark_GetNextSibling(Handle, Handle) -> Handle;
    bookmark_title: FPDFBookmark_GetTitle(Handle, *mut c_void, c_ulong) -> c_ulong;
    bookmark_dest: FPDFBookmark_GetDest(Handle, Handle) -> Handle;
    bookmark_action: FPDFBookmark_GetAction(Handle) -> Handle;
    signature_count: FPDF_GetSignatureCount(Handle) -> c_int;
    signature: FPDF_GetSignatureObject(Handle, c_int) -> Handle;
    signature_contents: FPDFSignatureObj_GetContents(Handle, *mut c_void, c_ulong) -> c_ulong;
    signature_range: FPDFSignatureObj_GetByteRange(Handle, *mut c_int, c_ulong) -> c_ulong;
    signature_reason: FPDFSignatureObj_GetReason(Handle, *mut c_void, c_ulong) -> c_ulong;
    signature_time: FPDFSignatureObj_GetTime(Handle, *mut c_char, c_ulong) -> c_ulong;
    form_field_at: FPDFPage_HasFormFieldAtPoint(Handle, Handle, f64, f64) -> c_int;
    form_down: FORM_OnLButtonDown(Handle, Handle, c_int, f64, f64) -> c_int;
    form_up: FORM_OnLButtonUp(Handle, Handle, c_int, f64, f64) -> c_int;
    form_char: FORM_OnChar(Handle, Handle, c_int, c_int) -> c_int;
    form_key: FORM_OnKeyDown(Handle, Handle, c_int, c_int) -> c_int;
    form_blur: FORM_ForceToKillFocus(Handle) -> c_int;
}

/// PDFium no admite uso concurrente: cada pestaña tiene su hilo y se turnan con este cerrojo.
static TURN: Mutex<()> = Mutex::new(());
/// Hilos que esperan para algo que la persona está viendo.
static WAITING: AtomicUsize = AtomicUsize::new(0);

/// Reserva PDFium para el hilo actual mientras viva lo devuelto. No es reentrante.
pub fn turn() -> MutexGuard<'static, ()> {
    WAITING.fetch_add(1, Ordering::Relaxed);
    // El cerrojo no protege datos: si otro hilo falló, no hay nada que haya quedado a medias aquí.
    let guard = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    WAITING.fetch_sub(1, Ordering::Relaxed);
    guard
}

/// Como [`turn`], pero cede el paso a quien espera: para trabajos largos.
pub fn background_turn() -> MutexGuard<'static, ()> {
    while WAITING.load(Ordering::Relaxed) > 0 {
        thread::sleep(time::Duration::from_millis(1));
    }
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Motivo por el que no se puede mostrar un PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfError {
    Library,
    Read(String),
    TooLarge,
    Password,
    Invalid,
    Page(usize),
    /// No se pudo aplicar un cambio; el texto ya está listo para mostrarse.
    Edit(String),
}

impl fmt::Display for PdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Library => f.write_str("No se pudo cargar pdfium.dll. Debe estar junto a rustpdf.exe."),
            Self::Read(e) => write!(f, "No se pudo leer el archivo: {e}"),
            Self::TooLarge => f.write_str("El archivo supera el límite de 4 GB."),
            Self::Password => f.write_str("El PDF está protegido con contraseña."),
            Self::Invalid => f.write_str("El archivo está dañado o no es un PDF."),
            Self::Edit(e) => f.write_str(e),
            Self::Page(n) => write!(f, "No se pudo leer la página {}.", n + 1),
        }
    }
}

impl std::error::Error for PdfError {}

/// Destino de un enlace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Page(usize),
    Uri(String),
}

/// Datos de una firma digital leídos del PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSignature {
    /// Mensaje PKCS#7 con el certificado del firmante.
    pub contents: Vec<u8>,
    /// Tramos firmados del archivo: inicio y longitud.
    pub range: Vec<(usize, usize)>,
    pub reason: String,
    pub time: String,
}

#[derive(Debug, Clone)]
pub struct Link {
    pub rect: Rect,
    pub target: LinkTarget,
}

/// Zona de una página a dibujar, en píxeles de la página ya escalada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub page: usize,
    /// Tamaño de la página completa, con la rotación aplicada.
    pub full: (i32, i32),
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Cuartos de vuelta en sentido horario.
    pub rotation: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Screen,
    Print,
}

/// Biblioteca cargada. Permanece en memoria hasta que termina el proceso.
#[derive(Clone)]
pub struct Library(Rc<Api>);

impl Library {
    /// Carga `pdfium.dll` desde una ruta absoluta, sin buscar en otras carpetas.
    pub fn load(dll: &Path) -> Result<Self, PdfError> {
        let wide: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `wide` termina en NUL y vive durante la llamada.
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err(PdfError::Library);
        }
        // SAFETY: es el pdfium.dll que acompaña al programa.
        let api = unsafe { Api::resolve(module) }?;
        // SAFETY: la inicialización de PDFium admite repetirse y va antes de cualquier otro uso.
        unsafe { (api.init)() };
        Ok(Self(Rc::new(api)))
    }

    pub fn open(&self, path: &Path, password: Option<&str>) -> Result<Document, PdfError> {
        let file = File::open(path).map_err(|e| PdfError::Read(e.to_string()))?;
        let len = file.metadata().map_err(|e| PdfError::Read(e.to_string()))?.len();
        let len = c_ulong::try_from(len).map_err(|_| PdfError::TooLarge)?;
        let password = password.map(CString::new).transpose().map_err(|_| PdfError::Password)?;
        let file = Box::into_raw(Box::new(file));
        let access = Box::into_raw(Box::new(FileAccess { len, get_block: read_block, param: file.cast() }));
        // SAFETY: `access` y `file` se liberan en `Drop`, después de cerrar el documento.
        let handle = unsafe { (self.0.load_document)(access, password.as_ref().map_or(ptr::null(), |p| p.as_ptr())) };
        self.wrap(handle, Source { access, file, _data: Vec::new() })
    }

    /// Abre un documento que ya está en memoria.
    pub fn open_bytes(&self, data: Vec<u8>, password: Option<&str>) -> Result<Document, PdfError> {
        let password = password.map(CString::new).transpose().map_err(|_| PdfError::Password)?;
        // SAFETY: `data` se guarda en el documento; mover el `Vec` no mueve su contenido.
        let handle = unsafe {
            (self.0.load_memory)(
                data.as_ptr().cast(),
                data.len(),
                password.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            )
        };
        self.wrap(handle, Source { _data: data, ..Source::default() })
    }

    /// Crea un documento sin páginas.
    pub fn create(&self) -> Result<Document, PdfError> {
        // SAFETY: biblioteca inicializada.
        let handle = unsafe { (self.0.new_document)() };
        self.wrap(handle, Source::default())
    }

    fn wrap(&self, handle: Handle, source: Source) -> Result<Document, PdfError> {
        if handle.is_null() {
            // SAFETY: llamada sin argumentos sobre la biblioteca inicializada.
            return Err(match unsafe { (self.0.last_error)() } {
                ERROR_PASSWORD => PdfError::Password,
                _ => PdfError::Invalid,
            });
        }
        let form_info = Box::into_raw(Box::new(FormInfo::read_only()));
        // SAFETY: documento abierto; `form_info` vive hasta después de cerrar el entorno.
        let form = unsafe { (self.0.form_init)(handle, form_info) };
        if !form.is_null() {
            // SAFETY: entorno recién creado. Sin resaltado, los campos se ven como al imprimir.
            unsafe { (self.0.form_highlight)(form, 0) };
        }
        Ok(Document(Rc::new(DocumentInner {
            api: Rc::clone(&self.0),
            handle,
            form,
            form_info,
            _source: source,
            borrowed: RefCell::default(),
            last_page: RefCell::new(None),
            form_page: RefCell::new(None),
        })))
    }
}

/// Datos que PDFium lee mientras el documento está abierto.
struct Source {
    access: *mut FileAccess,
    file: *mut File,
    _data: Vec<u8>,
}

impl Default for Source {
    fn default() -> Self {
        Self { access: ptr::null_mut(), file: ptr::null_mut(), _data: Vec::new() }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: si no son nulos, ambos salieron de `Box::into_raw` en `Library::open`.
        unsafe {
            if !self.access.is_null() {
                drop(Box::from_raw(self.access));
                drop(Box::from_raw(self.file));
            }
        }
    }
}

/// # Safety
/// Solo la llama PDFium, con `param` apuntando al `File` y un búfer de `size` bytes.
unsafe extern "C" fn read_block(param: *mut c_void, pos: c_ulong, buf: *mut u8, size: c_ulong) -> c_int {
    // SAFETY: `param` es el `File` del documento, vivo hasta su `Drop`.
    let file = unsafe { &*param.cast::<File>() };
    let mut done = 0usize;
    while done < size as usize {
        // SAFETY: PDFium garantiza `size` bytes escribibles; se ponen a cero antes de crear la referencia.
        let rest = unsafe {
            let start = buf.add(done);
            ptr::write_bytes(start, 0, size as usize - done);
            std::slice::from_raw_parts_mut(start, size as usize - done)
        };
        match file.seek_read(rest, u64::from(pos) + done as u64) {
            Ok(0) | Err(_) => return 0,
            Ok(n) => done += n,
        }
    }
    1
}

struct DocumentInner {
    api: Rc<Api>,
    handle: Handle,
    /// Entorno de formularios; nulo si PDFium no pudo crearlo.
    form: Handle,
    form_info: *mut FormInfo,
    /// Se suelta después de cerrar el documento, porque los campos caen tras `drop`.
    _source: Source,
    /// Documentos de los que se copiaron páginas: PDFium sigue usándolos, así que se cierran después de este.
    borrowed: RefCell<Vec<Rc<DocumentInner>>>,
    /// Última página usada: evita reanalizarla al desplazarse o cambiar el zoom.
    last_page: RefCell<Option<(usize, Handle)>>,
    /// Página del campo de formulario activo: cerrarla al dibujar otra perdería lo que se escribe.
    form_page: RefCell<Option<(usize, Handle)>>,
}

impl DocumentInner {
    fn page(&self, index: usize) -> Result<Handle, PdfError> {
        if let Some((i, handle)) = *self.form_page.borrow()
            && i == index
        {
            return Ok(handle);
        }
        let mut last = self.last_page.borrow_mut();
        if let Some((i, handle)) = *last {
            if i == index {
                return Ok(handle);
            }
            self.close_page(handle);
            *last = None;
        }
        let number = c_int::try_from(index).map_err(|_| PdfError::Page(index))?;
        // SAFETY: el documento está abierto; PDFium valida el índice.
        let handle = unsafe { (self.api.load_page)(self.handle, number) };
        if handle.is_null() {
            return Err(PdfError::Page(index));
        }
        if !self.form.is_null() {
            // SAFETY: página y entorno abiertos.
            unsafe { (self.api.form_page_loaded)(handle, self.form) };
        }
        *last = Some((index, handle));
        Ok(handle)
    }

    /// Cierra una página obtenida de `load_page`; quien llama debe olvidar el identificador.
    fn close_page(&self, page: Handle) {
        // SAFETY: la página sigue abierta y el entorno de formularios la suelta antes de cerrarla.
        unsafe {
            if !self.form.is_null() {
                (self.api.form_page_closing)(page, self.form);
            }
            (self.api.close_page)(page);
        }
    }

    /// Convierte un rectángulo de página en coordenadas 0..1 con origen arriba a la izquierda.
    fn normalize(&self, page: Handle, left: f64, top: f64, right: f64, bottom: f64) -> Rect {
        let point = |px, py| {
            let (mut x, mut y) = (0, 0);
            // SAFETY: página abierta y punteros a variables locales.
            unsafe { (self.api.page_to_device)(page, 0, 0, NORMAL_SPAN, NORMAL_SPAN, 0, px, py, &mut x, &mut y) };
            (x as f32 / NORMAL_SPAN as f32, y as f32 / NORMAL_SPAN as f32)
        };
        let ((ax, ay), (bx, by)) = (point(left, top), point(right, bottom));
        Rect { x0: ax.min(bx), y0: ay.min(by), x1: ax.max(bx), y1: ay.max(by) }
    }
}

impl Drop for DocumentInner {
    fn drop(&mut self) {
        for (_, page) in [self.last_page.take(), self.form_page.take()].into_iter().flatten() {
            self.close_page(page);
        }
        // SAFETY: se cierra en orden (página, formularios, documento) y solo entonces se liberan las
        // estructuras, creadas con `Box::into_raw` en `Library::open`.
        unsafe {
            if !self.form.is_null() {
                (self.api.form_exit)(self.form);
            }
            (self.api.close_document)(self.handle);
            drop(Box::from_raw(self.form_info));
        }
    }
}

pub struct Document(Rc<DocumentInner>);

impl Document {
    /// Firmas digitales tal como están en el archivo, sin verificar.
    pub fn signatures(&self) -> Vec<RawSignature> {
        const MAX_SIGNATURES: c_int = 200;
        let (api, handle) = (&self.0.api, self.0.handle);
        // SAFETY: documento abierto; cada búfer tiene el tamaño que informa la primera llamada.
        unsafe {
            (0..(api.signature_count)(handle).clamp(0, MAX_SIGNATURES))
                .map(|i| (api.signature)(handle, i))
                .filter(|s| !s.is_null())
                .map(|s| {
                    let mut contents = vec![0u8; (api.signature_contents)(s, ptr::null_mut(), 0) as usize];
                    (api.signature_contents)(s, contents.as_mut_ptr().cast(), contents.len() as c_ulong);
                    let mut range = vec![0; (api.signature_range)(s, ptr::null_mut(), 0) as usize];
                    (api.signature_range)(s, range.as_mut_ptr(), range.len() as c_ulong);
                    let mut reason = vec![0u8; (api.signature_reason)(s, ptr::null_mut(), 0) as usize];
                    (api.signature_reason)(s, reason.as_mut_ptr().cast(), reason.len() as c_ulong);
                    let reason: Vec<u16> = reason
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .take_while(|&c| c != 0)
                        .collect();
                    let mut time = vec![0u8; (api.signature_time)(s, ptr::null_mut(), 0) as usize];
                    (api.signature_time)(s, time.as_mut_ptr().cast(), time.len() as c_ulong);
                    RawSignature {
                        contents,
                        range: range
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .filter_map(|r| Some((usize::try_from(r[0]).ok()?, usize::try_from(r[1]).ok()?)))
                            .collect(),
                        reason: String::from_utf16_lossy(&reason),
                        time: String::from_utf8_lossy(&time).trim_end_matches('\0').to_owned(),
                    }
                })
                .collect()
        }
    }

    /// Tamaño de una página en puntos.
    pub fn page_size(&self, index: usize) -> Option<(f64, f64)> {
        let mut s = SizeF::default();
        // SAFETY: documento abierto; PDFium valida el índice.
        let ok = unsafe { (self.0.api.page_size)(self.0.handle, c_int::try_from(index).ok()?, &mut s) } != 0;
        (ok && s.width >= 1.0 && s.height >= 1.0).then_some((s.width.into(), s.height.into()))
    }

    /// Lo que se puede hacer con la contraseña que se usó.
    pub fn rights(&self) -> Rights {
        // SAFETY: documento abierto.
        Rights::from_bits(unsafe { (self.0.api.rights)(self.0.handle) })
    }

    /// Lo que puede hacer quien no tiene la contraseña de permisos.
    pub fn reader_rights(&self) -> Rights {
        // SAFETY: documento abierto.
        Rights::from_bits(unsafe { (self.0.api.reader_rights)(self.0.handle) })
    }

    /// Tamaño de cada página en puntos (1/72 de pulgada).
    pub fn page_sizes(&self) -> Vec<(f32, f32)> {
        let d = &self.0;
        // SAFETY: documento abierto.
        let count = unsafe { (d.api.page_count)(d.handle) }.max(0);
        (0..count as usize)
            // Una página dañada recibe tamaño A4 para no descuadrar el resto.
            .map(|i| self.page_size(i).map_or((595.0, 842.0), |(w, h)| (w as f32, h as f32)))
            .collect()
    }

    /// Dibuja una zona sobre fondo blanco. Devuelve píxeles BGRX, de arriba abajo.
    pub fn render(&self, r: Region, purpose: Purpose) -> Result<Vec<u32>, PdfError> {
        let d = &self.0;
        let (Ok(w), Ok(h)) = (usize::try_from(r.w), usize::try_from(r.h)) else {
            return Err(PdfError::Page(r.page));
        };
        if w == 0 || h == 0 {
            return Err(PdfError::Page(r.page));
        }
        let page = d.page(r.page)?;
        // Una página gigantesca debe dar un error, no agotar la memoria y cerrar el programa.
        let count = w.checked_mul(h).filter(|n| *n <= MAX_PIXELS).ok_or(PdfError::Page(r.page))?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).map_err(|_| PdfError::Page(r.page))?;
        pixels.resize(count, 0xFFFF_FFFFu32);
        let flags = RENDER_ANNOTATIONS | if purpose == Purpose::Print { RENDER_PRINTING } else { 0 };
        // SAFETY: el bitmap usa `pixels` (w*h*4 bytes, filas de w*4) y se destruye antes de devolverlo.
        unsafe {
            let bitmap = (d.api.bitmap_create)(r.w, r.h, BITMAP_BGRX, pixels.as_mut_ptr().cast(), r.w * 4);
            if bitmap.is_null() {
                return Err(PdfError::Page(r.page));
            }
            (d.api.render)(bitmap, page, -r.x, -r.y, r.full.0, r.full.1, c_int::from(r.rotation % 4), flags);
            if !d.form.is_null() {
                let turns = c_int::from(r.rotation % 4);
                (d.api.form_draw)(d.form, bitmap, page, -r.x, -r.y, r.full.0, r.full.1, turns, flags);
            }
            (d.api.bitmap_destroy)(bitmap);
        }
        Ok(pixels)
    }

    /// Zona que cubre una página entera a los puntos por pulgada pedidos, o a menos si es enorme.
    pub fn region_at(&self, page: usize, dpi: f64) -> Result<Region, PdfError> {
        /// Un A3 a 400 ppp cabe; un plano gigante baja de resolución.
        const MAX: f64 = 40_000_000.0;
        let (w, h) = self.page_size(page).ok_or(PdfError::Page(page))?;
        let scale = (dpi / 72.0).min((MAX / (w * h)).sqrt());
        let (w, h) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
        Ok(Region { page, full: (w, h), x: 0, y: 0, w, h, rotation: 0 })
    }

    pub fn text(&self, index: usize) -> Result<PageText, PdfError> {
        let d = &self.0;
        let page = d.page(index)?;
        // SAFETY: página abierta; la página de texto se cierra al final de la función.
        let text = unsafe { (d.api.text_load)(page) };
        if text.is_null() {
            return Err(PdfError::Page(index));
        }
        // SAFETY: página de texto válida.
        let count = unsafe { (d.api.text_count)(text) }.clamp(0, MAX_PAGE_CHARS);
        let mut chars = Vec::with_capacity(count as usize);
        for i in 0..count {
            // SAFETY: `i` está dentro del rango y los punteros son locales.
            let (unit, (l, r, b, t)) = unsafe {
                let (mut l, mut r, mut b, mut t) = (0.0, 0.0, 0.0, 0.0);
                (d.api.text_box)(text, i, &mut l, &mut r, &mut b, &mut t);
                ((d.api.text_unicode)(text, i), (l, r, b, t))
            };
            let rect = if r > l && t > b { d.normalize(page, l, t, r, b) } else { Rect::default() };
            chars.push(TextChar { unit, rect });
        }
        // SAFETY: se cierra una sola vez y no vuelve a usarse.
        unsafe { (d.api.text_close)(text) };
        Ok(PageText { chars })
    }

    pub fn links(&self, index: usize) -> Result<Vec<Link>, PdfError> {
        let d = &self.0;
        let page = d.page(index)?;
        let mut links = Vec::new();
        let (mut pos, mut link) = (0, ptr::null_mut());
        // SAFETY: página abierta; `pos` y `link` son el cursor que exige PDFium.
        while links.len() < MAX_PAGE_LINKS && unsafe { (d.api.link_next)(page, &mut pos, &mut link) } != 0 {
            let mut r = RectF::default();
            // SAFETY: `link` es el que acaba de entregar PDFium.
            if unsafe { (d.api.link_rect)(link, &mut r) } == 0 {
                continue;
            }
            if let Some(target) = d.link_target(link) {
                let rect = d.normalize(page, r.left.into(), r.top.into(), r.right.into(), r.bottom.into());
                links.push(Link { rect, target });
            }
        }
        Ok(links)
    }
}

impl DocumentInner {
    fn link_target(&self, link: Handle) -> Option<LinkTarget> {
        // SAFETY: `link` pertenece a una página abierta de este documento; se comprueban los nulos.
        unsafe {
            let mut dest = (self.api.link_dest)(self.handle, link);
            if dest.is_null() {
                let action = (self.api.link_action)(link);
                if action.is_null() {
                    return None;
                }
                match (self.api.action_type)(action) {
                    ACTION_GOTO => dest = (self.api.action_dest)(self.handle, action),
                    ACTION_URI => {
                        let len = (self.api.action_uri)(self.handle, action, ptr::null_mut(), 0);
                        let mut buf = vec![0u8; len as usize];
                        (self.api.action_uri)(self.handle, action, buf.as_mut_ptr().cast(), len);
                        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                        return Some(LinkTarget::Uri(String::from_utf8_lossy(&buf[..end]).into_owned()));
                    }
                    // Abrir programas u otros archivos desde un PDF se ignora por seguridad.
                    _ => return None,
                }
            }
            if dest.is_null() {
                return None;
            }
            usize::try_from((self.api.dest_page)(self.handle, dest)).ok().map(LinkTarget::Page)
        }
    }
}

/// PDFium no admite uso concurrente y las pruebas corren en paralelo.
#[cfg(test)]
pub static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub fn test_dll() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/pdfium/pdfium.dll")
}
