//! Sellos de oficina: un título enmarcado con la oficina, el número, la fecha y quién lo pone.

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::pdfium::{Folio, Rgb};

/// Modelos: nombre y texto que ponen en el sello.
pub const MODELS: [(&str, &str); 8] = [
    ("Recibido", "RECIBIDO"),
    ("Copia fiel", "COPIA FIEL DEL ORIGINAL"),
    ("V.º B.º", "V.º B.º"),
    ("Aprobado", "APROBADO"),
    ("Urgente", "URGENTE"),
    ("Reservado", "RESERVADO"),
    ("Anulado", "ANULADO"),
    ("Archivado", "ARCHIVADO"),
];
pub const COLORS: [(&str, Rgb); 4] =
    [("Azul", Rgb(24, 64, 168)), ("Rojo", Rgb(190, 28, 40)), ("Verde", Rgb(16, 110, 60)), ("Negro", Rgb(30, 30, 30))];

/// Medidas en puntos.
pub const TITLE_SIZE: f32 = 15.0;
pub const LINE_SIZE: f32 = 8.5;
/// De la línea exterior del marco al texto.
pub const PADDING: f64 = 11.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seal {
    pub title: String,
    pub lines: Vec<String>,
    pub color: Rgb,
}

/// Lo que se escribe en el cuadro. Lo vacío no aparece en el sello.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub office: String,
    pub person: String,
    pub number: String,
    pub has_date: bool,
    /// Posición en [`COLORS`].
    pub color: usize,
}

impl Draft {
    /// El que se propone la primera vez.
    pub fn first() -> Self {
        Self {
            title: crate::i18n::tr("RECIBIDO").into_owned(),
            person: user_name(),
            number: "000001".into(),
            has_date: true,
            ..Self::default()
        }
    }

    pub fn seal(&self) -> Seal {
        let mut lines = Vec::new();
        if !self.office.is_empty() {
            lines.push(self.office.clone());
        }
        let number = if self.number.is_empty() { String::new() } else { format!("N.º {}", self.number) };
        let date = if self.has_date { now() } else { String::new() };
        let middle: Vec<String> = [number, date].into_iter().filter(|s| !s.is_empty()).collect();
        if !middle.is_empty() {
            lines.push(middle.join("   ·   "));
        }
        if !self.person.is_empty() {
            lines.push(self.person.clone());
        }
        Seal { title: self.title.clone(), lines, color: COLORS[self.color.min(COLORS.len() - 1)].1 }
    }
}

/// Número que sigue, con los mismos ceros y el mismo texto delante. Si no termina en número, queda igual.
pub fn next_number(number: &str) -> String {
    match Folio::parse(number) {
        Some((prefix, n, digits)) => format!("{prefix}{:0digits$}", n.saturating_add(1)),
        None => number.to_owned(),
    }
}

/// Fecha y hora como se escriben en Perú: `28/12/2026 14:05`.
pub fn now() -> String {
    let mut t = SYSTEMTIME::default();
    // SAFETY: estructura local.
    unsafe { GetLocalTime(&mut t) };
    format!("{:02}/{:02}/{} {:02}:{:02}", t.wDay, t.wMonth, t.wYear, t.wHour, t.wMinute)
}

/// Nombre completo de la cuenta de Windows o, si no lo tiene, el de usuario.
pub fn user_name() -> String {
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: el búfer es local y se declara su tamaño real.
    let ok = unsafe { GetUserNameExW(NameDisplay, buf.as_mut_ptr(), &mut len) };
    let name = if ok { String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]) } else { String::new() };
    if name.trim().is_empty() { std::env::var("USERNAME").unwrap_or_default() } else { name.trim().to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_advance_and_empty_data_is_left_out() {
        assert_eq!(next_number("000099"), "000100");
        assert_eq!(next_number("2026-009"), "2026-010");
        assert_eq!(next_number(""), "");
        assert_eq!(next_number("sin número"), "sin número");
        let mut d = Draft { title: "RECIBIDO".into(), number: "7".into(), ..Draft::default() };
        assert_eq!(d.seal().lines, ["N.º 7"]);
        (d.office, d.person, d.has_date) = ("Mesa de Partes".into(), "A. Pérez".into(), true);
        let lines = d.seal().lines;
        assert_eq!(lines.len(), 3);
        assert!(lines[1].starts_with("N.º 7   ·   ") && lines[1].contains(':'), "{lines:?}");
        assert!(!user_name().is_empty());
    }
}
