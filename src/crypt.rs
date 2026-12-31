//! Contraseña de apertura con el cifrado AES-256 de PDF 2.0. La criptografía es la de Windows (CNG).

use std::ptr;

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_AES_CBC_ALG_HANDLE, BCRYPT_AES_ECB_ALG_HANDLE, BCRYPT_ALG_HANDLE, BCRYPT_ECCPUBLIC_BLOB,
    BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_HASH_HANDLE, BCRYPT_KEY_HANDLE,
    BCRYPT_SHA256_ALG_HANDLE, BCRYPT_SHA384_ALG_HANDLE, BCRYPT_SHA512_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    BCryptCreateHash, BCryptDestroyHash, BCryptDestroyKey, BCryptEncrypt, BCryptFinishHash, BCryptGenRandom,
    BCryptGenerateSymmetricKey, BCryptHash, BCryptHashData, BCryptImportKeyPair, BCryptVerifySignature,
};

const BLOCK: usize = 16;
/// Límite de la norma, en bytes UTF-8.
pub const MAX_PASSWORD: usize = 127;

type Bytes<const N: usize> = [u8; N];

/// Lo que se permite a quien abre un documento sin la contraseña de permisos, en los bits de la entrada `/P`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rights(i32);

impl Rights {
    pub const ALL: Self = Self(-4);
    /// Imprimir, en borrador y con toda la calidad.
    const PRINT: i32 = 1 << 2 | 1 << 11;
    const COPY: i32 = 1 << 4;
    /// Bits que la norma reserva y no dicen nada.
    const RESERVED: i32 = 0b11;

    pub fn new(print: bool, copy: bool) -> Self {
        let mut bits = Self::ALL.0;
        if !print {
            bits &= !Self::PRINT;
        }
        if !copy {
            bits &= !Self::COPY;
        }
        Self(bits)
    }

    /// Los de un documento, tal como los informa PDFium.
    pub fn from_bits(bits: u32) -> Self {
        Self(bits.cast_signed() & !Self::RESERVED)
    }

    pub fn can_print(self) -> bool {
        self.0 & (1 << 2) != 0
    }

    pub fn can_copy(self) -> bool {
        self.0 & Self::COPY != 0
    }
}

/// Protección de un documento.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    /// Contraseña para abrirlo. Vacía si se abre sin preguntar.
    pub open: String,
    /// Contraseña que levanta las restricciones.
    pub owner: String,
    pub rights: Rights,
}

impl Lock {
    /// Una sola contraseña, sin restricciones.
    #[cfg(test)]
    pub fn simple(password: &str) -> Self {
        Self { open: password.to_owned(), owner: password.to_owned(), rights: Rights::ALL }
    }
}

fn broken() -> String {
    "La estructura del documento no permite ponerle contraseña.".to_owned()
}

fn check(status: i32) -> Result<(), String> {
    if status >= 0 { Ok(()) } else { Err(format!("Falló el cifrado de Windows (0x{status:08X}).")) }
}

pub fn random<const N: usize>() -> Result<Bytes<N>, String> {
    let mut out = [0; N];
    // SAFETY: búfer local con su tamaño real.
    check(unsafe { BCryptGenRandom(ptr::null_mut(), out.as_mut_ptr(), N as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) })?;
    Ok(out)
}

fn digest(algorithm: BCRYPT_ALG_HANDLE, size: usize, data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = vec![0; size];
    let len = u32::try_from(data.len()).map_err(|_| broken())?;
    // SAFETY: algoritmo predefinido de Windows 10 y búferes con su tamaño real; solo se lee `data`.
    check(unsafe { BCryptHash(algorithm, ptr::null(), 0, data.as_ptr(), len, out.as_mut_ptr(), size as u32) })?;
    Ok(out)
}

/// Si `signature` (R y S) firma `data` con la clave pública `key` (X e Y), en la curva P-256 y con SHA-256.
pub fn is_signed(data: &[u8], signature: &Bytes<64>, key: &Bytes<64>) -> bool {
    let Ok(hash) = digest(BCRYPT_SHA256_ALG_HANDLE, 32, data) else { return false };
    let mut blob = Vec::with_capacity(72);
    blob.extend(BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend(32u32.to_le_bytes());
    blob.extend(key);
    let mut handle = ptr::null_mut();
    // SAFETY: algoritmo predefinido de Windows 10; `blob` tiene la cabecera y el tamaño de una clave P-256.
    let imported = unsafe {
        BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            ptr::null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut handle,
            blob.as_ptr(),
            blob.len() as u32,
            0,
        )
    };
    if imported < 0 {
        return false;
    }
    let key = Key(handle);
    // SAFETY: clave recién creada y búferes con su tamaño real; solo se leen.
    unsafe { BCryptVerifySignature(key.0, ptr::null(), hash.as_ptr(), 32, signature.as_ptr(), 64, 0) == 0 }
}

/// Huella SHA-256 de unos datos.
pub fn sha256(data: &[u8]) -> Result<Bytes<32>, String> {
    digest(BCRYPT_SHA256_ALG_HANDLE, 32, data)?.try_into().map_err(|_| broken())
}

/// Texto al azar en hexadecimal, de 64 cifras.
pub fn random_token() -> Result<String, String> {
    Ok(random::<32>()?.iter().map(|b| format!("{b:02x}")).collect())
}

/// Huella SHA-256 de datos que llegan por partes.
pub struct Sha256(BCRYPT_HASH_HANDLE);

impl Sha256 {
    pub fn new() -> Result<Self, String> {
        let mut hash = ptr::null_mut();
        // SAFETY: algoritmo predefinido; con objeto nulo Windows reserva la memoria.
        check(unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, ptr::null_mut(), 0, ptr::null(), 0, 0) })?;
        Ok(Self(hash))
    }

    pub fn update(&mut self, data: &[u8]) -> Result<(), String> {
        data.chunks(1 << 30).try_for_each(|part| {
            // SAFETY: solo se lee `part`, con su tamaño real.
            check(unsafe { BCryptHashData(self.0, part.as_ptr(), part.len() as u32, 0) })
        })
    }

    /// Huella en hexadecimal.
    pub fn finish(self) -> Result<String, String> {
        let mut out = [0u8; 32];
        // SAFETY: búfer local con su tamaño real.
        check(unsafe { BCryptFinishHash(self.0, out.as_mut_ptr(), out.len() as u32, 0) })?;
        Ok(out.iter().map(|b| format!("{b:02x}")).collect())
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        // SAFETY: huella creada por este tipo.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

struct Key(BCRYPT_KEY_HANDLE);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: clave creada por este tipo.
        unsafe { BCryptDestroyKey(self.0) };
    }
}

impl Key {
    fn new(algorithm: BCRYPT_ALG_HANDLE, secret: &[u8]) -> Result<Self, String> {
        let mut key = ptr::null_mut();
        // SAFETY: con objeto nulo Windows reserva la memoria de la clave; solo se lee `secret`.
        check(unsafe {
            BCryptGenerateSymmetricKey(algorithm, &mut key, ptr::null_mut(), 0, secret.as_ptr(), secret.len() as u32, 0)
        })?;
        Ok(Self(key))
    }

    /// Cifra bloques completos. Sin vector inicial se usa el modo ECB de la clave.
    fn encrypt(&self, iv: Option<Bytes<BLOCK>>, data: &[u8]) -> Result<Vec<u8>, String> {
        debug_assert!(data.len().is_multiple_of(BLOCK), "faltan bytes de relleno");
        let mut out = vec![0; data.len()];
        let len = u32::try_from(data.len()).map_err(|_| broken())?;
        let mut iv = iv;
        let (iv_ptr, iv_len) = iv.as_mut().map_or((ptr::null_mut(), 0), |v| (v.as_mut_ptr(), BLOCK as u32));
        let mut written = 0;
        // SAFETY: entrada y salida miden `len`; el vector es una copia local que Windows puede modificar.
        check(unsafe {
            BCryptEncrypt(
                self.0,
                data.as_ptr(),
                len,
                ptr::null(),
                iv_ptr,
                iv_len,
                out.as_mut_ptr(),
                len,
                &mut written,
                0,
            )
        })?;
        Ok(out)
    }

    /// Cifra una cadena o un flujo: vector aleatorio, datos y relleno.
    fn seal(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        let iv = random::<BLOCK>()?;
        let pad = BLOCK - data.len() % BLOCK;
        let mut padded = Vec::with_capacity(data.len() + pad);
        padded.extend_from_slice(data);
        padded.resize(data.len() + pad, pad as u8);
        let mut out = iv.to_vec();
        out.extend(self.encrypt(Some(iv), &padded)?);
        Ok(out)
    }
}

/// Resumen reforzado de la contraseña: algoritmo 2.B de ISO 32000-2.
fn stretch(password: &[u8], salt: &[u8], user: &[u8]) -> Result<Vec<u8>, String> {
    let mut k = digest(BCRYPT_SHA256_ALG_HANDLE, 32, &[password, salt, user].concat())?;
    let mut round = 0;
    loop {
        round += 1;
        let block = [password, &k, user].concat().repeat(64);
        let iv = k[16..32].try_into().map_err(|_| broken())?;
        let e = Key::new(BCRYPT_AES_CBC_ALG_HANDLE, &k[..16])?.encrypt(Some(iv), &block)?;
        k = match e[..16].iter().map(|&b| u32::from(b)).sum::<u32>() % 3 {
            0 => digest(BCRYPT_SHA256_ALG_HANDLE, 32, &e)?,
            1 => digest(BCRYPT_SHA384_ALG_HANDLE, 48, &e)?,
            _ => digest(BCRYPT_SHA512_ALG_HANDLE, 64, &e)?,
        };
        if round >= 64 && e.last().is_some_and(|&b| i32::from(b) <= round - 32) {
            k.truncate(32);
            return Ok(k);
        }
    }
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02X}")).collect()
}

/// Clave del archivo y diccionario `/Encrypt` correspondiente.
fn lock(how: &Lock) -> Result<(Key, String), String> {
    let secret = random::<32>()?;
    // Comprobación y clave envuelta, para el usuario y para el propietario.
    let entry = |password: &[u8], user: &[u8]| -> Result<(Vec<u8>, Vec<u8>), String> {
        let (check_salt, key_salt) = (random::<8>()?, random::<8>()?);
        let mut value = stretch(password, &check_salt, user)?;
        value.extend(check_salt);
        value.extend(key_salt);
        let wrap = Key::new(BCRYPT_AES_CBC_ALG_HANDLE, &stretch(password, &key_salt, user)?)?;
        Ok((value, wrap.encrypt(Some([0; BLOCK]), &secret)?))
    };
    let (u, ue) = entry(how.open.as_bytes(), &[])?;
    let (o, oe) = entry(how.owner.as_bytes(), &u)?;
    let permissions = how.rights.0;
    let mut perms = [0xFF; BLOCK];
    perms[..4].copy_from_slice(&permissions.to_le_bytes());
    perms[8..12].copy_from_slice(b"Tadb");
    perms[12..].copy_from_slice(&random::<4>()?);
    let perms = Key::new(BCRYPT_AES_ECB_ALG_HANDLE, &secret)?.encrypt(None, &perms)?;
    let dictionary = format!(
        "<</Filter/Standard/V 5/R 6/Length 256/P {permissions}/U<{}>/UE<{}>/O<{}>/OE<{}>/Perms<{}>\
         /CF<</StdCF<</CFM/AESV3/AuthEvent/DocOpen/Length 32>>>>/StmF/StdCF/StrF/StdCF>>",
        hex(&u),
        hex(&ue),
        hex(&o),
        hex(&oe),
        hex(&perms)
    );
    Ok((Key::new(BCRYPT_AES_CBC_ALG_HANDLE, &secret)?, dictionary))
}

fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

/// Los nombres y números terminan en un espacio o en un delimitador.
fn is_delimiter(b: u8) -> bool {
    is_space(b) || b"()<>[]{}/%".contains(&b)
}

struct Reader<'pdf> {
    data: &'pdf [u8],
    at: usize,
}

/// Lo que interesa del diccionario principal de un objeto.
#[derive(Default)]
struct Head {
    length: Option<usize>,
    is_xref: bool,
    is_stream: bool,
}

impl<'pdf> Reader<'pdf> {
    fn rest(&self) -> &'pdf [u8] {
        self.data.get(self.at..).unwrap_or_default()
    }

    fn skip_space(&mut self) {
        while let Some(&b) = self.rest().first() {
            if b == b'%' {
                self.at += self.rest().iter().take_while(|b| !matches!(b, 10 | 13)).count();
            } else if is_space(b) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn take(&mut self, word: &[u8]) -> bool {
        self.skip_space();
        let found = self.rest().starts_with(word);
        if found {
            self.at += word.len();
        }
        found
    }

    fn number(&mut self) -> Option<usize> {
        self.skip_space();
        let digits = self.rest().iter().take_while(|b| b.is_ascii_digit()).count();
        let value = std::str::from_utf8(self.rest().get(..digits)?).ok()?.parse().ok()?;
        self.at += digits;
        Some(value)
    }

    /// Cadena entre paréntesis, ya interpretada.
    fn literal(&mut self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut depth = 0;
        loop {
            let b = *self.rest().first().ok_or_else(broken)?;
            self.at += 1;
            match b {
                b'(' => {
                    depth += 1;
                    if depth > 1 {
                        out.push(b);
                    }
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(b);
                }
                b'\r' => {
                    // Un salto dentro de la cadena vale por un solo \n.
                    out.push(b'\n');
                    self.at += usize::from(self.rest().first() == Some(&b'\n'));
                }
                b'\\' => {
                    let c = *self.rest().first().ok_or_else(broken)?;
                    self.at += 1;
                    match c {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\n' => {}
                        b'\r' => self.at += usize::from(self.rest().first() == Some(&b'\n')),
                        b'0'..=b'7' => {
                            let mut v = u32::from(c - b'0');
                            for _ in 0..2 {
                                match self.rest().first() {
                                    Some(d @ b'0'..=b'7') => v = v * 8 + u32::from(d - b'0'),
                                    _ => break,
                                }
                                self.at += 1;
                            }
                            out.push(v as u8);
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
    }

    /// Cadena hexadecimal entre `<` y `>`.
    fn hexadecimal(&mut self) -> Result<Vec<u8>, String> {
        let body = &self.rest()[1..];
        let end = body.iter().position(|&b| b == b'>').ok_or_else(broken)?;
        self.at += end + 2;
        let mut digits: Vec<u8> = Vec::with_capacity(end + 1);
        for &b in body[..end].iter().filter(|b| !is_space(**b)) {
            digits.push(char::from(b).to_digit(16).ok_or_else(broken)? as u8);
        }
        if digits.len() % 2 == 1 {
            digits.push(0);
        }
        Ok(digits.as_chunks::<2>().0.iter().map(|d| d[0] << 4 | d[1]).collect())
    }

    /// Copia el valor de un objeto cifrando sus cadenas. Se detiene tras `stream` o `endobj`.
    /// `/Length` se aparta porque el cifrado cambia el tamaño.
    fn value(&mut self, key: Option<&Key>, out: &mut Vec<u8>) -> Result<Head, String> {
        let mut head = Head::default();
        let mut depth = 0;
        loop {
            let rest = self.rest();
            let b = *rest.first().ok_or_else(broken)?;
            match b {
                b'(' | b'<' if !rest.starts_with(b"<<") => {
                    let text = if b == b'(' { self.literal()? } else { self.hexadecimal()? };
                    let text = key.map_or(Ok(text.clone()), |k| k.seal(&text))?;
                    out.extend(format!("<{}>", hex(&text)).bytes());
                }
                b'<' => {
                    depth += 1;
                    out.extend(b"<<");
                    self.at += 2;
                }
                b'>' if rest.starts_with(b">>") => {
                    depth -= 1;
                    out.extend(b">>");
                    self.at += 2;
                }
                b'%' => self.skip_space(),
                b'/' => {
                    let len = 1 + rest[1..].iter().take_while(|b| !is_delimiter(**b)).count();
                    let name = &rest[..len];
                    self.at += len;
                    if depth == 1 && name == b"/Length" {
                        head.length = Some(self.length()?);
                    } else {
                        out.extend(name);
                        head.is_xref |= depth == 1 && name == b"/XRef";
                    }
                }
                _ if depth == 0 && rest.starts_with(b"endobj") => {
                    self.at += 6;
                    return Ok(head);
                }
                _ if depth == 0 && rest.starts_with(b"stream") => {
                    self.at += 6;
                    head.is_stream = true;
                    return Ok(head);
                }
                _ => {
                    out.push(b);
                    self.at += 1;
                }
            }
        }
    }

    /// Valor de `/Length`, directo o en otro objeto.
    fn length(&mut self) -> Result<usize, String> {
        let value = self.number().ok_or_else(broken)?;
        let after = self.at;
        if let Some(generation) = self.number()
            && self.take(b"R")
        {
            let header = format!("\n{value} {generation} obj");
            let at = self.data.windows(header.len()).position(|w| w == header.as_bytes()).ok_or_else(broken)?;
            return Reader { data: self.data, at: at + header.len() }.number().ok_or_else(broken);
        }
        self.at = after;
        Ok(value)
    }
}

/// Protege un PDF sin cifrar recién escrito por PDFium. Quien llama debe comprobar que el
/// resultado se abre antes de usarlo.
pub fn protect(pdf: &[u8], how: &Lock) -> Result<Vec<u8>, String> {
    if how.owner.is_empty() || how.owner.len().max(how.open.len()) > MAX_PASSWORD {
        return Err("La contraseña debe tener entre 1 y 127 caracteres.".into());
    }
    let (key, dictionary) = lock(how)?;
    let mut reader = Reader { data: pdf, at: 0 };
    let mut out = b"%PDF-2.0\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets: Vec<(usize, usize, usize)> = Vec::new();
    let mut trailer = Vec::new();
    loop {
        reader.skip_space();
        let header = (reader.number(), reader.number(), reader.take(b"obj"));
        let (Some(number), Some(generation), true) = header else {
            break;
        };
        let mut body = Vec::new();
        let begin = reader.at;
        let head = reader.value(Some(&key), &mut body)?;
        let mut stream = None;
        if head.is_stream {
            // Tras `stream` va \r\n o \n.
            reader.at += usize::from(reader.rest().first() == Some(&b'\r'));
            reader.at += usize::from(reader.rest().first() == Some(&b'\n'));
            let length = head.length.ok_or_else(broken)?;
            let data = reader.rest().get(..length).ok_or_else(broken)?;
            reader.at += length;
            if !reader.take(b"endstream") || !reader.take(b"endobj") {
                return Err(broken());
            }
            stream = Some(data);
        }
        if head.is_xref {
            // La tabla de referencias se vuelve a escribir; este diccionario hace de pie del archivo.
            trailer.clear();
            Reader { data: pdf, at: begin }.value(None, &mut trailer)?;
            continue;
        }
        offsets.push((number, generation, out.len()));
        out.extend(format!("{number} {generation} obj\n").bytes());
        match (stream, head.length) {
            (Some(data), _) => {
                let sealed = key.seal(data)?;
                let end = body.iter().rposition(|&b| b == b'>').and_then(|e| e.checked_sub(1)).ok_or_else(broken)?;
                out.extend(&body[..end]);
                out.extend(format!("/Length {}>>\nstream\n", sealed.len()).bytes());
                out.extend(sealed);
                out.extend(b"\nendstream");
            }
            // Un diccionario corriente también puede tener una clave con ese nombre.
            (None, Some(length)) => {
                let end = body.iter().rposition(|&b| b == b'>').and_then(|e| e.checked_sub(1)).ok_or_else(broken)?;
                out.extend(&body[..end]);
                out.extend(format!("/Length {length}>>").bytes());
            }
            (None, None) => out.extend(&body),
        }
        out.extend(b"\nendobj\n");
    }
    if let Some(at) = pdf.windows(7).rposition(|w| w == b"trailer") {
        let end = pdf[at..].windows(9).position(|w| w == b"startxref").ok_or_else(broken)?;
        trailer.clear();
        let mut copy = pdf[at + 7..at + end].to_vec();
        copy.extend(b" endobj");
        Reader { data: &copy, at: 0 }.value(None, &mut trailer)?;
    }
    let reference = |name: &str| -> Option<String> {
        let at = trailer.windows(name.len()).position(|w| w == name.as_bytes())? + name.len();
        let mut r = Reader { data: &trailer, at };
        let (number, generation) = (r.number()?, r.number()?);
        r.take(b"R").then(|| format!("{name} {number} {generation} R"))
    };
    let root = reference("/Root").ok_or_else(broken)?;
    let info = reference("/Info").unwrap_or_default();
    let size = offsets.iter().map(|o| o.0).max().ok_or_else(broken)? + 1;
    // El diccionario de cifrado va en el pie: es lo único que no se cifra.
    let id = hex(&random::<16>()?);
    let start = out.len();
    offsets.sort_unstable();
    out.extend(b"xref\n0 1\n0000000000 65535 f \n");
    for (number, generation, at) in offsets {
        out.extend(format!("{number} 1\n{at:010} {generation:05} n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<</Size {size}{root}{info}/ID[<{id}><{id}>]/Encrypt {dictionary}>>\nstartxref\n{start}\n%%EOF\n"
        )
        .bytes(),
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::pdfium::{Library, PdfError, TEST_LOCK, test_dll};

    #[test]
    fn reads_strings() {
        let read = |s: &[u8]| Reader { data: s, at: 0 }.literal().expect("cadena válida");
        assert_eq!(
            read(
                br"(a\(b\)(c)\101\7x\
)"
            ),
            b"a(b)(c)A\x07x"
        );
        assert_eq!(Reader { data: b"<48 6F6>", at: 0 }.hexadecimal().expect("válida"), b"Ho`");
        assert!(Reader { data: b"(sin fin", at: 0 }.literal().is_err());
    }

    #[test]
    fn protects_and_opens_again() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let doc = library.open(&fixture, None).expect("el PDF es válido");
        let plain = doc.to_bytes().expect("se guarda");
        let password = "clave ñ-2026 €";
        let locked = protect(&plain, &Lock::simple(password)).expect("se protege");
        for wrong in [None, Some(""), Some("otra")] {
            assert_eq!(library.open_bytes(locked.clone(), wrong).err(), Some(PdfError::Password), "{wrong:?}");
        }
        let open = library.open_bytes(locked.clone(), Some(password)).expect("se abre con la clave");
        for page in 0..3 {
            let text = |d: &crate::pdfium::Document| d.text(page).expect("texto").slice(0, usize::MAX - 1);
            assert_eq!(text(&open), text(&doc));
        }
        assert_eq!(open.outline(), doc.outline(), "los títulos se descifran bien");
        // PDFium conserva la protección al volver a guardar.
        let again = open.to_bytes().expect("se guarda");
        assert_eq!(library.open_bytes(again.clone(), None).err(), Some(PdfError::Password));
        assert!(library.open_bytes(again, Some(password)).is_ok());
        let free = open.to_bytes_unlocked().expect("se guarda");
        assert_eq!(library.open_bytes(free, None).expect("sin clave").page_count(), 3);
        assert!(protect(&plain, &Lock::simple("")).is_err());
        assert!(protect(b"%PDF-1.7\nbasura", &Lock::simple("x")).is_err());
    }

    #[test]
    fn restrictions_need_the_other_password() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("pdfium.dll está en vendor");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let plain = library.open(&fixture, None).and_then(|d| d.to_bytes()).expect("se lee");
        for (print, copy, open) in [(false, true, ""), (true, false, "abre"), (false, false, "")] {
            let rights = Rights::new(print, copy);
            let how = Lock { open: open.into(), owner: "dueño".into(), rights };
            let file = protect(&plain, &how).expect("se protege");
            let reader = library.open_bytes(file.clone(), Some(open)).expect("se abre");
            assert_eq!((reader.rights().can_print(), reader.rights().can_copy()), (print, copy));
            let owner = library.open_bytes(file, Some("dueño")).expect("se abre");
            assert_eq!(owner.rights(), Rights::ALL);
            assert_eq!(owner.reader_rights(), rights, "se sabe lo que verán los demás");
        }
        assert_eq!(library.open_bytes(plain, None).expect("se abre").rights(), Rights::ALL);
    }
}
