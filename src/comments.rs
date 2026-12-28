//! Lista de los comentarios de un documento, para revisarlos juntos o guardarlos en una hoja de cálculo.

use crate::batch::{Held, Tools, load};
use crate::i18n::tr;
use crate::pdfium::PdfError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub page: usize,
    pub kind: &'static str,
    /// Lo que dice o, si no dice nada, el texto que marca.
    pub text: String,
}

/// Reúne los comentarios de todas las páginas.
///
/// # Errors
///
/// Si se cancela o el documento no se puede leer.
pub fn list(tools: &Tools<'_>, data: Vec<u8>) -> Result<Vec<Comment>, String> {
    let error = |e: PdfError| e.to_string();
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data, None).map_err(error))?;
    let total = doc.with(|d| d.page_count());
    let mut out = Vec::new();
    for page in 0..total {
        tools.check()?;
        let found = doc.with(|d| {
            let all = d.annotations(page)?;
            let one = |a: crate::pdfium::AnnotInfo| {
                let text = if a.contents.trim().is_empty() { d.marked_text(page, a.index)? } else { a.contents };
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                Ok(Comment { page, kind: a.kind, text })
            };
            all.into_iter().map(one).collect::<Result<Vec<_>, PdfError>>()
        });
        out.extend(found.map_err(error)?);
    }
    Ok(out)
}

/// Hoja con separador `;`, que Excel abre directamente con la configuración regional de Perú.
pub fn csv(comments: &[Comment]) -> String {
    let cell = |text: &str| {
        // Un comentario que empieza como una fórmula no debe ejecutarse al abrir la hoja.
        let guard = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) { "'" } else { "" };
        format!("\"{guard}{}\"", text.replace('"', "\"\""))
    };
    let mut out = format!("\u{FEFF}{};{};{}\r\n", cell(&tr("Página")), cell(&tr("Tipo")), cell(&tr("Comentario")));
    for c in comments {
        out.push_str(&format!("{};{};{}\r\n", c.page + 1, cell(&tr(c.kind)), cell(&c.text)));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::pdfium::{Edit, Library, Markup, Rgb, TEST_LOCK, test_dll};

    #[test]
    fn lists_notes_and_highlighted_text() {
        let _guard = TEST_LOCK.lock();
        let dll = test_dll();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let data = {
            let doc = Library::load(&dll).and_then(|l| l.open(&path, None)).expect("se abre");
            let text = doc.text(0).expect("texto");
            let (a, b) = text.find("clínico")[0];
            let rects = text.rects(a, b);
            let color = Rgb(255, 210, 0);
            doc.apply(&Edit::Markup { page: 0, kind: Markup::Highlight, rects, color }).expect("resalta");
            doc.apply(&Edit::Note { page: 2, at: (0.5, 0.5), text: "Falta\r\nfirma".into(), color }).expect("anota");
            doc.to_bytes().expect("guarda")
        };
        let cancel = AtomicBool::new(false);
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let found = list(&tools, data).expect("lista");
        assert_eq!(
            found,
            [
                Comment { page: 0, kind: "Resaltado", text: "clínico".into() },
                Comment { page: 2, kind: "Nota", text: "Falta firma".into() },
            ]
        );
    }

    #[test]
    fn a_comment_cannot_become_a_formula() {
        let text = csv(&[Comment { page: 1, kind: "Nota", text: "=HYPERLINK(\"x\")".into() }]);
        assert!(text.ends_with("2;\"Nota\";\"'=HYPERLINK(\"\"x\"\")\"\r\n"), "{text}");
    }
}
