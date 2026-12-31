//! Muchos documentos a partir de una plantilla y un libro de Excel: uno por fila.

use std::cell::Cell;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use calamine::{Data, Reader};

use crate::batch::{self, Held, Stop, Tools, free_path, load};
use crate::convert::{Finished, write_file};
use crate::crypt::Lock;
use crate::details::safe_name;
use crate::fields::{self, plain};
use crate::i18n::tr;
use crate::orders::sealed;
use crate::pdfium::{Edit, PdfError};

/// Más filas que esto harían un trabajo interminable.
const MAX_ROWS: usize = 5000;

/// Títulos de la primera fila y los datos de las demás, ya como texto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Book {
    pub titles: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    pub book: Book,
    /// Dónde está el libro: junto a él se crea la carpeta de los resultados.
    pub folder: PathBuf,
    /// Nombre de cada archivo; puede llevar columnas, como `{DNI}`, y el número de fila, `{n}`.
    pub name: String,
    /// Los datos pasan a ser parte de la página y ya no se pueden cambiar.
    pub is_fixed: bool,
}

/// Lee la primera hoja de un libro.
///
/// # Errors
///
/// Si no se puede leer o le faltan los títulos o los datos.
pub fn read(path: &Path) -> Result<Book, String> {
    let data = std::fs::read(path).map_err(|e| format!("No se pudo leer: {e}"))?;
    let error = |e: calamine::Error| format!("No se pudo leer el libro de Excel: {e}");
    let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(data)).map_err(error)?;
    let sheet = book.worksheet_range_at(0).ok_or("El libro no tiene hojas.")?.map_err(error)?;
    let mut rows = sheet.rows().map(|r| r.iter().map(written).collect::<Vec<String>>());
    let titles = rows.next().unwrap_or_default();
    let rows: Vec<Vec<String>> = rows.filter(|r| r.iter().any(|v| !v.is_empty())).collect();
    if titles.iter().all(String::is_empty) || rows.is_empty() {
        return Err("La primera fila debe llevar los títulos de las columnas, y las siguientes los datos.".into());
    }
    if rows.len() > MAX_ROWS {
        return Err(format!("El libro tiene demasiadas filas: el máximo es {MAX_ROWS}."));
    }
    Ok(Book { titles, rows })
}

/// El dato como se lee en la celda, con la fecha en día, mes y año.
fn written(cell: &Data) -> String {
    match cell {
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.trim().to_owned(),
        Data::Int(n) => n.to_string(),
        // Sin los restos de la cuenta en binario: 0,1 + 0,2 es 0,3.
        Data::Float(n) => {
            let n = (n * 1e9).round() / 1e9;
            n.to_string()
        }
        Data::Bool(b) => tr(if *b { "Sí" } else { "No" }).into_owned(),
        Data::DateTime(d) if d.is_datetime() => {
            let (year, month, day, hour, minute, ..) = d.to_ymd_hms_milli();
            let date = format!("{day:02}/{month:02}/{year:04}");
            if (hour, minute) == (0, 0) { date } else { format!("{date} {hour:02}:{minute:02}") }
        }
        Data::DateTime(d) => d.as_f64().to_string(),
        Data::Error(_) | Data::Empty => String::new(),
    }
}

/// Sustituye `{Columna}` por el dato de la fila, de una sola pasada: lo que traiga un dato no se interpreta.
fn named(template: &str, titles: &[String], row: &[String], n: usize) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let Some(end) = tail.find('}') else {
            rest = &rest[start..];
            break;
        };
        let key = plain(&tail[..end]);
        match titles.iter().position(|t| plain(t) == key) {
            Some(i) => out.push_str(row.get(i).map_or("", String::as_str)),
            None if key == "n" => out.push_str(&format!("{n:03}")),
            None => {}
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    let flat = out.replace(['/', '\\'], "-");
    let flat = flat.trim_matches(|c: char| c == '_' || c == '-' || c.is_whitespace());
    if flat.is_empty() { format!("{n:03}") } else { safe_name(flat) }
}

/// Crea un PDF por fila en una carpeta nueva, con un resumen. La plantilla no se toca.
///
/// # Errors
///
/// Si ninguna columna aparece en la plantilla o no se puede crear la carpeta.
pub fn run(tools: &Tools<'_>, template: &[u8], lock: Option<&Lock>, merge: &Merge) -> Result<Finished, String> {
    let error = |e: PdfError| e.to_string();
    let Merge { book, folder, name, is_fixed } = merge;
    let library = load(tools)?;
    let names: Vec<String> = fields::names(template)?.iter().map(|n| plain(n)).collect();
    let has_fields = book.titles.iter().any(|t| !t.is_empty() && names.contains(&plain(t)));
    // Marcas escritas en el texto, como {Nombre}: se buscan una vez y no en cada fila.
    let mut doc = Held::new(|| library.open_bytes(template.to_vec(), None).map_err(error))?;
    let marks: Vec<(usize, String)> = doc
        .with(|d| {
            let texts = (0..d.page_count()).map(|p| d.text(p)).collect::<Result<Vec<_>, _>>()?;
            let mark = |(i, t): (usize, &String)| (i, format!("{{{t}}}"));
            let is_used = |m: &(usize, String)| m.1.len() > 2 && texts.iter().any(|t| !t.find(&m.1).is_empty());
            Ok::<_, PdfError>(book.titles.iter().enumerate().map(mark).filter(is_used).collect())
        })
        .map_err(error)?;
    drop(doc);
    if !has_fields && marks.is_empty() {
        return Err("Ninguna columna del Excel coincide con un campo del formulario ni con una marca como {Nombre} \
                    escrita en el documento."
            .into());
    }
    let label = tr("Fila").into_owned();
    // La primera fila es la de los títulos: se numeran como se ven en Excel.
    let files: Vec<PathBuf> = (0..book.rows.len()).map(|i| PathBuf::from(format!("{label} {}", i + 2))).collect();
    let next = Cell::new(0);
    batch::each(tools, &files, folder, "Documentos", |_, output| {
        let at = next.replace(next.get() + 1);
        let row = &book.rows[at];
        let make = || -> Result<(), String> {
            let mut data = template.to_vec();
            if has_fields {
                let values: Vec<(String, String)> = book.titles.iter().cloned().zip(row.iter().cloned()).collect();
                data = fields::fill(&data, &values)?.0;
            }
            let mut doc = Held::new(|| library.open_bytes(data, None).map_err(error))?;
            let data = doc.with(|d| {
                for (i, mark) in &marks {
                    let (seen, done) =
                        d.replace_text(mark, row.get(*i).map_or("", String::as_str), false).map_err(error)?;
                    if done < seen {
                        return Err(format!("La marca «{mark}» está partida entre dos líneas y no se pudo cambiar"));
                    }
                }
                if *is_fixed {
                    d.apply(&Edit::Flatten).map_err(error)?;
                }
                crate::convert::clean_bytes(&library, d, None).map_err(error)
            })?;
            let path = free_path(output, &named(name, &book.titles, row, at + 1), "pdf");
            write_file(&path, &sealed(data, lock)?)
        };
        make().map_err(Stop::Never)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Document, TEST_LOCK, test_dll};
    use std::fs;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn names_take_the_columns() {
        let list = |t: &[&str]| t.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let titles = list(&["Nombre", "Nº DNI"]);
        let run = |t: &str, row: &[&str]| named(t, &titles, &list(row), 7);
        assert_eq!(run("{nombre} - {Nº DNI}", &["Ana/Luz", "01"]), "Ana-Luz - 01");
        assert_eq!(run("Carta {n}", &["", ""]), "Carta 007");
        assert_eq!(run("{Nombre}", &["", ""]), "007");
        assert_eq!(run("{Nombre}", &["{Nº DNI}", "1"]), "{Nº DNI}", "un dato no se interpreta");
    }

    #[test]
    fn one_document_per_row() {
        let _guard = TEST_LOCK.lock();
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let library = load(&tools).expect("PDFium carga");
        let folder = std::env::temp_dir().join(format!("rustpdf-plantilla-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        let path = folder.join("datos.xlsx");
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        let date = rust_xlsxwriter::Format::new().set_num_format("dd/mm/yyyy");
        for (c, title) in ["Nombre", "DNI", "Fecha", "Monto"].iter().enumerate() {
            sheet.write_string(0, c as u16, *title).expect("se escribe");
        }
        for (r, (name, dni)) in [("Ana Núñez", "01234567"), ("Luis Peña", "07654321")].iter().enumerate() {
            let r = r as u32 + 1;
            sheet.write_string(r, 0, *name).expect("se escribe");
            sheet.write_string(r, 1, *dni).expect("se escribe");
            sheet.write_number_with_format(r, 2, 46387.0, &date).expect("se escribe");
            sheet.write_number(r, 3, 0.1 + 0.2).expect("se escribe");
        }
        book.save(&path).expect("se guarda");
        let book = read(&path).expect("se lee");
        assert_eq!(book.rows[0], ["Ana Núñez", "01234567", "31/12/2026", "0.3"]);

        // La plantilla tiene un campo «nombre», y se le añade una línea con marcas.
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let doc = library.open(&root.join("tests/fixtures/basico.pdf"), None).expect("se abre");
        doc.print_line(2, (0.1, 0.3), 11.0, "Con DNI {DNI}, el {fecha}, se presentó.").expect("se escribe");
        let template = doc.to_bytes().expect("se guarda");
        drop(doc);
        let merge = Merge { book, folder: folder.clone(), name: "{DNI} {Nombre}".into(), is_fixed: true };
        let done = run(&tools, &template, None, &merge).expect("termina");
        assert!(
            done.message.starts_with("2 de 2"),
            "{} {:?}",
            done.message,
            fs::read_to_string(done.path.join("resumen.txt"))
        );
        let open = |name: &str| -> Document { library.open(&done.path.join(name), None).expect("se creó") };
        let doc = open("07654321 Luis Peña.pdf");
        let has = |page: usize, t: &str| !doc.text(page).expect("texto").find(t).is_empty();
        assert!(has(0, "Luis Peña") && !has(0, "Campo rellenado"));
        assert!(
            has(2, "Con DNI 07654321, el 31/12/2026, se presentó."),
            "{}",
            doc.text(2).expect("texto").slice(0, 200)
        );
        assert!(!doc.form_click(0, (0.3, 0.24)).expect("se consulta"), "los datos quedaron fijos");
        drop(doc);

        let other = Merge { book: Book { titles: vec!["Otra".into()], rows: vec![vec!["x".into()]] }, ..merge };
        assert!(run(&tools, &template, None, &other).is_err());
        drop(library);
        fs::remove_dir_all(&folder).expect("se limpia");
    }
}
