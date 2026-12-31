//! Trabajos que recorren muchos archivos o el escáner. Van en su propio hilo y se turnan con las
//! pestañas para usar PDFium, así que el programa sigue respondiendo.

use std::collections::VecDeque;
use std::mem::discriminant;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fs, thread};

use crate::compress::Level;
use crate::convert::{self, Export, Finished, IMAGE_EXTENSIONS, Job, Progress, extension, write_file};
use crate::i18n::tr;
use crate::office::{self, OFFICE_EXTENSIONS};
use crate::pdfium::{Document, Library, Purpose, background_turn};
use crate::sign::{self, SignError, Signing};
use crate::{ocr, orders, signature};

/// Con menos letras se considera que la página es una imagen.
pub const MIN_CHARS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Ocr,
    Compress(Level),
    ToWord,
    ToExcel,
    ToText,
    ToPdf,
}

/// Tareas en el orden en que se ofrecen.
pub const TASKS: [(Task, &str); 6] = [
    (Task::Ocr, "Reconocer texto"),
    (Task::Compress(Level::Medium), "Comprimir"),
    (Task::ToWord, "PDF a Word"),
    (Task::ToExcel, "PDF a Excel"),
    (Task::ToText, "PDF a texto"),
    (Task::ToPdf, "Office e imágenes a PDF"),
];

/// Documento o trabajo de PDFium que se suelta reservando su turno. No debe soltarse con el turno ya tomado.
pub struct Held<T>(Option<T>);

impl<T> Held<T> {
    pub fn new(make: impl FnOnce() -> Result<T, String>) -> Result<Self, String> {
        let _turn = background_turn();
        make().map(|v| Self(Some(v)))
    }

    pub fn with<R>(&mut self, f: impl FnOnce(&mut T) -> R) -> R {
        let _turn = background_turn();
        f(self.0.as_mut().expect("solo se vacía al soltarse"))
    }

    /// Usa dos a la vez: con el turno ya tomado no se puede volver a pedir.
    pub fn with_other<U, R>(&mut self, other: &mut Held<U>, f: impl FnOnce(&mut T, &mut U) -> R) -> R {
        let _turn = background_turn();
        const FULL: &str = "solo se vacía al soltarse";
        f(self.0.as_mut().expect(FULL), other.0.as_mut().expect(FULL))
    }
}

impl<T> Drop for Held<T> {
    fn drop(&mut self) {
        let _turn = background_turn();
        self.0 = None;
    }
}

/// Lo necesario para trabajar fuera del hilo del documento.
pub struct Tools<'job> {
    pub dll: &'job Path,
    pub ocr: &'job Path,
    pub cancel: &'job AtomicBool,
    pub report: &'job (dyn Fn(&'static str, usize, usize) + Sync),
}

impl Tools<'_> {
    /// Nadie ha pedido parar.
    pub fn is_active(&self) -> bool {
        !self.cancel.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> Result<(), String> {
        if self.is_active() { Ok(()) } else { Err("Trabajo cancelado.".into()) }
    }

    pub fn finish(&self, make: impl FnOnce() -> Result<Job, String>) -> Result<Finished, String> {
        let mut job = Held::new(make)?;
        loop {
            self.check()?;
            if let Progress::Done(finished) = job.with(|j| j())? {
                return Ok(finished);
            }
        }
    }
}

/// Archivos de una carpeta que admite una tarea, por nombre.
pub fn inputs(folder: &Path, task: Task) -> Result<Vec<PathBuf>, String> {
    let accepts = |p: &PathBuf| {
        let kind = extension(p);
        let hidden = p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("~$"));
        !hidden
            && p.is_file()
            && match task {
                Task::ToPdf => IMAGE_EXTENSIONS.contains(&kind.as_str()) || OFFICE_EXTENSIONS.contains(&kind.as_str()),
                _ => kind == "pdf",
            }
    };
    let entries = fs::read_dir(folder).map_err(|e| format!("No se pudo leer la carpeta: {e}"))?;
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(accepts).collect();
    files.sort();
    Ok(files)
}

/// Primera ruta libre: `nombre`, `nombre (2)`…
pub fn free_path(folder: &Path, stem: &str, kind: &str) -> PathBuf {
    let name = |n: usize| match (n, kind) {
        (1, "") => stem.to_owned(),
        (1, _) => format!("{stem}.{kind}"),
        (_, "") => format!("{stem} ({n})"),
        _ => format!("{stem} ({n}).{kind}"),
    };
    (1..).map(|n| folder.join(name(n))).find(|p| !p.exists()).expect("siempre queda un número libre")
}

/// Aplica una tarea a cada archivo de `folder`. Los originales no se tocan: los resultados van a
/// una carpeta nueva, con un resumen. Un archivo con error no detiene a los demás.
pub fn run(tools: &Tools<'_>, folder: &Path, task: Task) -> Result<Finished, String> {
    let files = inputs(folder, task)?;
    if files.is_empty() {
        return Err("La carpeta no tiene archivos para esta tarea.".into());
    }
    let label = TASKS.iter().find(|t| discriminant(&t.0) == discriminant(&task)).map_or("", |t| t.1);
    let library = load(tools)?;
    each(tools, &files, folder, label, |file, output| {
        one(tools, &library, file, task, output).map(drop).map_err(Stop::Never)
    })
}

/// Error de un archivo, y si también impide seguir con los demás.
pub enum Stop {
    Never(String),
    Here(String),
}

/// Hace lo mismo con cada archivo. Los resultados van a una carpeta nueva dentro de `folder`, con un resumen.
pub fn each(
    tools: &Tools<'_>,
    files: &[PathBuf],
    folder: &Path,
    label: &str,
    mut work: impl FnMut(&Path, &Path) -> Result<(), Stop>,
) -> Result<Finished, String> {
    let label = tr(label);
    let output = free_path(folder, &format!("RustPDF - {label}"), "");
    fs::create_dir(&output).map_err(|e| format!("No se pudo crear la carpeta de resultados: {e}"))?;
    let (mut summary, mut good, mut tried) = (format!("{label}\r\n\r\n"), 0, 0);
    let mut is_stopped = false;
    for file in files {
        if is_stopped || tools.check().is_err() {
            break;
        }
        (tools.report)("Por lotes", tried, files.len());
        tried += 1;
        let result = work(file, &output).map_err(|e| match e {
            Stop::Never(text) => text,
            Stop::Here(text) => {
                is_stopped = true;
                text
            }
        });
        good += usize::from(result.is_ok());
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let state = result.map_or_else(|e| format!("ERROR: {}", tr(&e)), |()| tr("Correcto").into_owned());
        summary.push_str(&format!("{name}: {state}\r\n"));
    }
    let failed = tried - good;
    let mut message = tr(&format!("{good} de {} archivos listos", files.len())).into_owned();
    if failed > 0 {
        message.push_str(&tr(&format!(", {failed} con error (mira resumen.txt)")));
    }
    if tried < files.len() {
        message.push_str(&tr(if is_stopped { ". Se detuvo antes de terminar" } else { ". Cancelado" }));
    }
    summary.push_str(&format!("\r\n{message}\r\n"));
    // La marca inicial hace que cualquier editor lea bien las tildes.
    write_file(&output.join("resumen.txt"), format!("\u{FEFF}{summary}").as_bytes())?;
    Ok(Finished { message, path: output })
}

/// Firma cada archivo con el mismo certificado; el PIN se pide una sola vez. Los originales no se tocan.
///
/// # Errors
///
/// Si no hay archivos o no se puede crear la carpeta.
pub fn sign(tools: &Tools<'_>, files: &[PathBuf], how: &Signing) -> Result<Finished, String> {
    let folder = files.first().and_then(|f| f.parent()).ok_or("No hay archivos que firmar.")?;
    let library = load(tools)?;
    each(tools, files, folder, "Firmados", |file, output| {
        let failed = |e: SignError| match e {
            SignError::Document(text) => Stop::Never(text),
            // Un PIN equivocado repetido en cada archivo bloquearía la tarjeta.
            SignError::Key(text) => Stop::Here(text),
        };
        let data = ready_to_sign(&library, file).map_err(Stop::Never)?;
        let signed = sign::sign(&data, how).map_err(failed)?;
        let stem = file.file_stem().unwrap_or_default().to_string_lossy();
        write_file(&free_path(output, &stem, "pdf"), &signed).map_err(Stop::Never)
    })
}

/// Contenido que se firma: tal cual si ya tenía firmas, o reescrito por PDFium para que no arrastre daños.
fn ready_to_sign(library: &Library, file: &Path) -> Result<Vec<u8>, String> {
    let data = fs::read(file).map_err(|e| format!("No se pudo leer: {e}"))?;
    let error = |e: crate::pdfium::PdfError| e.to_string();
    let mut doc = Held::new(|| library.open(file, None).map_err(error))?;
    if is_signed(&data) || doc.with(|d| !d.signatures().is_empty()) {
        return Ok(data);
    }
    doc.with(|d| d.to_bytes_unlocked()).map_err(error)
}

pub fn load(tools: &Tools<'_>) -> Result<Library, String> {
    let _turn = background_turn();
    Library::load(tools.dll).map_err(|e| e.to_string())
}

/// Aplica una tarea a un solo archivo y deja el resultado en `folder`. Devuelve su ruta.
pub fn one_file(tools: &Tools<'_>, file: &Path, task: Task, folder: &Path) -> Result<PathBuf, String> {
    one(tools, &load(tools)?, file, task, folder)
}

/// Abre un archivo del que se va a sacar contenido, si quien lo protegió lo permite.
pub fn open_to_copy(library: &Library, file: &Path) -> Result<Document, String> {
    let doc = library.open(file, None).map_err(|e| e.to_string())?;
    if doc.rights().can_copy() { Ok(doc) } else { Err(convert::NO_COPY.into()) }
}

fn one(tools: &Tools<'_>, library: &Library, file: &Path, task: Task, folder: &Path) -> Result<PathBuf, String> {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let output = |kind| free_path(folder, &stem, kind);
    let kind_of = |kind: &Export| match kind {
        Export::Word => "docx",
        Export::Excel => "xlsx",
        Export::Text => "txt",
        _ => "pdf",
    };
    let kind = match task {
        Task::Ocr => {
            let data = fs::read(file).map_err(|e| e.to_string())?;
            let output = output("pdf");
            return recognize(tools, library, data, &output).map(|()| output);
        }
        Task::ToPdf if OFFICE_EXTENSIONS.contains(&extension(file).as_str()) => {
            let output = output("pdf");
            return office::to_pdf(file, &output).map(|()| output);
        }
        Task::ToPdf => {
            let (input, output) = (vec![file.to_owned()], output("pdf"));
            return tools.finish(|| convert::combine(library, input, output)).map(|f| f.path);
        }
        Task::Compress(level) => {
            let data = fs::read(file).map_err(|e| e.to_string())?;
            if is_signed(&data) {
                return Err(SIGNED.into());
            }
            // PDFium la reescribe antes: así llega sin objetos borrados ni estructura dañada.
            let mut doc = Held::new(|| open_to_copy(library, file))?;
            let data = doc.with(|d| d.to_bytes_unlocked()).map_err(|e| e.to_string())?;
            drop(doc);
            let data = orders::compress_with_report(tools, data, level)?;
            let output = output("pdf");
            return write_file(&output, &data).map(|()| output);
        }
        Task::ToWord => Export::Word,
        Task::ToExcel => Export::Excel,
        Task::ToText => Export::Text,
    };
    let output = output(kind_of(&kind));
    tools
        .finish(|| {
            let doc = open_to_copy(library, file)?;
            convert::export(library, &doc, None, kind, output)
        })
        .map(|f| f.path)
}

const SIGNED: &str = "tiene firma digital y no se modificó";

/// El archivo contiene firmas digitales.
pub fn is_signed(data: &[u8]) -> bool {
    signature::embedded(data).iter().any(|s| !s.contents.is_empty())
}

/// Añade texto buscable a las páginas escaneadas y guarda el resultado en `output`.
fn recognize(tools: &Tools<'_>, library: &Library, data: Vec<u8>, output: &Path) -> Result<(), String> {
    let error = |e: crate::pdfium::PdfError| e.to_string();
    if is_signed(&data) {
        return Err(SIGNED.into());
    }
    let mut doc = Held::new(|| library.open_bytes(data, None).map_err(error))?;
    if doc.with(|d| !d.signatures().is_empty()) {
        return Err(SIGNED.into());
    }
    if doc.with(|d| !d.rights().can_copy()) {
        return Err(convert::NO_COPY.into());
    }
    let is_image = |d: &Document, p: usize| d.text(p).map_or(0, |t| t.chars.len()) < MIN_CHARS;
    let mut pending: VecDeque<usize> = doc.with(|d| (0..d.page_count()).filter(|&p| is_image(d, p)).collect());
    let mut found = Vec::new();
    while !pending.is_empty() {
        tools.check()?;
        let mut pages = Vec::new();
        for page in pending.drain(..ocr::parallel().min(pending.len())) {
            pages.push(doc.with(|d| {
                let region = d.region_at(page, ocr::DPI).map_err(error)?;
                Ok::<_, String>((region, d.render(region, Purpose::Print).map_err(error)?))
            })?);
        }
        // El reconocimiento no usa PDFium: se hace sin reservar el turno.
        let words = thread::scope(|scope| {
            let tasks: Vec<_> = pages
                .iter()
                .map(|(r, pixels)| scope.spawn(|| ocr::recognize(tools.ocr, pixels, r.w as usize, r.h as usize)))
                .collect();
            tasks.into_iter().map(|t| t.join().expect("el reconocimiento no falla con pánico")).collect::<Vec<_>>()
        });
        for ((region, _), words) in pages.iter().zip(words) {
            found.push((region.page, words?));
        }
    }
    let data = doc.with(|d| {
        found.iter().try_for_each(|(page, words)| d.add_ocr(*page, words)).map_err(error)?;
        convert::clean_bytes(library, d, None).map_err(error)
    })?;
    write_file(output, &data)
}

/// Digitaliza las hojas del escáner a un PDF, con texto buscable si se pide.
pub fn scan(tools: &Tools<'_>, output: &Path, with_text: bool) -> Result<Finished, String> {
    (tools.report)("Digitalizando", 0, 0);
    let Some(sheets) = crate::scan::scan(tools.cancel)? else {
        return Ok(Finished { message: "Digitalización cancelada".into(), path: PathBuf::new() });
    };
    // Cancelar detiene el escáner; las hojas ya leídas se guardan igual.
    tools.cancel.store(false, Ordering::Relaxed);
    let library = load(tools)?;
    // El PDF se guarda antes de reconocer: si eso falla, las hojas no se pierden.
    let (files, target) = (sheets.files.clone(), output.to_owned());
    tools.finish(|| convert::combine(&library, files, target))?;
    let mut message = tr(&format!("{} hojas digitalizadas", sheets.files.len())).into_owned();
    if sheets.is_partial {
        message.push_str(&tr(" (se interrumpió: revisa si faltan)"));
    }
    if with_text {
        (tools.report)("Reconociendo texto", 0, 0);
        let data = fs::read(output).map_err(|e| e.to_string())?;
        if let Err(e) = recognize(tools, &library, data, output) {
            crate::log::error("ocr", &e);
            message.push_str(&tr(", pero no se pudo reconocer el texto"));
        }
    }
    Ok(Finished { message, path: output.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{TEST_LOCK, test_dll};

    #[test]
    fn processes_a_folder_without_touching_the_originals() {
        let _guard = TEST_LOCK.lock();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let folder = std::env::temp_dir().join(format!("rustpdf-lotes-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        for name in ["basico.pdf", "clave.pdf"] {
            fs::copy(root.join("tests/fixtures").join(name), folder.join(name)).expect("se copia");
        }
        let original = fs::read(folder.join("basico.pdf")).expect("se lee");
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let ocr = root.join("vendor/ocr");
        let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
        let done = run(&tools, &folder, Task::ToText).expect("termina");
        assert!(done.message.starts_with("1 de 2 archivos listos, 1 con error"), "{}", done.message);
        let text = fs::read_to_string(done.path.join("basico.txt")).expect("existe");
        assert!(text.contains("Análisis clínico"));
        let summary = fs::read_to_string(done.path.join("resumen.txt")).expect("existe");
        assert!(summary.contains("basico.pdf: Correcto") && summary.contains("clave.pdf: ERROR"), "{summary}");
        // Otra pasada va a otra carpeta, y con texto en todas las páginas el OCR no cambia nada visible.
        let again = run(&tools, &folder, Task::ToText).expect("termina");
        assert_ne!(again.path, done.path);
        assert_eq!(fs::read(folder.join("basico.pdf")).expect("se lee"), original);
        assert!(run(&tools, &folder, Task::ToPdf).is_err(), "no hay archivos de Office");
        cancel.store(true, Ordering::Relaxed);
        assert!(run(&tools, &folder, Task::Compress(Level::Medium)).expect("termina").message.contains("Cancelado"));
        fs::remove_dir_all(&folder).expect("se limpia");
    }

    #[test]
    fn signs_many_and_stops_when_the_key_fails() {
        let _guard = TEST_LOCK.lock();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let folder = std::env::temp_dir().join(format!("rustpdf-firmas-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let how = |certificate| Signing {
            certificate,
            reason: "Lote".into(),
            place: String::new(),
            mark: Some((sign::Sheet::Last, sign::Corner::BottomLeft)),
            emblem: None,
            owner: 0,
            clock: None,
        };
        let names = ["basico.pdf", "clave.pdf", "firmado.pdf"];
        for name in &names[..2] {
            fs::copy(root.join("tests/fixtures").join(name), folder.join(name)).expect("se copia");
        }
        let good = how(sign::test_certificate("Persona"));
        let data = ready_to_sign(&load(&tools).expect("carga"), &folder.join("basico.pdf")).expect("se lee");
        fs::write(folder.join("firmado.pdf"), sign::sign(&data, &good).expect("firma")).expect("se escribe");
        let files: Vec<PathBuf> = names.iter().map(|n| folder.join(n)).collect();
        let done = sign(&tools, &files, &good).expect("termina");
        assert!(done.message.starts_with("2 de 3 archivos listos, 1 con error"), "{}", done.message);
        let count = |name: &str| signature::embedded(&fs::read(done.path.join(name)).expect("existe")).len();
        assert_eq!((count("basico.pdf"), count("firmado.pdf")), (1, 2));
        // El de la entidad no trae su clave: no se insiste con los demás archivos.
        let done = sign(&tools, &files, &how(sign::test_certificate("Entidad"))).expect("termina");
        assert!(done.message.contains("Se detuvo"), "{}", done.message);
        let summary = fs::read_to_string(done.path.join("resumen.txt")).expect("existe");
        assert_eq!(summary.matches("ERROR").count(), 1, "{summary}");
        fs::remove_dir_all(&folder).expect("se limpia");
    }
}
