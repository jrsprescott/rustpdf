//! Sello de tiempo de una firma (RFC 3161): un servicio certifica a qué hora existía.
//!
//! Al servicio solo se le envía la huella de la firma, nunca el documento.

use std::ffi::{CStr, c_void};
use std::path::PathBuf;
use std::{env, fs, ptr, slice};

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Security::Cryptography::{
    CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR, CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR_PARA, CMSG_ENCODED_MESSAGE,
    CMSG_ENCRYPTED_DIGEST, CMSG_SIGNER_UNAUTH_ATTR_PARAM, CRYPT_ATTRIBUTES, CRYPT_INTEGER_BLOB,
    CRYPT_TIMESTAMP_CONTEXT, CertCloseStore, CryptMemFree, CryptMsgClose, CryptMsgControl, CryptMsgGetParam,
    CryptMsgOpenToDecode, CryptMsgUpdate, CryptVerifyTimeStampSignature, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};

use crate::crypt::{random, sha256};
use crate::download;
use crate::sign::Certificate;
use crate::stamps::seal_for_user;

/// Servicio gratuito que se propone. Su certificado lo reconoce Windows, pero no está acreditado por el Indecopi.
pub const FREE: &str = "http://timestamp.digicert.com";

/// Servicio de sellos de tiempo.
#[derive(Clone, PartialEq, Eq)]
pub struct Service {
    pub url: String,
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for Service {
    /// Sin la contraseña, que podría acabar en el registro de errores.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service").field("url", &self.url).finish_non_exhaustive()
    }
}

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("APPDATA")?).join("RustPDF").join("sello.dat"))
}

impl Service {
    /// El que se eligió para firmar, si hay uno.
    pub fn saved() -> Option<Self> {
        Self::parse(&String::from_utf8(seal_for_user(&fs::read(file()?).ok()?, true)?).ok()?)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.split('\n').map(str::to_owned);
        let service = Self { url: lines.next()?, user: lines.next()?, password: lines.next()? };
        (!service.url.is_empty()).then_some(service)
    }

    /// Guarda el servicio, cifrado para el usuario de Windows, o deja de usarlo.
    ///
    /// # Errors
    ///
    /// Si no se puede escribir.
    pub fn save(service: Option<&Self>) -> Result<(), String> {
        const FAILED: &str = "No se pudo guardar el servicio de sellos de tiempo.";
        let file = file().ok_or(FAILED)?;
        let Some(Self { url, user, password }) = service else {
            return if file.exists() { fs::remove_file(file).map_err(|_| FAILED.into()) } else { Ok(()) };
        };
        let data = seal_for_user(format!("{url}\n{user}\n{password}").as_bytes(), false).ok_or(FAILED)?;
        file.parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&file, data))
            .map_err(|_| FAILED.into())
    }

    /// Qué impide usarlo, si algo.
    pub fn problem(&self) -> Option<&'static str> {
        let is_secure = self.url.starts_with("https://");
        if !is_secure && !self.url.starts_with("http://") || self.url.contains(char::is_whitespace) {
            Some("La dirección debe empezar por https:// o http://")
        } else if !is_secure && !(self.user.is_empty() && self.password.is_empty()) {
            Some("Con usuario y contraseña la dirección debe ser https://, para que no viajen a la vista.")
        } else {
            None
        }
    }
}

/// Elemento DER con su etiqueta y longitud.
fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 128 {
        out.push(len as u8);
    } else {
        let bytes: Vec<u8> = len.to_be_bytes().into_iter().skip_while(|&b| b == 0).collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend(bytes);
    }
    out.extend(content);
    out
}

/// Lee un elemento DER: etiqueta, contenido y lo que sigue.
fn read_der(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = data.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 128 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & 127);
        if !(1..=4).contains(&count) {
            return None;
        }
        let (bytes, rest) = rest.split_at_checked(count)?;
        (bytes.iter().fold(0, |n, &b| n << 8 | usize::from(b)), rest)
    };
    let (content, rest) = rest.split_at_checked(len)?;
    Some((tag, content, rest))
}

/// Mensaje firmado, abierto por Windows.
struct Message(*mut c_void);

impl Drop for Message {
    fn drop(&mut self) {
        // SAFETY: mensaje propio, que se cierra una vez.
        unsafe { CryptMsgClose(self.0) };
    }
}

impl Message {
    fn open(data: &[u8]) -> Option<Self> {
        let len = u32::try_from(data.len()).ok()?;
        // SAFETY: los datos se leen con su tamaño real; el mensaje se cierra al salir.
        unsafe {
            let message =
                CryptMsgOpenToDecode(X509_ASN_ENCODING | PKCS_7_ASN_ENCODING, 0, 0, 0, ptr::null(), ptr::null());
            if message.is_null() {
                return None;
            }
            let message = Self(message);
            (CryptMsgUpdate(message.0, data.as_ptr(), len, 1) != 0).then_some(message)
        }
    }

    /// Dato del mensaje, alineado para las estructuras de Windows.
    fn param(&self, kind: u32) -> Option<(Vec<u64>, usize)> {
        let mut len = 0;
        // SAFETY: la primera llamada informa el tamaño y la segunda recibe un búfer que lo cubre.
        unsafe {
            if CryptMsgGetParam(self.0, kind, 0, ptr::null_mut(), &mut len) == 0 {
                return None;
            }
            let mut out = vec![0u64; (len as usize).div_ceil(8)];
            (CryptMsgGetParam(self.0, kind, 0, out.as_mut_ptr().cast(), &mut len) != 0).then_some((out, len as usize))
        }
    }

    fn bytes(&self, kind: u32) -> Option<Vec<u8>> {
        let (data, len) = self.param(kind)?;
        Some(data.iter().flat_map(|n| n.to_ne_bytes()).take(len).collect())
    }
}

/// Lo que dice un sello que corresponde a la firma.
pub struct Stamp {
    pub time: FILETIME,
    /// Certificado del servicio que selló.
    pub signer: Certificate,
    /// El propio sello, con los certificados que lo acompañan.
    pub token: Vec<u8>,
    nonce: Vec<u8>,
}

/// Comprueba que un sello es de `data` y no se ha alterado. No dice si el servicio es de confianza.
fn check(token: &[u8], data: &[u8]) -> Option<Stamp> {
    let mut context: *mut CRYPT_TIMESTAMP_CONTEXT = ptr::null_mut();
    let (mut signer, mut store) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: datos vivos con su tamaño real; lo que Windows devuelve se copia y se libera una vez.
    unsafe {
        let ok = CryptVerifyTimeStampSignature(
            token.as_ptr(),
            u32::try_from(token.len()).ok()?,
            data.as_ptr(),
            u32::try_from(data.len()).ok()?,
            ptr::null_mut(),
            &mut context,
            &mut signer,
            &mut store,
        ) != 0;
        let signer = Certificate::own(signer);
        let info = context.as_ref().filter(|_| ok).and_then(|c| c.pTimeStamp.as_ref()).map(|i| {
            let nonce = match i.Nonce.cbData {
                0 => Vec::new(),
                n => slice::from_raw_parts(i.Nonce.pbData, n as usize).to_vec(),
            };
            (i.ftTime, nonce)
        });
        if !context.is_null() {
            CryptMemFree(context.cast());
        }
        if !store.is_null() {
            CertCloseStore(store, 0);
        }
        let ((time, nonce), signer) = info.zip(signer)?;
        Some(Stamp { time, signer, token: token.to_vec(), nonce })
    }
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in data.chunks(3) {
        let n = part.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - part.len()));
        for i in 0..4 {
            let letter = char::from(TABLE[(n >> (18 - 6 * i) & 63) as usize]);
            out.push(if i <= part.len() { letter } else { '=' });
        }
    }
    out
}

/// Añade un sello de tiempo a un mensaje firmado.
///
/// # Errors
///
/// Si el servicio no responde o su sello no corresponde a esta firma.
pub fn add(signed: &[u8], service: &Service) -> Result<Vec<u8>, String> {
    const MAX: usize = 1 << 20;
    const BAD: &str = "El servicio de sellos de tiempo dio una respuesta que no es válida.";
    const UNREADABLE: &str = "La firma no se pudo leer.";
    let message = Message::open(signed).ok_or(UNREADABLE)?;
    let signature = message.bytes(CMSG_ENCRYPTED_DIGEST).ok_or(UNREADABLE)?;
    let mut nonce = random::<8>()?;
    // Positivo y sin ceros al principio.
    nonce[0] = nonce[0] & 0x7F | 0x40;
    let sha = [0x30, 13, 6, 9, 0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1, 5, 0];
    let imprint = der(0x30, &[&sha[..], &der(4, &sha256(&signature)?)].concat());
    let query = der(0x30, &[&[2, 1, 1][..], &imprint, &der(2, &nonce), &[1, 1, 0xFF]].concat());
    let mut headers = String::from("Content-Type: application/timestamp-query\r\n");
    if !service.user.is_empty() {
        let login = base64(format!("{}:{}", service.user, service.password).as_bytes());
        headers.push_str(&format!("Authorization: Basic {login}\r\n"));
    }
    let answer = download::send(&service.url, &headers, &query, MAX).map_err(|e| match e {
        download::Failure::Status(401 | 403) => {
            "El servicio de sellos de tiempo no aceptó el usuario o la contraseña.".to_owned()
        }
        download::Failure::Status(code) => format!("El servicio de sellos de tiempo respondió con el error {code}."),
        download::Failure::Connection => "No se pudo conectar con el servicio de sellos de tiempo.".to_owned(),
        download::Failure::Stopped(e) => e,
    })?;
    let token = read_der(&answer).filter(|a| a.0 == 0x30).and_then(|(_, body, _)| {
        let (_, status, token) = read_der(body)?;
        let (_, code, _) = read_der(status)?;
        (matches!(code, [0 | 1]) && !token.is_empty()).then_some(token)
    });
    let token = token.ok_or("El servicio de sellos de tiempo rechazó la petición.")?;
    let mut answered = check(token, &signature).ok_or(BAD)?.nonce;
    answered.reverse();
    if answered.strip_prefix(&[0]).unwrap_or(&answered) != nonce {
        return Err(BAD.into());
    }
    let oid = [6, 11, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 9, 16, 2, 14];
    let mut attribute = der(0x30, &[&oid[..], &der(0x31, token)].concat());
    let para = CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR_PARA {
        cbSize: size_of::<CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR_PARA>() as u32,
        dwSignerIndex: 0,
        blob: CRYPT_INTEGER_BLOB { cbData: attribute.len() as u32, pbData: attribute.as_mut_ptr() },
    };
    // SAFETY: mensaje abierto y atributo vivo durante la llamada.
    let ok = unsafe { CryptMsgControl(message.0, 0, CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR, (&raw const para).cast()) } != 0;
    ok.then(|| message.bytes(CMSG_ENCODED_MESSAGE)).flatten().ok_or("No se pudo añadir el sello de tiempo.".into())
}

/// Sello que lleva una firma, si tiene uno que le corresponde.
pub fn of(signed: &[u8]) -> Option<Stamp> {
    const OID: &[u8] = b"1.2.840.113549.1.9.16.2.14";
    let message = Message::open(signed)?;
    let signature = message.bytes(CMSG_ENCRYPTED_DIGEST)?;
    let (data, _) = message.param(CMSG_SIGNER_UNAUTH_ATTR_PARAM)?;
    // SAFETY: Windows llenó el búfer, alineado, con esta estructura; sus punteros apuntan dentro de él.
    let token = unsafe {
        let list = &*data.as_ptr().cast::<CRYPT_ATTRIBUTES>();
        slice::from_raw_parts(list.rgAttr, list.cAttr as usize)
            .iter()
            .find(|a| a.cValue > 0 && CStr::from_ptr(a.pszObjId.cast()).to_bytes() == OID)
            .map(|a| slice::from_raw_parts((*a.rgValue).pbData, (*a.rgValue).cbData as usize))?
    };
    check(token, &signature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_der() {
        for len in [0, 5, 127, 128, 300, 70_000] {
            let content = vec![7u8; len];
            let mut data = der(4, &content);
            data.push(9);
            assert_eq!(read_der(&data), Some((4, &content[..], &[9][..])), "{len}");
        }
        assert_eq!(read_der(&[0x30, 0x85, 1, 1, 1, 1, 1]), None);
        assert_eq!(read_der(&[4, 5, 1]), None);
        assert_eq!((base64(b"a").as_str(), base64(b"ab").as_str(), base64(b"abc").as_str()), ("YQ==", "YWI=", "YWJj"));
    }

    #[test]
    fn a_password_never_travels_in_the_clear() {
        let service = |url: &str, user: &str| Service { url: url.into(), user: user.into(), password: String::new() };
        assert_eq!(service(FREE, "").problem(), None);
        assert_eq!(service("https://tsa.example.pe/ts", "yo").problem(), None);
        assert!(service("http://tsa.example.pe/ts", "yo").problem().is_some());
        assert!(service("tsa.example.pe", "").problem().is_some());
        let secret = Service { password: "secreto".into(), ..service(FREE, "yo") };
        assert!(!format!("{secret:?}").contains("secreto"));
        assert_eq!(Service::parse(&format!("{FREE}\nyo\nsecreto")), Some(secret));
    }
}
