//! Verificación de firmas digitales con los servicios criptográficos de Windows. Solo lectura.

use std::io::Read;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Security::Cryptography::{
    CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, CERT_CHAIN_CONTEXT, CERT_CHAIN_PARA,
    CERT_CHAIN_REVOCATION_ACCUMULATIVE_TIMEOUT, CERT_CHAIN_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, CERT_CONTEXT,
    CERT_DIGITAL_SIGNATURE_KEY_USAGE, CERT_NAME_ISSUER_FLAG, CERT_NAME_SIMPLE_DISPLAY_TYPE,
    CERT_NON_REPUDIATION_KEY_USAGE, CERT_TRUST_IS_NOT_TIME_VALID, CERT_TRUST_IS_OFFLINE_REVOCATION,
    CERT_TRUST_IS_PARTIAL_CHAIN, CERT_TRUST_IS_REVOKED, CERT_TRUST_IS_UNTRUSTED_ROOT,
    CERT_TRUST_REVOCATION_STATUS_UNKNOWN, CRYPT_VERIFY_MESSAGE_PARA, CTL_USAGE, CertCloseStore,
    CertFreeCertificateChain, CertFreeCertificateContext, CertGetCertificateChain, CertGetEnhancedKeyUsage,
    CertGetIntendedKeyUsage, CertGetNameStringW, CryptGetMessageCertificates, CryptVerifyDetachedMessageSignature,
    PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};

use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use crate::i18n::{self, tr};
use crate::pdfium::{Document, RawSignature};
use crate::sign::Certificate;
use crate::timestamp::{self, Stamp};
use crate::trust::TrustList;

const ENCODING: u32 = X509_ASN_ENCODING | PKCS_7_ASN_ENCODING;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Integrity {
    Intact,
    /// El contenido firmado cambió o la firma está dañada.
    Broken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Trusted,
    /// El certificado no estaba vigente al firmar.
    Expired,
    /// Windows no reconoce a la entidad que emitió el certificado.
    UnknownIssuer,
    /// El certificado no sirve para firmar documentos o la firma usa un resumen inseguro.
    Unsuitable,
}

/// Resultado de preguntar por Internet si el certificado fue anulado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revocation {
    /// Todavía se está consultando.
    Pending,
    Good,
    /// Anulado antes de la fecha declarada de la firma, o sin fecha conocida.
    Revoked,
    /// Anulado después de la fecha declarada de la firma.
    RevokedLater,
    /// Sin conexión o la entidad emisora no respondió: no significa que sea válido.
    Unavailable,
    /// No se consulta: el emisor no es de confianza.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub signer: String,
    pub issuer: String,
    pub reason: String,
    /// Fecha declarada por el firmante, como `22/10/2026 11:34`.
    pub date: String,
    pub integrity: Integrity,
    pub trust: Trust,
    pub revocation: Revocation,
    /// La entidad que emitió el certificado está en la lista oficial del Indecopi.
    pub is_accredited: bool,
    /// Quién certifica la hora, si lleva sello de tiempo. Entonces `date` es la certificada.
    pub clock: Option<Clock>,
    /// Certificados desde el firmante hasta la entidad raíz.
    pub path: Vec<Link>,
    /// Si hay contenido añadido después de firmar, por ejemplo otra firma.
    pub extended_later: bool,
}

/// Servicio que puso un sello de tiempo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    pub by: String,
    /// Windows o el Indecopi lo reconocen. Si no, su hora no prueba nada.
    pub is_trusted: bool,
}

/// Certificado de la ruta de certificación.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub subject: String,
    pub issuer: String,
    pub serial: String,
    /// Vigencia.
    pub from: String,
    pub to: String,
    pub is_accredited: bool,
}

/// Cuánto se puede confiar en una firma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Good,
    Doubtful,
    Bad,
}

impl Signature {
    /// Conclusión, con las palabras que se muestran.
    pub fn verdict(&self) -> (Verdict, &'static str) {
        match (self.integrity, self.trust) {
            (Integrity::Broken, _) => (Verdict::Bad, "No válida"),
            _ if self.revocation == Revocation::Revoked => (Verdict::Bad, "Certificado revocado"),
            (_, Trust::Trusted) if self.extended_later => (Verdict::Good, "Válida hasta su firma"),
            (_, Trust::Trusted) => (Verdict::Good, "Válida"),
            (_, Trust::Unsuitable) => (Verdict::Doubtful, "No apto para firmar"),
            (_, Trust::Expired) => (Verdict::Doubtful, "Certificado no vigente"),
            (_, Trust::UnknownIssuer) => (Verdict::Doubtful, "Emisor no reconocido"),
        }
    }

    pub fn revocation_text(&self) -> &'static str {
        match self.revocation {
            Revocation::Pending => "Revocación: consultando…",
            Revocation::Good => "Revocación: no figura como revocado.",
            Revocation::Revoked => "Revocación: REVOCADO.",
            Revocation::RevokedLater => "Revocación: revocado después de la fecha de la firma.",
            Revocation::Unavailable => "Revocación: no se pudo consultar.",
            Revocation::Skipped => "",
        }
    }

    /// De dónde sale la hora.
    pub fn clock_text(&self) -> String {
        match &self.clock {
            Some(c) if c.is_trusted => format!("Hora certificada por {}", c.by),
            Some(c) => format!("Sello de tiempo de {}, que no se reconoce", c.by),
            None => "Hora del equipo de quien firmó".to_owned(),
        }
    }
}

/// Trozos firmados del archivo, o ninguno si el tramo declarado no es de fiar.
fn signed_parts<'f>(raw: &RawSignature, file: &'f [u8]) -> Vec<&'f [u8]> {
    let parts: Option<Vec<&[u8]>> = raw.range.iter().map(|&(at, len)| file.get(at..at.checked_add(len)?)).collect();
    // El tramo sin firmar solo puede ser el que ocupa la propia firma, escrita en hexadecimal.
    let is_sound = matches!(raw.range[..], [(0, a), (b, _)]
        if a < b && file.get(a) == Some(&b'<') && file.get(b - 1) == Some(&b'>')
            && file[a + 1..b - 1].iter().all(u8::is_ascii_hexdigit));
    parts.filter(|_| is_sound).unwrap_or_default()
}

/// Comprueba la firma y abre el certificado del firmante, que quien llama debe liberar.
///
/// Windows solo entrega el certificado si recibe también el contenido firmado.
fn open_signer(raw: &RawSignature, file: &[u8]) -> Option<(bool, *const CERT_CONTEXT)> {
    let len = u32::try_from(raw.contents.len()).ok()?;
    let parts = signed_parts(raw, file);
    let pointers: Vec<*const u8> = parts.iter().map(|p| p.as_ptr()).collect();
    let lengths: Vec<u32> = parts.iter().map(|p| u32::try_from(p.len())).collect::<Result<_, _>>().ok()?;
    let para = CRYPT_VERIFY_MESSAGE_PARA {
        cbSize: size_of::<CRYPT_VERIFY_MESSAGE_PARA>() as u32,
        dwMsgAndCertEncodingType: ENCODING,
        ..Default::default()
    };
    let mut cert: *mut CERT_CONTEXT = ptr::null_mut();
    // SAFETY: los punteros y longitudes describen trozos vivos de `file` y `raw`.
    let valid = unsafe {
        CryptVerifyDetachedMessageSignature(
            &para,
            0,
            raw.contents.as_ptr(),
            len,
            parts.len() as u32,
            pointers.as_ptr(),
            lengths.as_ptr(),
            &mut cert,
        )
    } != 0;
    (!cert.is_null()).then_some((valid && !parts.is_empty(), cert.cast_const()))
}

/// Verifica una firma contra los bytes del archivo.
pub fn verify(raw: &RawSignature, file: &[u8]) -> Signature {
    verify_with(raw, file, &TrustList::default())
}

/// Verifica una firma dando por buenas también a las entidades de una lista.
pub fn verify_with(raw: &RawSignature, file: &[u8], list: &TrustList) -> Signature {
    let end = raw.range.last().map_or(0, |r| r.0.saturating_add(r.1));
    let mut result = Signature {
        signer: String::new(),
        issuer: String::new(),
        reason: raw.reason.clone(),
        date: readable_date(&raw.time),
        integrity: Integrity::Broken,
        trust: Trust::UnknownIssuer,
        revocation: Revocation::Skipped,
        is_accredited: false,
        clock: None,
        path: Vec::new(),
        extended_later: file.get(end..).is_some_and(|rest| rest.iter().any(|b| !b.is_ascii_whitespace())),
    };
    let Some((valid, cert)) = open_signer(raw, file) else { return result };
    // SAFETY: certificado recién abierto, que se libera una vez al final.
    unsafe {
        result.signer = name(cert, 0);
        result.issuer = name(cert, CERT_NAME_ISSUER_FLAG);
        if valid {
            result.integrity = Integrity::Intact;
        }
        let declared = file_time(&raw.time);
        let stamp = timestamp::of(&raw.contents);
        let when = match &stamp {
            Some(stamp) => {
                let is_trusted = is_clock(stamp, list);
                result.clock = Some(Clock { by: stamp.signer.name(), is_trusted });
                // Una hora que no certifica nadie conocido vale lo mismo que la declarada.
                let time = is_trusted.then_some(stamp.time);
                if let Some(time) = &time {
                    result.date = local_date(time);
                }
                time.or(declared)
            }
            None => declared,
        };
        (result.trust, result.is_accredited) = trust(cert, &raw.contents, when.as_ref(), list);
        result.path = links(cert, &raw.contents, list);
        // Preguntar por un certificado de emisor desconocido sería conectarse a donde diga el documento.
        if result.integrity == Integrity::Intact && matches!(result.trust, Trust::Trusted | Trust::Expired) {
            result.revocation = Revocation::Pending;
        }
        CertFreeCertificateContext(cert);
    }
    result
}

/// # Safety
/// `cert` debe ser un certificado abierto.
pub unsafe fn name(cert: *const CERT_CONTEXT, flags: u32) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: certificado válido y búfer con su tamaño real.
    let len = unsafe {
        CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, flags, ptr::null(), buf.as_mut_ptr(), buf.len() as u32)
    };
    String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)])
}

/// Usa la cadena de confianza de un certificado, en la fecha indicada.
///
/// # Safety
/// `cert` debe ser un certificado abierto. La cadena solo vale durante `f`.
unsafe fn with_chain<R>(
    cert: *const CERT_CONTEXT,
    message: &[u8],
    when: Option<&FILETIME>,
    flags: u32,
    f: impl FnOnce(&CERT_CHAIN_CONTEXT) -> R,
) -> Option<R> {
    /// Tiempo máximo para todas las consultas, en milisegundos.
    const TIMEOUT: u32 = 20_000;
    let para = CERT_CHAIN_PARA {
        cbSize: size_of::<CERT_CHAIN_PARA>() as u32,
        dwUrlRetrievalTimeout: TIMEOUT,
        ..Default::default()
    };
    // SAFETY: certificado válido y estructuras locales; almacén y cadena se liberan una vez.
    unsafe {
        let store = CryptGetMessageCertificates(ENCODING, 0, 0, message.as_ptr(), message.len() as u32);
        let mut chain: *mut CERT_CHAIN_CONTEXT = ptr::null_mut();
        let time = when.map_or(ptr::null(), ptr::from_ref);
        let found =
            CertGetCertificateChain(ptr::null_mut(), cert, time, store, &para, flags, ptr::null(), &mut chain) != 0;
        let result = chain.as_ref().filter(|_| found).map(f);
        if !chain.is_null() {
            CertFreeCertificateChain(chain);
        }
        if !store.is_null() {
            CertCloseStore(store, 0);
        }
        result
    }
}

/// Certificados de los emisores que Windows conoce, sin el de la entidad raíz: se guardan con la firma para que se
/// pueda comprobar en otro equipo.
///
/// # Safety
/// `cert` debe ser un certificado abierto.
pub unsafe fn issuers(cert: *const CERT_CONTEXT) -> Vec<Certificate> {
    // SAFETY: lo garantiza quien llama; los de la cadena se copian antes de soltarla.
    unsafe {
        with_chain(cert, &[], None, CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, |chain| {
            let is_root = |c: *const CERT_CONTEXT| name(c, 0) == name(c, CERT_NAME_ISSUER_FLAG);
            let all = elements(chain).into_iter().skip(1);
            all.filter(|&c| !is_root(c)).map(|c| Certificate::copy(c)).collect()
        })
        .unwrap_or_default()
    }
}

/// Certificados de una cadena, del firmante a la raíz.
///
/// # Safety
/// `chain` debe venir de Windows y seguir viva.
unsafe fn elements(chain: &CERT_CHAIN_CONTEXT) -> Vec<*const CERT_CONTEXT> {
    // SAFETY: Windows garantiza los contadores y sus listas; cada puntero opcional se comprueba.
    unsafe {
        let Some(simple) = chain.rgpChain.as_ref().and_then(|c| c.as_ref()) else { return Vec::new() };
        let all = std::slice::from_raw_parts(simple.rgpElement, simple.cElement as usize);
        all.iter().filter_map(|e| e.as_ref()).map(|e| e.pCertContext).collect()
    }
}

/// Fallos de la cadena en una fecha, sin conectarse a Internet, y si la avala alguien que reconoce `knows`.
///
/// # Safety
/// `cert` debe ser un certificado abierto.
unsafe fn chain_status(
    cert: *const CERT_CONTEXT,
    message: &[u8],
    when: Option<&FILETIME>,
    knows: impl Fn(&[u8]) -> bool,
) -> Option<(u32, bool)> {
    // SAFETY: lo garantiza quien llama; los certificados se leen mientras la cadena sigue viva.
    unsafe {
        with_chain(cert, message, when, CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, |chain| {
            let is_known = elements(chain).iter().any(|c| knows(Certificate::copy(*c).encoded()));
            let status = chain.TrustStatus.dwErrorStatus;
            // La lista oficial suple a la raíz que Windows no conoce, pero no a una firma rota ni a una caducada.
            let forgiven = if is_known { CERT_TRUST_IS_UNTRUSTED_ROOT | CERT_TRUST_IS_PARTIAL_CHAIN } else { 0 };
            (status & !forgiven, is_known)
        })
    }
}

/// Si el sello viene de un servicio de hora reconocido por Windows o por la lista.
fn is_clock(stamp: &Stamp, list: &TrustList) -> bool {
    const TIME_STAMPING: &[u8] = b"1.3.6.1.5.5.7.3.8";
    let cert = stamp.signer.as_ptr();
    let knows = |c: &[u8]| list.has_clock(c) || list.has_issuer(c);
    // SAFETY: certificado vivo.
    unsafe {
        chain_status(cert, &stamp.token, Some(&stamp.time), knows).is_some_and(|(status, _)| status == 0)
            && usages(cert).is_some_and(|all| all.iter().any(|u| u == TIME_STAMPING))
    }
}

/// Ruta de certificación, para mostrarla.
///
/// # Safety
/// `cert` debe ser un certificado abierto.
unsafe fn links(cert: *const CERT_CONTEXT, message: &[u8], list: &TrustList) -> Vec<Link> {
    // SAFETY: lo garantiza quien llama; los certificados se leen mientras la cadena sigue viva.
    unsafe {
        let read = |&c: &*const CERT_CONTEXT| {
            let info = &*(*c).pCertInfo;
            let number = std::slice::from_raw_parts(info.SerialNumber.pbData, info.SerialNumber.cbData as usize);
            let day = |t: &FILETIME| local_date(t).chars().take(10).collect();
            Link {
                subject: name(c, 0),
                issuer: name(c, CERT_NAME_ISSUER_FLAG),
                // Windows guarda el número al revés.
                serial: number.iter().rev().map(|b| format!("{b:02X}")).collect(),
                from: day(&info.NotBefore),
                to: day(&info.NotAfter),
                is_accredited: list.has_issuer(Certificate::copy(c).encoded()),
            }
        };
        with_chain(cert, message, None, CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, |chain| {
            elements(chain).iter().map(read).collect()
        })
        .unwrap_or_default()
    }
}

/// Comprueba la cadena en la fecha de la firma, sin conectarse a Internet. Dice también si la avala la lista.
///
/// # Safety
/// `cert` debe ser un certificado abierto.
unsafe fn trust(cert: *const CERT_CONTEXT, message: &[u8], when: Option<&FILETIME>, list: &TrustList) -> (Trust, bool) {
    // SAFETY: lo garantiza quien llama.
    let found = unsafe { chain_status(cert, message, when, |c| list.has_issuer(c)) };
    let trust = match found.map(|f| f.0) {
        // SAFETY: lo garantiza quien llama.
        Some(0) if !unsafe { is_for_signing(cert) } || uses_weak_digest(message) => Trust::Unsuitable,
        Some(0) => Trust::Trusted,
        // Solo si la vigencia es el único problema: un emisor desconocido es más grave.
        Some(CERT_TRUST_IS_NOT_TIME_VALID) => Trust::Expired,
        _ => Trust::UnknownIssuer,
    };
    (trust, found.is_some_and(|f| f.1))
}

/// Usos para los que se emitió un certificado. `None` si no los limita.
///
/// # Safety
/// `cert` debe ser un certificado abierto.
unsafe fn usages(cert: *const CERT_CONTEXT) -> Option<Vec<Vec<u8>>> {
    // SAFETY: certificado válido; el búfer tiene el tamaño que informa la primera llamada y está alineado para
    // `CTL_USAGE`, que contiene punteros a él mismo.
    unsafe {
        let mut len = 0;
        if CertGetEnhancedKeyUsage(cert, 0, ptr::null_mut(), &mut len) == 0 {
            return None;
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(size_of::<CTL_USAGE>().div_ceil(8))];
        let list = buf.as_mut_ptr().cast::<CTL_USAGE>();
        if CertGetEnhancedKeyUsage(cert, 0, list, &mut len) == 0 || (*list).cUsageIdentifier == 0 {
            return None;
        }
        let all = std::slice::from_raw_parts((*list).rgpszUsageIdentifier, (*list).cUsageIdentifier as usize);
        Some(all.iter().map(|id| std::ffi::CStr::from_ptr(id.cast()).to_bytes().to_vec()).collect())
    }
}

/// Si el certificado se emitió para firmar; uno de servidor web no lo es.
///
/// # Safety
/// `cert` debe ser un certificado abierto.
pub unsafe fn is_for_signing(cert: *const CERT_CONTEXT) -> bool {
    /// Correo, autenticación personal, firma de documentos (IETF, Microsoft y Adobe) y cualquier uso.
    const ACCEPTED: [&[u8]; 6] = [
        b"1.3.6.1.5.5.7.3.4",
        b"1.3.6.1.5.5.7.3.2",
        b"1.3.6.1.5.5.7.3.36",
        b"1.3.6.1.4.1.311.10.3.12",
        b"1.2.840.113583.1.1.5",
        b"2.5.29.37.0",
    ];
    // SAFETY: certificado válido y dato local con su tamaño real.
    unsafe {
        let mut usage = 0u8;
        if CertGetIntendedKeyUsage(X509_ASN_ENCODING, (*cert).pCertInfo, &mut usage, 1) != 0
            && u32::from(usage) & (CERT_DIGITAL_SIGNATURE_KEY_USAGE | CERT_NON_REPUDIATION_KEY_USAGE) == 0
        {
            return false;
        }
        usages(cert).is_none_or(|all| all.iter().any(|id| ACCEPTED.contains(&id.as_slice())))
    }
}

/// Si el mensaje declara MD5, que permite falsificar documentos.
fn uses_weak_digest(message: &[u8]) -> bool {
    const MD5: [u8; 10] = [0x06, 0x08, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x02, 0x05];
    /// Los algoritmos de resumen van al principio del mensaje.
    const HEAD: usize = 96;
    message[..message.len().min(HEAD)].windows(MD5.len()).any(|w| w == MD5)
}

/// Pregunta por Internet a la entidad emisora si anuló el certificado. Puede tardar varios segundos.
pub fn revocation(raw: &RawSignature, file: &[u8]) -> Revocation {
    let Some((_, cert)) = open_signer(raw, file) else { return Revocation::Unavailable };
    let when = timestamp::of(&raw.contents).map(|s| s.time).or_else(|| file_time(&raw.time));
    // SAFETY: certificado recién abierto; los datos de la cadena se leen mientras sigue viva.
    unsafe {
        let flags = CERT_CHAIN_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | CERT_CHAIN_REVOCATION_ACCUMULATIVE_TIMEOUT;
        let result = with_chain(cert, &raw.contents, when.as_ref(), flags, |chain| {
            let status = chain.TrustStatus.dwErrorStatus;
            if status & CERT_TRUST_IS_REVOKED != 0 {
                let revoked = revocation_date(chain);
                let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
                return match (when, revoked) {
                    (Some(signed), Some(revoked)) if ticks(revoked) > ticks(signed) => Revocation::RevokedLater,
                    _ => Revocation::Revoked,
                };
            }
            if status & (CERT_TRUST_REVOCATION_STATUS_UNKNOWN | CERT_TRUST_IS_OFFLINE_REVOCATION) != 0 {
                Revocation::Unavailable
            } else {
                Revocation::Good
            }
        });
        CertFreeCertificateContext(cert);
        result.unwrap_or(Revocation::Unavailable)
    }
}

/// Fecha de anulación más antigua de la cadena.
///
/// # Safety
/// `chain` debe venir de Windows y seguir viva.
unsafe fn revocation_date(chain: &CERT_CHAIN_CONTEXT) -> Option<FILETIME> {
    // SAFETY: Windows garantiza los contadores y sus listas; cada puntero opcional se comprueba.
    unsafe {
        let simple = chain.rgpChain.as_ref()?.as_ref()?;
        std::slice::from_raw_parts(simple.rgpElement, simple.cElement as usize)
            .iter()
            .filter_map(|e| e.as_ref()?.pRevocationInfo.as_ref()?.pCrlInfo.as_ref()?.pCrlEntry.as_ref())
            .map(|entry| entry.RevocationDate)
            .min_by_key(|t| (t.dwHighDateTime, t.dwLowDateTime))
    }
}

/// Firmas de un documento abierto desde `path`, ordenadas por el tramo de archivo que cubren.
pub fn in_document(doc: &Document, path: &Path) -> Vec<RawSignature> {
    let mut found: Vec<RawSignature> = doc.signatures().into_iter().filter(|s| !s.contents.is_empty()).collect();
    if mentions(path).unwrap_or(false)
        && let Ok(file) = std::fs::read(path)
    {
        for s in embedded(&file) {
            if !found.iter().any(|f| f.range == s.range) {
                found.push(s);
            }
        }
    }
    found.sort_by_key(|s| s.range.last().map_or(0, |r| r.0.saturating_add(r.1)));
    found
}

/// Si el archivo menciona una firma. Lo recorre por partes para no cargarlo entero en memoria.
fn mentions(path: &Path) -> std::io::Result<bool> {
    const KEY: &[u8] = b"/ByteRange";
    const PART: usize = 1 << 20;
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0; PART + KEY.len()];
    let mut kept = 0;
    loop {
        let read = file.read(&mut buf[kept..])?;
        if read == 0 {
            return Ok(false);
        }
        let len = kept + read;
        if memchr::memmem::find(&buf[..len], KEY).is_some() {
            return Ok(true);
        }
        // Se conserva el final por si la palabra quedó partida.
        kept = len.min(KEY.len() - 1);
        buf.copy_within(len - kept..len, 0);
    }
}

/// Firmas presentes en los bytes de un archivo, aunque estén en campos que PDFium no recorre.
/// Solo cuentan las que encajan con el propio archivo: las copiadas a otro PDF ya no lo son.
pub fn embedded(file: &[u8]) -> Vec<RawSignature> {
    const KEY: &[u8] = b"/ByteRange";
    memchr::memmem::find_iter(file, KEY)
        .filter_map(|at| {
            let text = file.get(at + KEY.len()..)?;
            let text = &text[..text.len().min(120)];
            let open = text.iter().position(|b| !b.is_ascii_whitespace()).filter(|&i| text[i] == b'[')?;
            let close = text.iter().position(|&b| b == b']')?;
            let numbers = std::str::from_utf8(text.get(open + 1..close)?).ok()?;
            let numbers: Vec<usize> =
                numbers.split_ascii_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?;
            let [0, a, b, tail] = numbers[..] else { return None };
            let gap = file.get(a..b)?;
            if gap.len() < 2 || gap[0] != b'<' || gap[gap.len() - 1] != b'>' || b.checked_add(tail)? > file.len() {
                return None;
            }
            let digit = |c: &u8| char::from(*c).to_digit(16).map(|d| d as u8);
            let digits = gap[1..gap.len() - 1].iter().map(digit).collect::<Option<Vec<u8>>>()?;
            let contents: Vec<u8> = digits.as_chunks::<2>().0.iter().map(|d| d[0] << 4 | d[1]).collect();
            contents.iter().any(|&b| b != 0).then(|| RawSignature {
                contents,
                range: vec![(0, a), (b, tail)],
                reason: String::new(),
                time: String::new(),
            })
        })
        .collect()
}

/// Campos de una fecha de PDF como `D:20261022113408-05'00'`: año a segundo y desfase en minutos.
fn parse_date(date: &str) -> Option<([u32; 6], i64)> {
    let digits = date.strip_prefix("D:").unwrap_or(date);
    let part = |a: usize, b: usize| digits.get(a..b)?.parse::<u32>().ok();
    let fields = [
        part(0, 4)?,
        part(4, 6)?,
        part(6, 8)?,
        part(8, 10).unwrap_or(0),
        part(10, 12).unwrap_or(0),
        part(12, 14).unwrap_or(0),
    ];
    if !(1601..=9999).contains(&fields[0]) || !(1..=12).contains(&fields[1]) || !(1..=31).contains(&fields[2]) {
        return None;
    }
    let sign = match digits.as_bytes().get(14) {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => 0,
    };
    let minutes = i64::from(part(15, 17).unwrap_or(0)) * 60 + i64::from(part(18, 20).unwrap_or(0));
    Some((fields, sign * minutes))
}

fn readable_date(date: &str) -> String {
    parse_date(date).map_or_else(String::new, |([y, m, d, h, min, _], _)| format!("{d:02}/{m:02}/{y} {h:02}:{min:02}"))
}

/// Fecha y hora de este equipo, como `22/10/2026 11:34`.
fn local_date(time: &FILETIME) -> String {
    let (mut utc, mut t) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: estructuras locales; con zona nula se usa la del equipo.
    let ok = unsafe {
        FileTimeToSystemTime(time, &mut utc) != 0 && SystemTimeToTzSpecificLocalTime(ptr::null(), &utc, &mut t) != 0
    };
    if ok {
        format!("{:02}/{:02}/{} {:02}:{:02}", t.wDay, t.wMonth, t.wYear, t.wHour, t.wMinute)
    } else {
        String::new()
    }
}

/// Informe de validación de todas las firmas, como página web. Consulta por Internet la lista oficial y si los
/// certificados fueron anulados.
pub fn report(name: &str, raw: &[RawSignature], file: &[u8]) -> String {
    let escape = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let list = TrustList::current();
    let mut found: Vec<Signature> = raw.iter().map(|r| verify_with(r, file, &list)).collect();
    for (signature, raw) in found.iter_mut().zip(raw).filter(|(s, _)| s.revocation == Revocation::Pending) {
        signature.revocation = revocation(raw, file);
    }
    let verdicts: Vec<Verdict> = found.iter().map(|s| s.verdict().0).collect();
    let summary = if verdicts.contains(&Verdict::Bad) {
        "Alguna firma no es válida."
    } else if found.last().is_some_and(|s| s.extended_later) {
        "Hay cambios posteriores a la última firma, que no ha firmado nadie."
    } else if verdicts.contains(&Verdict::Doubtful) {
        "Las firmas están íntegras, pero no se pudo confirmar algún certificado."
    } else {
        "Todas las firmas son válidas."
    };
    let mut body = String::new();
    for (i, s) in found.iter().enumerate() {
        let (verdict, state) = s.verdict();
        let class = match verdict {
            Verdict::Good => "bien",
            Verdict::Doubtful => "ver",
            Verdict::Bad => "mal",
        };
        let title = tr(&format!("Firma {}", i + 1)).into_owned();
        body.push_str(&format!("<h2>{title}: <span class=\"{class}\">{}</span></h2><table>", tr(state)));
        let yes = |is: bool| tr(if is { "Sí" } else { "No" }).into_owned();
        let revocation = tr(s.revocation_text()).into_owned();
        let rows = [
            ("Firmante", s.signer.clone()),
            ("Emisor", s.issuer.clone()),
            ("Fecha", if s.date.is_empty() { tr("Sin fecha declarada").into_owned() } else { s.date.clone() }),
            ("Origen de la hora", tr(&s.clock_text()).into_owned()),
            ("Motivo", s.reason.clone()),
            ("El contenido firmado no cambió", yes(s.integrity == Integrity::Intact)),
            ("Entidad acreditada por el Indecopi", yes(s.is_accredited)),
            ("Revocación", revocation.split_once(": ").map_or(String::new(), |r| r.1.to_owned())),
            ("Hay contenido añadido después", yes(s.extended_later)),
        ];
        for (label, value) in rows.iter().filter(|r| !r.1.is_empty()) {
            body.push_str(&format!("<tr><th scope=\"row\">{}</th><td>{}</td></tr>", tr(label), escape(value)));
        }
        let [path, holder, issuer, serial, valid] =
            ["Ruta de certificación", "Titular", "Emisor", "Número de serie", "Vigencia"].map(tr);
        body.push_str(&format!(
            "</table><h3>{path}</h3><table><tr><th>{holder}</th><th>{issuer}</th><th>{serial}</th><th>{valid}</th></tr>"
        ));
        for l in &s.path {
            let mark = if l.is_accredited { " ✔ Indecopi" } else { "" };
            let cells =
                [escape(&l.subject) + mark, escape(&l.issuer), l.serial.clone(), format!("{} – {}", l.from, l.to)];
            body.push_str(&format!("<tr>{}</tr>", cells.map(|c| format!("<td>{c}</td>")).concat()));
        }
        body.push_str("</table>");
    }
    let mut summary = tr(summary);
    if list.is_empty() {
        summary.to_mut().push(' ');
        summary.to_mut().push_str(&tr("No se pudo consultar la lista oficial del Indecopi."));
    }
    let [title, note] = [
        "Informe de validación de firmas",
        "Es una comprobación hecha con RustPDF y no reemplaza a un validador oficial.",
    ]
    .map(tr);
    format!(
        "<!DOCTYPE html>\n<html lang=\"{}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title><style>\
         body{{font:16px/1.5 'Segoe UI',sans-serif;max-width:60rem;margin:2rem auto;padding:0 1rem;color:#1b1f27}}\
         table{{border-collapse:collapse;width:100%}}th,td{{text-align:left;vertical-align:top;padding:.45rem;\
         border-bottom:1px solid #8a919e;overflow-wrap:anywhere}}.bien{{color:#17663a}}.mal{{color:#a3141f}}\
         .ver{{color:#7a4b00}}h2{{margin-top:2rem}}</style></head><body><h1>{title}</h1><p>{}<br>{}</p>\
         <p><strong>{summary}</strong></p>{body}<p>{note}</p></body></html>\n",
        i18n::LANGUAGES[i18n::current()].0,
        escape(&tr(&format!("Documento: {name}"))),
        tr(&format!("Fecha de la comprobación: {}", crate::seals::now())),
    )
}

/// Convierte a FILETIME en UTC.
fn file_time(date: &str) -> Option<FILETIME> {
    let ([y, m, d, h, min, s], offset) = parse_date(date)?;
    // Días desde 1601-01-01 con el calendario gregoriano que empieza en marzo.
    let (y, m, d) = (i64::from(y), i64::from(m), i64::from(d));
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1 - 584_694;
    let seconds = ((days * 24 + i64::from(h)) * 60 + i64::from(min) - offset) * 60 + i64::from(s);
    let ticks = u64::try_from(seconds).ok()? * 10_000_000;
    Some(FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Library, TEST_LOCK, test_dll};

    #[test]
    fn converts_dates() {
        assert_eq!(readable_date("D:20261022113408-05'00'"), "22/10/2026 11:34");
        assert_eq!(readable_date("basura"), "");
        // 1970-01-01 en FILETIME es una constante conocida.
        let t = file_time("D:19700101000000Z").expect("fecha válida");
        assert_eq!((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime), 116_444_736_000_000_000);
        assert_eq!(file_time("D:19700101050000+05'00'").map(|t| t.dwLowDateTime), Some(t.dwLowDateTime));
    }

    #[test]
    fn finds_signatures_that_fit_the_file() {
        let build =
            |a: usize| format!("%PDF 1 0 obj<</ByteRange [0 {a:04} 0061 0010]/Contents <30820102>>>endobj\n%%EOF   ");
        let start = build(0).find("<3082").expect("está");
        let file = build(start).replace("0061", &format!("{:04}", start + 10));
        let found = embedded(file.as_bytes());
        assert_eq!(found.len(), 1, "{file}");
        assert_eq!((found[0].contents.as_slice(), found[0].range[0]), (&[0x30, 0x82, 1, 2][..], (0, start)));
        assert!(embedded(format!("x{file}").as_bytes()).is_empty(), "desplazada ya no es una firma");
    }

    /// Usa un documento firmado real, que no se guarda en el repositorio por contener datos personales.
    #[test]
    #[ignore = "necesita docs/DOC CON FIRMA DIGITAL.pdf"]
    fn reads_signed_document() {
        let _guard = TEST_LOCK.lock();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/DOC CON FIRMA DIGITAL.pdf");
        let file = std::fs::read(&path).expect("existe el documento");
        let doc = Library::load(&test_dll()).and_then(|l| l.open(&path, None)).expect("se abre");
        let raw = doc.signatures();
        assert_eq!(raw.len(), 2);
        let found: Vec<_> = raw.iter().map(|r| verify(r, &file)).collect();
        println!("{found:#?}");
        assert!(found.iter().all(|s| s.integrity == Integrity::Intact && s.issuer.contains("RENIEC")));
        assert_eq!(found.iter().map(|s| s.extended_later).collect::<Vec<_>>(), [true, false]);
        let mut ranges: Vec<_> = embedded(&file).into_iter().map(|s| s.range).collect();
        ranges.sort();
        assert_eq!(ranges.len(), 2, "se encuentran también en los bytes");
        // Con Internet, la lista oficial reconoce a la entidad.
        let list = TrustList::current();
        if !list.is_empty() {
            let seen = verify_with(&raw[0], &file, &list);
            assert!(seen.is_accredited && seen.path.iter().any(|l| l.is_accredited), "{:?}", seen.path);
            let page = report("a<b>.pdf", &raw, &file);
            assert!(page.contains("a&lt;b&gt;.pdf") && page.contains("✔ Indecopi"));
            if let Some(folder) = std::env::var_os("RUSTPDF_INFORME") {
                std::fs::write(folder, page).expect("se escribe");
            }
        }
        // Con Internet debe dar una respuesta; sin conexión, decir que no se pudo consultar.
        let revocation: Vec<_> = raw.iter().map(|r| revocation(r, &file)).collect();
        println!("{revocation:?}");
        assert!(revocation.iter().all(|r| !matches!(r, Revocation::Pending | Revocation::Skipped)));
        // Un solo byte cambiado debe detectarse.
        let mut altered = file.clone();
        altered[2000] ^= 1;
        assert!(raw.iter().all(|r| verify(r, &altered).integrity == Integrity::Broken));
    }
}
