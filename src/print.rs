//! Impresión por GDI: cada página se dibuja como imagen y se ajusta al papel.

use std::path::Path;
use std::ptr;
use std::sync::Arc;

use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HALFTONE, HDC, HORZRES, LOGPIXELSX,
    LOGPIXELSY, SRCCOPY, SetStretchBltMode, StretchDIBits, VERTRES,
};
use windows_sys::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};

use crate::pdfium::{Document, Purpose, Region};
use crate::wide;

/// Más resolución apenas se nota en papel y multiplica la memoria.
const MAX_PRINT_DPI: f64 = 300.0;

struct Dc(HDC);

// SAFETY: un HDC de impresora no está ligado a un hilo; solo exige no usarse a la vez desde dos.
// La interfaz lo crea, lo entrega dentro del trabajo de impresión y no vuelve a tocarlo.
unsafe impl Send for Dc {}
// SAFETY: igual que arriba; únicamente el hilo de trabajo llama a los métodos que usan el HDC.
unsafe impl Sync for Dc {}

impl Drop for Dc {
    fn drop(&mut self) {
        // SAFETY: `Dc` es el único propietario del contexto.
        unsafe { DeleteDC(self.0) };
    }
}

/// Trabajo de impresión abierto.
#[derive(Clone)]
pub struct Printer(Arc<Dc>);

pub fn bitmap_info(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negativo: filas de arriba abajo.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    }
}

impl Printer {
    /// Inicia el documento en la impresora y toma posesión del contexto.
    ///
    /// # Safety
    /// `hdc` debe ser un contexto de impresora válido que nadie más use ni libere.
    pub unsafe fn start(hdc: HDC, title: &str, output: Option<&Path>) -> Result<Self, String> {
        let dc = Dc(hdc);
        let title = wide(title);
        let output = output.map(|p| wide(&p.to_string_lossy()));
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: title.as_ptr(),
            lpszOutput: output.as_ref().map_or(ptr::null(), |o| o.as_ptr()),
            lpszDatatype: ptr::null(),
            fwType: 0,
        };
        // SAFETY: contexto válido y cadenas vivas durante la llamada.
        if unsafe { StartDocW(dc.0, &info) } <= 0 {
            return Err("La impresora no aceptó el documento.".into());
        }
        Ok(Self(Arc::new(dc)))
    }

    pub fn page(&self, doc: &Document, page: usize) -> Result<(), String> {
        let hdc = self.0.0;
        // SAFETY: contexto válido.
        let caps = |index: u32| unsafe { GetDeviceCaps(hdc, index as i32) };
        let (paper_w, paper_h) = (f64::from(caps(HORZRES)), f64::from(caps(VERTRES)));
        let (dpi_x, dpi_y) = (f64::from(caps(LOGPIXELSX)).max(1.0), f64::from(caps(LOGPIXELSY)).max(1.0));
        let (w, h) = doc.page_size(page).ok_or("La página no existe.")?;

        // Gira la página si su orientación no coincide con la del papel.
        let paper = (paper_w / dpi_x, paper_h / dpi_y);
        let turn = (w > h) != (paper.0 > paper.1);
        let (w, h) = if turn { (h / 72.0, w / 72.0) } else { (w / 72.0, h / 72.0) };
        // Tamaño real, reduciendo solo si no cabe.
        let scale = (paper.0 / w).min(paper.1 / h).min(1.0);
        let (w, h) = (w * scale, h * scale);
        let dpi = dpi_x.min(dpi_y).min(MAX_PRINT_DPI);
        let full = (((w * dpi) as i32).max(1), ((h * dpi) as i32).max(1));
        let region = Region { page, full, x: 0, y: 0, w: full.0, h: full.1, rotation: u8::from(turn) };
        let pixels = doc.render(region, Purpose::Print).map_err(|e| e.to_string())?;

        let (dest_w, dest_h) = ((w * dpi_x) as i32, (h * dpi_y) as i32);
        let (x, y) = ((paper_w as i32 - dest_w) / 2, (paper_h as i32 - dest_h) / 2);
        let info = bitmap_info(full.0, full.1);
        // SAFETY: `pixels` contiene full.0 * full.1 píxeles de 32 bits, como describe `info`.
        let ok = unsafe {
            StartPage(hdc) > 0 && {
                SetStretchBltMode(hdc, HALFTONE);
                let lines = StretchDIBits(
                    hdc,
                    x,
                    y,
                    dest_w,
                    dest_h,
                    0,
                    0,
                    full.0,
                    full.1,
                    pixels.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                EndPage(hdc) > 0 && lines > 0
            }
        };
        if ok { Ok(()) } else { Err(format!("Falló la impresión de la página {}.", page + 1)) }
    }

    pub fn finish(&self) -> Result<(), String> {
        // SAFETY: contexto válido con un documento iniciado.
        if unsafe { EndDoc(self.0.0) } > 0 { Ok(()) } else { Err("No se pudo completar la impresión.".into()) }
    }

    pub fn abort(&self) {
        // SAFETY: contexto válido con un documento iniciado.
        unsafe { AbortDoc(self.0.0) };
    }
}
