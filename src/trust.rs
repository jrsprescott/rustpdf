//! Entidades acreditadas en el Perú, según la lista oficial de confianza (TSL) que publica el Indecopi.
//!
//! Windows no conoce a varias de ellas, como la entidad raíz del Estado: sin la lista, una firma correcta saldría
//! como de emisor no reconocido.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use std::{env, fs};

use crate::convert::write_file;
use crate::crypt::sha256;
use crate::download;

const URL: &str = "https://iofe.indecopi.gob.pe/TSL/tsl-pe.xml";
/// Cada cuánto se vuelve a pedir.
const FRESH: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX: usize = 20 << 20;

/// Huellas SHA-256 de los certificados acreditados.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustList {
    issuers: HashSet<[u8; 32]>,
    clocks: HashSet<[u8; 32]>,
}

/// Lo que hay dentro de cada elemento con ese nombre, sin mirar su prefijo. No sirve para los que se anidan.
fn inside<'t>(text: &'t str, name: &'static str) -> impl Iterator<Item = &'t str> {
    let mut rest = text;
    // Posición de una etiqueta que abre o cierra, y dónde acaba.
    let find = move |text: &str, closes: bool| {
        text.match_indices('<').find_map(|(at, _)| {
            let end = at + text[at..].find('>')?;
            let tag = &text[at + 1..end];
            let (is_close, tag) = tag.strip_prefix('/').map_or((false, tag), |t| (true, t));
            let word = tag.split(char::is_whitespace).next()?;
            let is_same = word.rsplit(':').next() == Some(name);
            (is_close == closes && is_same && !tag.ends_with('/')).then_some((at, end + 1))
        })
    };
    std::iter::from_fn(move || {
        let body = &rest[find(rest, false)?.1..];
        let (end, next) = find(body, true)?;
        rest = &body[next..];
        Some(&body[..end])
    })
}

fn from_base64(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut bits, mut count) = (Vec::new(), 0u32, 0);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

impl TrustList {
    fn parse(text: &str) -> Option<Self> {
        let mut list = Self::default();
        for service in inside(text, "TSPService") {
            let first = |name| inside(service, name).next().unwrap_or_default().trim();
            // Ni los retirados ni los que figuran como «No acredited».
            let status = first("ServiceStatus").rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
            if !matches!(status.as_str(), "undersupervision" | "accredited" | "granted") {
                continue;
            }
            let kind = first("ServiceTypeIdentifier");
            let name = inside(service, "Name").next().unwrap_or_default().to_ascii_uppercase();
            // Los servicios de hora van sin tipo propio, mezclados con los programas de firma.
            let is_clock = kind.contains("/TSA") || name.contains("TIME STAMP") || name.contains("TSA ");
            let into = match () {
                () if kind.ends_with("/CA/QC") => &mut list.issuers,
                () if is_clock => &mut list.clocks,
                () => continue,
            };
            into.extend(inside(service, "X509Certificate").filter_map(|c| sha256(&from_base64(c)?).ok()));
        }
        (!list.issuers.is_empty()).then_some(list)
    }

    /// La lista guardada en este equipo o, si falta o es antigua, la que publica el Indecopi. Puede tardar.
    pub fn current() -> Arc<Self> {
        static KNOWN: Mutex<Option<Arc<TrustList>>> = Mutex::new(None);
        let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(list) = &*known {
            return Arc::clone(list);
        }
        let file = env::var_os("LOCALAPPDATA").map(|f| PathBuf::from(f).join("RustPDF").join("tsl-pe.xml"));
        let read = || Self::parse(&fs::read_to_string(file.as_ref()?).ok()?);
        let age = file.as_ref().and_then(|f| fs::metadata(f).ok()?.modified().ok());
        let is_fresh = age.and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|age| age < FRESH);
        let mut list = if is_fresh { read() } else { None };
        if list.is_none() {
            let data = download::bytes(URL, MAX).ok().and_then(|d| String::from_utf8(d).ok());
            // La guardada solo se sustituye por otra que se pueda leer.
            list = data.and_then(|text| {
                let list = Self::parse(&text)?;
                if let Some(file) = &file {
                    let _ = file.parent().map(fs::create_dir_all);
                    let _ = write_file(file, text.as_bytes());
                }
                Some(list)
            });
        }
        // Sin conexión, una lista antigua es mejor que ninguna. Y si no hay, se volverá a intentar.
        let Some(list) = list.or_else(read).map(Arc::new) else { return Arc::default() };
        *known = Some(Arc::clone(&list));
        list
    }

    pub fn is_empty(&self) -> bool {
        self.issuers.is_empty()
    }

    /// Si el certificado es de una entidad que emite para firmar.
    pub fn has_issuer(&self, certificate: &[u8]) -> bool {
        sha256(certificate).is_ok_and(|h| self.issuers.contains(&h))
    }

    /// Si el certificado es de un servicio de sellos de tiempo.
    pub fn has_clock(&self, certificate: &[u8]) -> bool {
        sha256(certificate).is_ok_and(|h| self.clocks.contains(&h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_accredited_services() {
        let service = |kind: &str, name: &str, status: &str, cert: &str| {
            format!(
                "<tsl:TSPService><tsl:ServiceInformation><tsl:ServiceTypeIdentifier>http://x/Svctype/{kind}\
                 </tsl:ServiceTypeIdentifier><tsl:ServiceName><tsl:Name xml:lang=\"en\">{name}</tsl:Name>\
                 </tsl:ServiceName><tsl:X509Certificate>{cert}</tsl:X509Certificate>\
                 <tsl:ServiceStatus>{status}</tsl:ServiceStatus></tsl:ServiceInformation></tsl:TSPService>"
            )
        };
        let text = [
            "<tsl:TSPServices>".to_owned(),
            service("CA/QC", "ECEP", "http://x/Svcstatus/undersupervision", "YQ=="),
            service("CA/QC", "OTRA", "No acredited", "Yg=="),
            service("unspecified", "TIME STAMPING AUTHORITY", "http://x/Svcstatus/undersupervision", "Yw=="),
            service("unspecified", "SIGNATURE SOFTWARE", "http://x/Svcstatus/undersupervision", "ZA=="),
            "</tsl:TSPServices>".to_owned(),
        ]
        .concat();
        let list = TrustList::parse(&text).expect("es una lista");
        assert_eq!((list.issuers.len(), list.clocks.len()), (1, 1));
        assert!(list.has_issuer(b"a") && list.has_clock(b"c"));
        assert!(!list.has_issuer(b"b") && !list.has_issuer(b"c") && !list.has_clock(b"d"));
        assert_eq!(TrustList::parse("<html>mantenimiento</html>"), None);
    }

    #[test]
    #[ignore = "usa Internet"]
    fn reads_the_official_list() {
        let data = download::bytes(URL, MAX).expect("se descarga");
        let list = TrustList::parse(std::str::from_utf8(&data).expect("es texto")).expect("se lee");
        println!("{} entidades, {} relojes", list.issuers.len(), list.clocks.len());
        assert!(list.issuers.len() > 40 && !list.clocks.is_empty());
    }
}
