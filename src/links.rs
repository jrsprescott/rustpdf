//! Crear, cambiar y quitar enlaces.

use lopdf::{Object, ObjectId, StringFormat, dictionary};

use crate::objects::{self, entry, follow, numbers};
use crate::pdfium::LinkTarget;
use crate::text::Rect;

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub page: usize,
    /// Zona del enlace, de 0 a 1 en la página tal como se ve.
    pub area: Rect,
    /// Quitar el que ya está en esa zona.
    pub replaces: bool,
    /// Adónde lleva el nuevo, si lo hay.
    pub target: Option<LinkTarget>,
}

// Las coordenadas vienen siempre de la pantalla: nunca son NaN.
impl Eq for Change {}

/// Entiende lo que se escribe en el cuadro: un número de página, un correo o una dirección web.
pub fn parse(text: &str, pages: usize) -> Result<LinkTarget, &'static str> {
    let text = text.trim();
    if let Ok(n) = text.parse::<usize>() {
        return if (1..=pages).contains(&n) {
            Ok(LinkTarget::Page(n - 1))
        } else {
            Err("El documento no tiene esa página.")
        };
    }
    let lower = text.to_ascii_lowercase();
    if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Escribe un número de página o una dirección, por ejemplo www.gob.pe.");
    }
    if ["http://", "https://", "mailto:"].iter().any(|p| lower.starts_with(p) && lower.len() > p.len()) {
        return Ok(LinkTarget::Uri(text.to_owned()));
    }
    // Cualquier otro esquema, como `file:` o `javascript:`, podría hacer algo más que abrir una página.
    if lower.contains(':') && !lower.contains('/') || lower.contains("://") || !lower.contains('.') {
        return Err("Solo se admiten páginas, direcciones web y correos.");
    }
    let is_mail = lower.contains('@') && !lower.contains('/');
    Ok(LinkTarget::Uri(format!("{}{text}", if is_mail { "mailto:" } else { "https://" })))
}

/// Aplica el cambio y devuelve el documento nuevo.
///
/// # Errors
///
/// Si el documento está dañado o la página no existe.
pub fn change(data: &[u8], change: &Change) -> Result<Vec<u8>, String> {
    let mut pdf = objects::load(data)?;
    let pages = objects::pages(&pdf);
    let page: ObjectId = *pages.get(change.page).ok_or("La página no existe.")?;
    let r = change.area;
    let area = [r.x0, r.y0, r.x1, r.y1].map(f64::from);
    let [x0, y0, x1, y1] = objects::from_view(&pdf, page, area).ok_or("Una página no tiene tamaño.")?;
    let dict = pdf.get_dictionary(page).map_err(|e| e.to_string())?;
    let mut annots = entry(&pdf, dict, b"Annots").and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
    if change.replaces {
        let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let is_here = |o: &Object| {
            let Some(d) = follow(&pdf, o).and_then(|o| o.as_dict().ok()) else { return false };
            let r = entry(&pdf, d, b"Rect").map(|r| numbers(&pdf, r)).unwrap_or_default();
            d.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Link")
                && matches!(r[..], [a, b, c, d] if a.min(c) <= x && x <= a.max(c) && b.min(d) <= y && y <= b.max(d))
        };
        // El que se ve, y el que recibe el clic, es el último.
        if let Some(at) = annots.iter().rposition(is_here) {
            annots.remove(at);
        }
    }
    if let Some(target) = &change.target {
        let mut link = dictionary! {
            "Type" => "Annot",
            "Subtype" => "Link",
            "Rect" => [x0, y0, x1, y1].map(Object::Real).to_vec(),
            "Border" => vec![0.into(), 0.into(), 0.into()],
            "F" => 4,
            "P" => page,
        };
        match target {
            LinkTarget::Page(n) => {
                let to = *pages.get(*n).ok_or("La página no existe.")?;
                link.set("Dest", vec![to.into(), "Fit".into()]);
            }
            LinkTarget::Uri(uri) => {
                let uri = Object::String(uri.as_bytes().to_vec(), StringFormat::Literal);
                link.set("A", dictionary! { "Type" => "Action", "S" => "URI", "URI" => uri });
            }
        }
        annots.push(pdf.add_object(link).into());
    }
    pdf.get_dictionary_mut(page).map_err(|e| e.to_string())?.set("Annots", annots);
    objects::save(&mut pdf)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::pdfium::{Library, TEST_LOCK, test_dll};

    #[test]
    fn understands_pages_addresses_and_mail() {
        assert_eq!(parse(" 3 ", 5), Ok(LinkTarget::Page(2)));
        assert!(parse("6", 5).is_err() && parse("0", 5).is_err());
        assert_eq!(parse("www.gob.pe/minsa", 5), Ok(LinkTarget::Uri("https://www.gob.pe/minsa".into())));
        assert_eq!(parse("a@b.pe", 5), Ok(LinkTarget::Uri("mailto:a@b.pe".into())));
        assert_eq!(parse("HTTP://x.pe", 5), Ok(LinkTarget::Uri("HTTP://x.pe".into())));
        for bad in ["", "hola", "javascript:alert(1)", "file:///c:/x.exe", "dos palabras.pe", "https://", "ms-x://a.b"]
        {
            assert!(parse(bad, 5).is_err(), "{bad}");
        }
    }

    #[test]
    fn links_land_where_they_were_drawn() {
        let _guard = TEST_LOCK.lock();
        let library = Library::load(&test_dll()).expect("PDFium carga");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let data = std::fs::read(path).expect("se lee");
        let area = Rect { x0: 0.6, y0: 0.7, x1: 0.8, y1: 0.75 };
        // La página 2 está girada.
        for page in 0..3 {
            let near = |r: Rect| {
                [(r.x0, area.x0), (r.y0, area.y0), (r.x1, area.x1), (r.y1, area.y1)]
                    .iter()
                    .all(|(a, b)| (a - b).abs() < 0.005)
            };
            let here = |data: &[u8]| {
                let doc = library.open_bytes(data.to_vec(), None).expect("se abre");
                let links = doc.links(page).expect("enlaces");
                links.into_iter().filter(|l| near(l.rect)).map(|l| l.target).collect::<Vec<_>>()
            };
            let to_page = Some(LinkTarget::Page(0));
            let new = change(&data, &Change { page, area, replaces: false, target: to_page.clone() }).expect("crea");
            assert_eq!(here(&new), to_page.into_iter().collect::<Vec<_>>(), "página {page}");
            let web = Some(LinkTarget::Uri("https://www.gob.pe".into()));
            let new = change(&new, &Change { page, area, replaces: true, target: web.clone() }).expect("cambia");
            assert_eq!(here(&new), web.into_iter().collect::<Vec<_>>());
            let new = change(&new, &Change { page, area, replaces: true, target: None }).expect("quita");
            assert!(here(&new).is_empty());
        }
    }
}
