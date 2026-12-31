//! Firma digital de una copia del documento con un certificado de Windows, sea de archivo o de tarjeta como el DNIe.
//!
//! La clave nunca pasa por aquí: la usa Windows, que pide el PIN cuando hace falta.

use std::ffi::c_void;
use std::{fmt, ptr};

use lopdf::{Dictionary, IncrementalDocument, Object, ObjectId, StringFormat, dictionary, text_string};
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, FILETIME, GetLastError, HWND};
use windows_sys::Win32::Security::Cryptography::UI::CryptUIDlgSelectCertificateFromStore;
use windows_sys::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_KEY_PROV_INFO_PROP_ID, CERT_STORE_ADD_ALWAYS, CERT_STORE_PROV_MEMORY,
    CRYPT_ACQUIRE_ALLOW_NCRYPT_KEY_FLAG, CRYPT_ACQUIRE_CACHE_FLAG, CRYPT_ACQUIRE_WINDOW_HANDLE_FLAG, CRYPT_ATTRIBUTE,
    CRYPT_INTEGER_BLOB, CRYPT_SIGN_MESSAGE_PARA, CertAddCertificateLinkToStore, CertCloseStore,
    CertDuplicateCertificateContext, CertEnumCertificatesInStore, CertFreeCertificateContext,
    CertGetCertificateContextProperty, CertOpenStore, CertOpenSystemStoreW, CertVerifyTimeValidity,
    CryptAcquireCertificatePrivateKey, CryptSignMessage, HCERTSTORE, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};

use crate::crypt::Sha256;
use crate::dossier::wrap;
use crate::emblem::Emblem;
use crate::i18n::tr;
use crate::objects::{self, dict_entry, entry, follow};
use crate::pdfium::RawSignature;
use crate::signature::{self, Integrity};
use crate::timestamp::{self, Service};
use crate::{log, wide};

/// Certificado abierto. Windows cuenta sus usos, así que se puede compartir entre hilos.
pub struct Certificate(*const CERT_CONTEXT);

// SAFETY: un contexto de certificado es inmutable y su contador de usos es atómico.
unsafe impl Send for Certificate {}
// SAFETY: igual que arriba.
unsafe impl Sync for Certificate {}

impl Clone for Certificate {
    fn clone(&self) -> Self {
        // SAFETY: certificado vivo; se libera cada copia una vez.
        Self(unsafe { CertDuplicateCertificateContext(self.0) })
    }
}

impl Drop for Certificate {
    fn drop(&mut self) {
        // SAFETY: certificado propio, que se libera una vez.
        unsafe { CertFreeCertificateContext(self.0) };
    }
}

impl PartialEq for Certificate {
    fn eq(&self, other: &Self) -> bool {
        self.encoded() == other.encoded()
    }
}

impl Eq for Certificate {}

impl fmt::Debug for Certificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Sin el nombre: es un dato personal y podría acabar en el registro.
        f.write_str("Certificate(…)")
    }
}

impl Certificate {
    /// # Safety
    /// `cert` debe ser un certificado abierto.
    pub unsafe fn copy(cert: *const CERT_CONTEXT) -> Self {
        // SAFETY: lo garantiza quien llama.
        Self(unsafe { CertDuplicateCertificateContext(cert) })
    }

    /// Se queda con un certificado que Windows entrega ya abierto.
    ///
    /// # Safety
    /// `cert` debe ser nulo o un certificado abierto que nadie más libere.
    pub unsafe fn own(cert: *const CERT_CONTEXT) -> Option<Self> {
        (!cert.is_null()).then_some(Self(cert))
    }

    pub fn as_ptr(&self) -> *const CERT_CONTEXT {
        self.0
    }

    /// Nombre de la persona o entidad.
    pub fn name(&self) -> String {
        // SAFETY: certificado vivo.
        unsafe { signature::name(self.0, 0) }
    }

    pub fn encoded(&self) -> &[u8] {
        // SAFETY: Windows mantiene el certificado codificado mientras el contexto vive.
        unsafe { std::slice::from_raw_parts((*self.0).pbCertEncoded, (*self.0).cbCertEncoded as usize) }
    }

    /// Está vigente, sirve para firmar y tiene su clave privada en este equipo o en una tarjeta.
    fn is_usable(&self) -> bool {
        let mut len = 0;
        // SAFETY: certificado vivo; con el búfer nulo solo se consulta el tamaño.
        unsafe {
            CertGetCertificateContextProperty(self.0, CERT_KEY_PROV_INFO_PROP_ID, ptr::null_mut(), &mut len) != 0
                && CertVerifyTimeValidity(ptr::null::<FILETIME>(), (*self.0).pCertInfo) == 0
                && signature::is_for_signing(self.0)
        }
    }
}

struct Store(HCERTSTORE);

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: almacén propio; los certificados copiados de él siguen vivos.
        unsafe { CertCloseStore(self.0, 0) };
    }
}

fn certificates(store: &Store) -> Vec<Certificate> {
    let mut out = Vec::new();
    let mut cert: *mut CERT_CONTEXT = ptr::null_mut();
    loop {
        // SAFETY: almacén abierto; la enumeración libera el anterior, así que se guarda una copia.
        cert = unsafe { CertEnumCertificatesInStore(store.0, cert) };
        if cert.is_null() {
            return out;
        }
        // SAFETY: certificado vivo.
        out.push(Certificate(unsafe { CertDuplicateCertificateContext(cert) }));
    }
}

/// Muestra los certificados con los que se puede firmar. `None` si la persona cancela.
///
/// # Errors
///
/// Si no hay ninguno.
pub fn choose(owner: HWND) -> Result<Option<Certificate>, String> {
    const NONE: &str = "No hay ningún certificado para firmar. Si usas el DNI electrónico, conecta el lector, inserta el \
                        DNI y vuelve a intentarlo; Windows necesita tener instalado su programa.";
    // SAFETY: nombre terminado en NUL; se comprueba el resultado.
    let personal = Store(unsafe { CertOpenSystemStoreW(0, wide("MY").as_ptr()) });
    // SAFETY: almacén vacío en memoria.
    let list = Store(unsafe { CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, ptr::null()) });
    if personal.0.is_null() || list.0.is_null() {
        return Err("Windows no pudo abrir los certificados.".into());
    }
    let mut count = 0;
    for cert in certificates(&personal).iter().filter(|c| c.is_usable()) {
        // SAFETY: almacén y certificado abiertos; el enlace conserva el acceso a la clave.
        count += unsafe { CertAddCertificateLinkToStore(list.0, cert.0, CERT_STORE_ADD_ALWAYS, ptr::null_mut()) };
    }
    if count == 0 {
        return Err(NONE.into());
    }
    let (title, text) =
        (wide(&tr("Firmar con certificado")), wide(&tr("Elige el certificado con el que vas a firmar.")));
    // SAFETY: almacén abierto y cadenas vivas durante la llamada.
    let cert = unsafe {
        CryptUIDlgSelectCertificateFromStore(list.0, owner, title.as_ptr(), text.as_ptr(), 0, 0, ptr::null())
    };
    Ok((!cert.is_null()).then(|| Certificate(cert)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Hoja donde va la firma visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sheet {
    At(usize),
    Last,
}

/// Por qué no se pudo firmar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignError {
    /// El problema es de este documento: con otro puede ir bien.
    Document(String),
    /// Falló el certificado o su PIN. Insistir podría bloquear la tarjeta.
    Key(String),
}

impl From<String> for SignError {
    fn from(text: String) -> Self {
        Self::Document(text)
    }
}

impl From<&str> for SignError {
    fn from(text: &str) -> Self {
        Self::Document(text.to_owned())
    }
}

impl fmt::Display for SignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Document(text) | Self::Key(text)) = self;
        f.write_str(text)
    }
}

/// Cómo se firma.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signing {
    pub certificate: Certificate,
    pub reason: String,
    pub place: String,
    /// Página y esquina de la firma visible, si la lleva.
    pub mark: Option<(Sheet, Corner)>,
    /// Logo de la firma visible.
    pub emblem: Option<Emblem>,
    /// Ventana sobre la que Windows pide el PIN.
    pub owner: isize,
    /// Servicio que certifica la hora, si se usa uno.
    pub clock: Option<Service>,
}

/// Bytes reservados para la firma: caben el certificado, sus emisores, claves de 4096 bits y el sello de tiempo.
const ROOM: usize = 32 << 10;
/// Hueco cuadrado para el logo, a la izquierda del texto.
const EMBLEM: f64 = 56.0;
/// Tamaño de la firma visible sin logo, en puntos.
const MARK: (f64, f64) = (190.0, 64.0);

/// Firma el documento y devuelve la copia firmada, ya comprobada.
///
/// Si ya tenía firmas, `data` debe ser el archivo tal cual: lo nuevo se escribe al final y no se toca nada de lo
/// anterior, que es lo que las mantiene válidas.
///
/// # Errors
///
/// Si el PDF no lo admite, se cancela el PIN o la clave no responde.
pub fn sign(data: &[u8], how: &Signing) -> Result<Vec<u8>, SignError> {
    let error = |e: lopdf::Error| e.to_string();
    let mut pdf = objects::load(data)?;
    let is_signed = pdf.objects.values().any(|o| o.as_dict().is_ok_and(|d| d.has(b"ByteRange")));
    let before = if is_signed { signature::embedded(data) } else { Vec::new() };
    if is_signed {
        check_earlier(&pdf, data, &before)?;
    }
    // Lo que ya existía y cambia; lo nuevo se reconoce por su número.
    let (known, mut changed) = (pdf.max_id, Vec::new());
    let pages = objects::pages(&pdf);
    let (page_at, corner) = match how.mark {
        None => (0, None),
        Some((Sheet::At(at), corner)) => (at, Some(corner)),
        Some((Sheet::Last, corner)) => (pages.len().saturating_sub(1), Some(corner)),
    };
    let page = *pages.get(page_at).ok_or("La página no existe.")?;
    let name = how.certificate.name();

    let zero = Object::String(vec![0; ROOM], StringFormat::Hexadecimal);
    let mut value = dictionary! {
        "Type" => "Sig",
        "Filter" => "Adobe.PPKLite",
        "SubFilter" => "ETSI.CAdES.detached",
        "ByteRange" => vec![0.into(), HOLE.into(), HOLE.into(), HOLE.into()],
        "Contents" => zero,
        "Name" => text_string(&name),
        "M" => text_string(&log::pdf_date()),
    };
    if !how.reason.is_empty() {
        value.set("Reason", text_string(&how.reason));
    }
    if !how.place.is_empty() {
        value.set("Location", text_string(&how.place));
    }
    let value = pdf.add_object(value);

    let mut field = dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Sig",
        "T" => text_string(&free_name(&pdf)),
        "V" => value,
        "P" => page,
        // Se imprime y no se puede mover.
        "F" => 132,
        "Rect" => vec![0.into(), 0.into(), 0.into(), 0.into()],
    };
    if let Some(corner) = corner {
        let (area, form) = appearance(&mut pdf, page, corner, &name, how)?;
        field.set("Rect", area.map(Object::Real).to_vec());
        field.set("AP", dictionary! { "N" => form });
    }
    let field = pdf.add_object(field);
    let dict = pdf.get_dictionary(page).map_err(error)?;
    let mut annots = entry(&pdf, dict, b"Annots").and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
    annots.push(field.into());
    // Una lista guardada aparte se cambia en su sitio: así lo demás no se toca.
    if let Some(id) = own_id(&pdf, dict, b"Annots") {
        pdf.objects.insert(id, annots.into());
        changed.push(id);
    } else {
        pdf.get_dictionary_mut(page).map_err(error)?.set("Annots", annots);
        changed.push(page);
    }

    let root = pdf.trailer.get(b"Root").and_then(Object::as_reference).map_err(error)?;
    let catalog = pdf.get_dictionary(root).map_err(error)?;
    let form_id = own_id(&pdf, catalog, b"AcroForm");
    let mut form = dict_entry(&pdf, catalog, b"AcroForm").cloned().unwrap_or_default();
    let mut fields = entry(&pdf, &form, b"Fields").and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
    fields.push(field.into());
    if let Some(id) = own_id(&pdf, &form, b"Fields") {
        pdf.objects.insert(id, fields.into());
        changed.push(id);
    } else {
        form.set("Fields", fields);
    }
    // Hay firmas, y el archivo solo debe crecer por el final.
    form.set("SigFlags", 3);
    if !is_signed {
        // Pediría rehacer los campos, y con ello cambiar lo firmado.
        form.remove(b"NeedAppearances");
    }
    if let Some(id) = form_id {
        pdf.objects.insert(id, form.into());
        changed.push(id);
    } else {
        pdf.catalog_mut().map_err(error)?.set("AcroForm", form);
        changed.push(root);
    }

    let unwritten = |e: String| format!("No se pudo escribir el PDF: {e}");
    let mut file = Vec::new();
    if is_signed {
        changed.extend(pdf.objects.keys().filter(|id| id.0 > known));
        let mut update = IncrementalDocument::create_from(data.to_vec(), pdf);
        for id in changed {
            update.opt_clone_object_to_new_document(id).map_err(error)?;
        }
        update.save_to(&mut file).map_err(|e| unwritten(e.to_string()))?;
    } else {
        // Sin agrupar objetos: la firma tiene que quedar a la vista en el archivo.
        pdf.save_to(&mut file).map_err(|e| unwritten(e.to_string()))?;
    }
    let added = if is_signed { data.len() } else { 0 };
    let (start, end) = seal_range(&mut file, added)?;
    let mut message = message(how, &[&file[..start], &file[end..]])?;
    if let Some(service) = &how.clock {
        let failed = |e: String| format!("{} {}", tr(&e), tr("No se creó ningún archivo."));
        message = timestamp::add(&message, service).map_err(failed)?;
    }
    if message.len() > ROOM {
        return Err("El certificado es demasiado grande para guardarlo en el PDF.".into());
    }
    for (pair, byte) in file[start + 1..end - 1].as_chunks_mut::<2>().0.iter_mut().zip(&message) {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        pair.copy_from_slice(&[HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]);
    }
    // Se comprueba como lo haría quien lo reciba, antes de escribir nada.
    let found = signature::embedded(&file);
    let checked: Vec<_> = found.iter().map(|s| signature::verify(s, &file)).collect();
    let is_good = file.starts_with(&data[..added])
        && found.len() == before.len() + 1
        && checked.iter().all(|s| s.integrity == Integrity::Intact)
        // Solo la nueva llega hasta el final del archivo.
        && checked.iter().filter(|s| !s.extended_later).count() == 1;
    if !is_good {
        return Err("La firma no superó la comprobación; no se creó ningún archivo.".into());
    }
    Ok(file)
}

/// Mira si un documento con firmas admite otra.
fn check_earlier(pdf: &lopdf::Document, data: &[u8], earlier: &[RawSignature]) -> Result<(), SignError> {
    if earlier.is_empty() || earlier.iter().any(|s| signature::verify(s, data).integrity != Integrity::Intact) {
        return Err("Una firma anterior no es válida; no conviene firmar encima.".into());
    }
    if certified_level(pdf) == Some(1) {
        return Err("Quien certificó el documento no permite añadir más firmas.".into());
    }
    // Sin saber dónde está el índice anterior no se puede escribir a continuación.
    if pdf.xref_start == 0 {
        return Err("El documento está dañado y no se le puede añadir otra firma.".into());
    }
    Ok(())
}

/// Qué cambios permite quien certificó el documento, si alguien lo hizo: 1 es ninguno.
fn certified_level(pdf: &lopdf::Document) -> Option<i64> {
    let permits = dict_entry(pdf, pdf.catalog().ok()?, b"Perms")?;
    let value = dict_entry(pdf, permits, b"DocMDP")?;
    let list = entry(pdf, value, b"Reference")?.as_array().ok()?;
    list.iter().find_map(|o| {
        let rule = follow(pdf, o)?.as_dict().ok()?;
        if rule.get(b"TransformMethod").and_then(Object::as_name).ok()? != b"DocMDP" {
            return None;
        }
        // Sin nivel escrito vale el 2, que admite firmas.
        let level = dict_entry(pdf, rule, b"TransformParams").and_then(|p| entry(pdf, p, b"P")?.as_i64().ok());
        Some(level.unwrap_or(2))
    })
}

/// Objeto propio de una entrada, si no está escrita dentro del diccionario.
fn own_id(pdf: &lopdf::Document, dict: &Dictionary, key: &[u8]) -> Option<ObjectId> {
    pdf.dereference(dict.get(key).ok()?).ok()?.0
}

/// Ocupa el sitio de los números del tramo firmado hasta conocerlos.
const HOLE: i64 = 9_999_999_999;

/// Rellena el tramo firmado. Devuelve dónde empieza y acaba el hueco de la firma, con sus `<` y `>`.
///
/// Busca a partir de `added`: las firmas anteriores también tienen huecos sin usar.
fn seal_range(file: &mut [u8], added: usize) -> Result<(usize, usize), String> {
    const LOST: &str = "No se encontró el sitio de la firma en el archivo.";
    let mark = HOLE.to_string();
    let first = memchr::memmem::rfind(file, format!("{mark} {mark} {mark}").as_bytes()).ok_or(LOST)?;
    let zeros = vec![b'0'; ROOM * 2];
    let start = memchr::memmem::find(&file[added..], &zeros).map(|i| i + added);
    let start = start.filter(|&i| i > 0 && file[i - 1] == b'<').ok_or(LOST)? - 1;
    let end = start + ROOM * 2 + 2;
    if file.get(end - 1) != Some(&b'>') {
        return Err(LOST.into());
    }
    let width = mark.len();
    let text = format!("{start:<width$} {end:<width$} {:<width$}", file.len() - end);
    file[first..first + text.len()].copy_from_slice(text.as_bytes());
    Ok((start, end))
}

/// Un nombre de campo que el documento no use.
fn free_name(pdf: &lopdf::Document) -> String {
    let used: Vec<String> = pdf
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok()?.get(b"T").ok())
        .filter_map(|t| lopdf::decode_text_string(follow(pdf, t)?).ok())
        .collect();
    (1..).map(|n| format!("Firma{n}")).find(|n| !used.contains(n)).unwrap_or_default()
}

/// Zonas de la página que ya tienen un campo, como otra firma.
fn occupied(pdf: &lopdf::Document, page: ObjectId) -> Vec<[f64; 4]> {
    let annots = pdf.get_dictionary(page).ok().and_then(|d| entry(pdf, d, b"Annots")?.as_array().ok());
    annots
        .into_iter()
        .flatten()
        .filter_map(|o| follow(pdf, o)?.as_dict().ok())
        .filter(|d| d.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Widget"))
        .filter_map(|d| <[f64; 4]>::try_from(objects::numbers(pdf, entry(pdf, d, b"Rect")?)).ok())
        .map(|[a, b, c, d]| [a.min(c), b.min(d), a.max(c), b.max(d)])
        .filter(|r| r[2] > r[0] && r[3] > r[1])
        .collect()
}

/// Dibuja la firma visible. Devuelve su sitio en la página y el dibujo.
fn appearance(
    pdf: &mut lopdf::Document,
    page: ObjectId,
    corner: Corner,
    name: &str,
    how: &Signing,
) -> Result<([f64; 4], ObjectId), String> {
    /// Distancia al borde de la hoja.
    const GAP: f64 = 28.0;
    /// Separación entre dos firmas.
    const SPACE: f64 = 6.0;
    const COLUMNS: usize = 8;
    const ROWS: usize = 40;
    const SIZE: f64 = 7.5;
    let logo = how.emblem.as_ref().map(|e| e.embed(pdf));
    // El texto empieza a la derecha del logo.
    let shift = if logo.is_some() { EMBLEM + 4.0 } else { 0.0 };
    let mark = (MARK.0 + shift, MARK.1);
    let whole = objects::from_view(pdf, page, [0.0, 0.0, 1.0, 1.0]).ok_or("Una página no tiene tamaño.")?;
    let turns = objects::turns(pdf, page);
    let (mut w, mut h) = (whole[2] - whole[0], whole[3] - whole[1]);
    if turns % 2 == 1 {
        std::mem::swap(&mut w, &mut h);
    }
    // Una hoja más pequeña que la firma la encoge.
    let k = ((w - GAP) / mark.0).min((h - GAP) / mark.1).clamp(0.05, 1.0);
    let (mw, mh) = (mark.0 * k, mark.1 * k);
    let gap = GAP.min((w - mw) / 2.0).min((h - mh) / 2.0).max(0.0);
    let is_left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
    let is_top = matches!(corner, Corner::TopLeft | Corner::TopRight);
    let place = |column: usize, row: usize| {
        let (dx, dy) = (gap + column as f64 * (mw + SPACE), gap + row as f64 * (mh + SPACE));
        let x = if is_left { dx } else { w - dx - mw };
        let y = if is_top { dy } else { h - dy - mh };
        let fits = x >= 0.0 && y >= 0.0 && x + mw <= w && y + mh <= h;
        fits.then(|| objects::from_view(pdf, page, [x / w, y / h, (x + mw) / w, (y + mh) / h])).flatten()
    };
    // Si ya hay algo firmado ahí, se apila junto a ello hacia el centro de la hoja.
    let taken = occupied(pdf, page);
    let is_free = |a: &[f64; 4]| taken.iter().all(|b| a[2] <= b[0] || b[2] <= a[0] || a[3] <= b[1] || b[3] <= a[1]);
    let free = (0..COLUMNS).flat_map(|c| (0..ROWS).map(move |r| (c, r))).filter_map(|(c, r)| place(c, r)).find(is_free);
    let area = free.or_else(|| place(0, 0)).ok_or("Una página no tiene tamaño.")?;

    let mut lines = vec![(false, tr("Firmado digitalmente por:").into_owned())];
    let limit = 42;
    lines.extend(wrap(name, limit - 4).into_iter().take(2).map(|l| (true, l)));
    if !how.reason.is_empty() {
        let text = tr(&format!("Motivo: {}", how.reason)).into_owned();
        lines.extend(wrap(&text, limit).into_iter().take(2).map(|l| (false, l)));
    }
    lines.push((false, tr(&format!("Fecha: {}", crate::seals::now())).into_owned()));
    let step = ((MARK.1 - 8.0) / lines.len() as f64).min(SIZE * 1.35);
    let size = SIZE.min(step / 1.15);
    let mut ops = format!(
        "q 1 1 1 rg 0.1 0.25 0.55 RG 0.8 w 0.4 0.4 {:.1} {:.1} re B 0.1 0.25 0.55 rg 0 0 4 {:.1} re f Q\n",
        mark.0 - 0.8,
        mark.1 - 0.8,
        mark.1
    )
    .into_bytes();
    if let Some((_, aspect)) = logo {
        let (w, h) = if aspect > 1.0 { (EMBLEM, EMBLEM / aspect) } else { (EMBLEM * aspect, EMBLEM) };
        let (x, y) = (7.0 + (EMBLEM - w) / 2.0, (mark.1 - h) / 2.0);
        ops.extend(format!("q {w:.2} 0 0 {h:.2} {x:.2} {y:.2} cm /L Do Q\n").into_bytes());
    }
    ops.extend(b"BT 0 0 0 rg\n");
    // Centrado en vertical.
    let mut base = (mark.1 + step * lines.len() as f64) / 2.0 - size;
    for (bold, line) in &lines {
        let font = if *bold { "FB" } else { "FN" };
        ops.extend(format!("/{font} {size:.2} Tf 1 0 0 1 {:.2} {base:.2} Tm <", 11.0 + shift).into_bytes());
        ops.extend(line.chars().flat_map(|c| format!("{:02X}", latin(c)).into_bytes()));
        ops.extend(b"> Tj\n");
        base -= step;
    }
    ops.extend(b"ET");
    let font = |name: &str| {
        dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => name, "Encoding" => "WinAnsiEncoding",
        }
    };
    let fonts = dictionary! { "FN" => font("Helvetica"), "FB" => font("Helvetica-Bold") };
    let mut resources = dictionary! { "Font" => fonts };
    if let Some((logo, _)) = logo {
        resources.set("XObject", dictionary! { "L" => logo });
    }
    // Gira el dibujo al revés que la página, para que se lea derecho.
    let matrix = [[1, 0, 0, 1], [0, 1, -1, 0], [-1, 0, 0, -1], [0, -1, 1, 0]][turns as usize];
    let mut matrix: Vec<Object> = matrix.iter().map(|&n| Object::Integer(n)).collect();
    matrix.extend([0.into(), 0.into()]);
    let dict: Dictionary = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "BBox" => vec![0.into(), 0.into(), Object::Real(mark.0), Object::Real(mark.1)],
        "Matrix" => matrix,
        "Resources" => resources,
    };
    Ok((area, pdf.add_object(objects::packed(dict, ops))))
}

/// Letra en la codificación de Windows para Europa occidental, que cubre los seis idiomas.
fn latin(c: char) -> u8 {
    match c {
        ' '..='~' | '\u{A0}'..='ÿ' => c as u8,
        '€' => 0x80,
        '‘' => 0x91,
        '’' => 0x92,
        '“' => 0x93,
        '”' => 0x94,
        '–' => 0x96,
        '—' => 0x97,
        'œ' => 0x9C,
        'Œ' => 0x8C,
        _ => b'?',
    }
}

/// Identifica el certificado dentro de lo firmado, para que no se pueda cambiar por otro (RFC 5035).
fn certificate_id(cert: &Certificate) -> Result<Vec<u8>, String> {
    let mut sha = Sha256::new()?;
    sha.update(cert.encoded())?;
    let mut out = vec![0x30, 0x26, 0x30, 0x24, 0x30, 0x22, 0x04, 0x20];
    let hash = sha.finish()?;
    out.extend((0..32).filter_map(|i| u8::from_str_radix(hash.get(i * 2..i * 2 + 2)?, 16).ok()));
    Ok(out)
}

/// Pide a Windows que firme los trozos. Es cuando se escribe el PIN.
fn message(how: &Signing, parts: &[&[u8]]) -> Result<Vec<u8>, SignError> {
    let cert = &how.certificate;
    let mut id = certificate_id(cert)?;
    let mut value = CRYPT_INTEGER_BLOB { cbData: id.len() as u32, pbData: id.as_mut_ptr() };
    let mut oid = *b"1.2.840.113549.1.9.16.2.47\0";
    let mut attribute = CRYPT_ATTRIBUTE { pszObjId: oid.as_mut_ptr(), cValue: 1, rgValue: &mut value };
    let mut sha256 = *b"2.16.840.1.101.3.4.2.1\0";
    // SAFETY: certificado vivo.
    let chain = unsafe { signature::issuers(cert.0) };
    let mut included: Vec<*mut CERT_CONTEXT> = std::iter::once(cert).chain(&chain).map(|c| c.0.cast_mut()).collect();
    let mut para = CRYPT_SIGN_MESSAGE_PARA {
        cbSize: size_of::<CRYPT_SIGN_MESSAGE_PARA>() as u32,
        dwMsgEncodingType: X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
        pSigningCert: cert.0,
        cMsgCert: included.len() as u32,
        rgpMsgCert: included.as_mut_ptr(),
        cAuthAttr: 1,
        rgAuthAttr: &mut attribute,
        ..Default::default()
    };
    para.HashAlgorithm.pszObjId = sha256.as_mut_ptr();
    let pointers: Vec<*const u8> = parts.iter().map(|p| p.as_ptr()).collect();
    let lengths: Vec<u32> = parts
        .iter()
        .map(|p| u32::try_from(p.len()))
        .collect::<Result<_, _>>()
        .map_err(|_| "El documento es demasiado grande para firmarlo.")?;
    let mut out = vec![0u8; ROOM * 2];
    let mut len = out.len() as u32;
    // SAFETY: todas las estructuras y los trozos viven hasta el final de la llamada, y el búfer declara su tamaño real.
    // La clave queda guardada en el propio certificado, así que el PIN se pide una sola vez y sobre esta ventana.
    let ok = unsafe {
        let owner = how.owner as *mut c_void;
        let (mut key, mut spec, mut must_free) = (0, 0, 0);
        let flags = CRYPT_ACQUIRE_CACHE_FLAG
            | CRYPT_ACQUIRE_ALLOW_NCRYPT_KEY_FLAG
            | if owner.is_null() { 0 } else { CRYPT_ACQUIRE_WINDOW_HANDLE_FLAG };
        let window = if owner.is_null() { ptr::null() } else { (&raw const owner).cast() };
        CryptAcquireCertificatePrivateKey(cert.0, flags, window, &mut key, &mut spec, &mut must_free) != 0
            && CryptSignMessage(
                &para,
                1,
                parts.len() as u32,
                pointers.as_ptr(),
                lengths.as_ptr(),
                out.as_mut_ptr(),
                &mut len,
            ) != 0
    };
    if !ok {
        // SAFETY: lee el error del hilo.
        return Err(SignError::Key(explained(unsafe { GetLastError() })));
    }
    out.truncate(len as usize);
    Ok(out)
}

fn explained(code: u32) -> String {
    /// `ERROR_CANCELLED` como resultado de COM.
    const CANCELLED: u32 = 0x8007_0000 | ERROR_CANCELLED;
    match code {
        ERROR_CANCELLED | CANCELLED | 0x8009_0036 | 0x8010_006E | 0x8010_0002 => {
            "Firma cancelada; no se creó ningún archivo.".into()
        }
        0x8010_006B => "El PIN no es correcto. Cuidado: tras varios intentos se bloquea.".into(),
        0x8010_006C => "El PIN está bloqueado. Debe desbloquearlo la entidad que emitió el certificado.".into(),
        0x8010_0069 | 0x8010_000C | 0x8010_0017 | 0x8010_002E => {
            "No se encontró la tarjeta. Revisa el lector y que el DNI esté bien insertado.".into()
        }
        0x8009_000D | 0x8009_0016 | 0x8009_200B => {
            "Este certificado no tiene su clave privada disponible en este equipo.".into()
        }
        0x8009_0008 => "El programa de este certificado no admite SHA-256; actualízalo para poder firmar.".into(),
        _ => format!("Windows no pudo firmar (código {code:#010X})."),
    }
}

#[cfg(test)]
pub use tests::named as test_certificate;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use windows_sys::Win32::Security::Cryptography::{
        PFXImportCertStore, PKCS12_ALWAYS_CNG_KSP, PKCS12_NO_PERSIST_KEY,
    };

    use super::*;
    use crate::pdfium::{Library, TEST_LOCK, test_dll};
    use crate::signature::{Trust, verify};
    use crate::text::Rect;

    /// Certificado de prueba. Se abre solo en memoria: no toca los certificados de este equipo.
    pub fn named(name: &str) -> Certificate {
        let mut data = include_bytes!("../tests/fixtures/firma-prueba.pfx").to_vec();
        let blob = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_mut_ptr() };
        // SAFETY: datos y contraseña vivos durante la llamada.
        let store = Store(unsafe {
            PFXImportCertStore(&blob, wide("prueba").as_ptr(), PKCS12_NO_PERSIST_KEY | PKCS12_ALWAYS_CNG_KSP)
        });
        assert!(!store.0.is_null(), "se importa");
        let all = certificates(&store);
        let names: Vec<_> = all.iter().map(Certificate::name).collect();
        all.into_iter().find(|c| c.name().contains(name)).unwrap_or_else(|| panic!("está entre {names:?}"))
    }

    fn certificate() -> Certificate {
        named("Persona")
    }

    /// Cuarto de la página donde debe quedar.
    fn area_of(corner: Corner) -> Rect {
        let left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
        let top = matches!(corner, Corner::TopLeft | Corner::TopRight);
        let (x0, y0) = (if left { 0.0 } else { 0.5 }, if top { 0.0 } else { 0.5 });
        Rect { x0, y0, x1: x0 + 0.5, y1: y0 + 0.5 }
    }

    #[test]
    fn signs_a_copy_that_verifies_and_detects_changes() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("PDFium carga");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let data = std::fs::read(path).expect("se lee");
        // La página 2 está girada: la firma debe verse derecha y en su esquina.
        for (page, corner) in [(0, Corner::BottomRight), (1, Corner::TopLeft), (1, Corner::BottomRight)] {
            let how = Signing {
                certificate: certificate(),
                reason: "Visto bueno (año)".into(),
                place: "Trujillo".into(),
                mark: Some((Sheet::At(page), corner)),
                emblem: (page == 1).then(|| Emblem::plain(80, 64, [220, 0, 0, 255])),
                owner: 0,
                clock: None,
            };
            let file = sign(&data, &how).expect("firma");
            let doc = library.open_bytes(file.clone(), None).expect("se abre");
            let raw = doc.signatures();
            assert_eq!(raw.len(), 1);
            let seen = verify(&raw[0], &file);
            assert_eq!(
                (seen.integrity, seen.trust, seen.extended_later),
                (Integrity::Intact, Trust::UnknownIssuer, false)
            );
            assert_eq!((seen.signer.as_str(), seen.reason.as_str()), ("Persona de Prueba", "Visto bueno (año)"));

            let mut altered = file.clone();
            let at = memchr::memmem::find(&altered, b"/MediaBox").expect("hay páginas");
            altered[at + 1] ^= 1;
            assert_eq!(verify(&raw[0], &altered).integrity, Integrity::Broken);

            doc.apply(&crate::pdfium::Edit::Flatten).expect("fija la firma visible");
            let doc = library.open_bytes(doc.to_bytes().expect("guarda"), None).expect("se abre");
            let text = doc.text(page).expect("texto");
            let hit = text.find("Persona de Prueba");
            assert_eq!(hit.len(), 1, "{}", text.slice(0, 9999));
            let r = text.rects(hit[0].0, hit[0].1)[0];
            let zone = area_of(corner);
            assert!(r.x1 - r.x0 > r.y1 - r.y0 && zone.contains(r.x0, r.y0) && zone.contains(r.x1, r.y1), "{r:?}");
        }
        let hidden = Signing {
            certificate: certificate(),
            reason: String::new(),
            place: String::new(),
            mark: None,
            emblem: None,
            owner: 0,
            clock: None,
        };
        let file = sign(&data, &hidden).expect("firma sin marca");
        assert_eq!(signature::embedded(&file).len(), 1);
    }

    #[test]
    #[ignore = "usa Internet"]
    fn certifies_the_time() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let data = std::fs::read(path).expect("se lee");
        let service = Service { url: timestamp::FREE.into(), user: String::new(), password: String::new() };
        let how = Signing {
            certificate: certificate(),
            reason: String::new(),
            place: String::new(),
            mark: None,
            emblem: None,
            owner: 0,
            clock: Some(service),
        };
        let file = sign(&data, &how).expect("firma y sella");
        let seen = verify(&signature::embedded(&file)[0], &file);
        println!("{seen:?}");
        let clock = seen.clock.expect("lleva sello");
        assert!(seen.integrity == Integrity::Intact && clock.is_trusted && clock.by.contains("DigiCert"));
        assert_eq!(seen.date[..10], crate::seals::now()[..10]);
        // Un servicio que no existe no deja un archivo a medias.
        let broken = Service { url: "https://sello.invalid/x".into(), user: String::new(), password: String::new() };
        assert!(sign(&data, &Signing { clock: Some(broken), ..how }).is_err());
    }

    #[test]
    fn a_second_signature_keeps_the_first() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("PDFium carga");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let plain = std::fs::read(path).expect("se lee");
        // También con los objetos agrupados y el índice comprimido, como los guardan otros programas.
        let mut grouped = objects::load(&plain).expect("se lee");
        let grouped = objects::save(&mut grouped).expect("se guarda");
        for (round, data) in [plain, grouped].into_iter().enumerate() {
            let how = |reason: &str, sheet| Signing {
                certificate: certificate(),
                reason: reason.into(),
                place: String::new(),
                mark: Some((sheet, Corner::BottomRight)),
                emblem: None,
                owner: 0,
                clock: None,
            };
            let first = sign(&data, &how("Primera", Sheet::Last)).expect("firma");
            let second = sign(&first, &how("Segunda", Sheet::Last)).expect("vuelve a firmar");
            let third = sign(&second, &how("Tercera", Sheet::At(0))).expect("firma por tercera vez");
            assert!(third.starts_with(&second) && second.starts_with(&first), "nada de lo anterior cambia");
            let doc = library.open_bytes(third.clone(), None).expect("se abre");
            let mut raw = doc.signatures();
            raw.sort_by_key(|s| s.range[1]);
            let seen: Vec<_> = raw.iter().map(|s| verify(s, &third)).collect();
            assert!(seen.iter().all(|s| s.integrity == Integrity::Intact), "{round}: {seen:?}");
            assert_eq!(seen.iter().map(|s| s.extended_later).filter(|e| *e).count(), 2);
            // Las dos de la última página no se pisan.
            let pdf = objects::load(&third).expect("se lee");
            let pages = objects::pages(&pdf);
            let areas = occupied(&pdf, *pages.last().expect("hay páginas"));
            assert_eq!(areas.len(), 2);
            assert!(
                areas[0][3] <= areas[1][1] || areas[1][3] <= areas[0][1] || areas[0][2] <= areas[1][0],
                "{areas:?}"
            );

            let mut altered = second.clone();
            let at = memchr::memmem::find(&altered, b"stream").expect("hay contenido");
            altered[at + 20] ^= 1;
            assert!(sign(&altered, &how("Otra", Sheet::Last)).is_err(), "no se firma sobre algo alterado");
        }
    }

    #[test]
    fn a_closed_document_takes_no_more_signatures() {
        let build = |level: Option<i64>| {
            let mut pdf = lopdf::Document::with_version("1.7");
            let mut params = dictionary! { "Type" => "TransformParams" };
            if let Some(level) = level {
                params.set("P", level);
            }
            let rule = dictionary! { "TransformMethod" => "DocMDP", "TransformParams" => params };
            let value = pdf.add_object(dictionary! { "Reference" => vec![rule.into()] });
            let root = pdf.add_object(dictionary! { "Perms" => dictionary! { "DocMDP" => value } });
            pdf.trailer.set("Root", root);
            certified_level(&pdf)
        };
        assert_eq!([build(Some(1)), build(Some(3)), build(None)], [Some(1), Some(3), Some(2)]);
        assert_eq!(certified_level(&lopdf::Document::new()), None);
    }
}
