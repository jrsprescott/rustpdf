//! Órdenes sin ventana: `rustpdf.com unir todo.pdf a.pdf b.jpg`. Sirven para tareas programadas y guiones.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{env, fs};

use crate::batch::{self, Task, Tools, free_path};
use crate::compress::Level;
use crate::convert::{self, Export, extension};
use crate::i18n::{self, tr};
use crate::settings::Settings;
use crate::signature::{self, Revocation, Verdict};
use crate::trust::TrustList;
use crate::{languages, ocr};

/// Lo pone `rustpdf.com` delante de las órdenes: así un archivo llamado «unir» se sigue pudiendo abrir.
pub const ORDER: &str = "--orden";

/// Todo salió bien, algún archivo falló o la orden está mal escrita.
const GOOD: i32 = 0;
const FAILED: i32 = 1;
const MISUSED: i32 = 2;

const HELP: &str = "Uso: rustpdf.com ORDEN [opciones] archivos…

unir RESULTADO.pdf archivos…   Une PDF e imágenes en un PDF nuevo
comprimir archivos…            Reduce el tamaño (--nivel=sin-perdida, ligera, media, fuerte o bn)
ocr archivos…                  Reconoce el texto de las páginas escaneadas
word archivos…                 Pasa a Word
excel archivos…                Pasa a Excel
powerpoint archivos…           Pasa a PowerPoint
texto archivos…                Pasa a texto
imagenes archivos…             Crea un JPG por página
dividir archivos…              Crea un PDF por página
pdf archivos…                  Pasa Office e imágenes a PDF
validar archivos…              Comprueba las firmas digitales (consulta por Internet)
version                        Muestra la versión
ayuda                          Muestra esta ayuda

--en=CARPETA deja ahí los resultados; si no, quedan junto a cada original.
Se admiten carpetas y nombres como *.pdf. Los originales nunca se modifican.
Termina con 0 si todo salió bien, 1 si algo falló y 2 si la orden no se entiende.";

/// Qué se hace con cada archivo.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Work {
    Task(Task),
    Export(Export),
    Join(PathBuf),
    Validate,
}

#[derive(Debug, PartialEq, Eq)]
struct Request {
    work: Work,
    /// Carpeta de los resultados; `None` es la de cada original.
    folder: Option<PathBuf>,
    files: Vec<PathBuf>,
}

/// Lo que se escribe después del nombre del programa.
#[derive(Debug, PartialEq, Eq)]
enum Parsed {
    Help,
    Version,
    Request(Request),
}

/// Atiende la orden y devuelve el código con que debe terminar el programa.
pub fn run(arguments: impl Iterator<Item = OsString>) -> i32 {
    let settings = Settings::load();
    i18n::set(settings.language);
    let request = match parse(arguments) {
        Ok(Parsed::Help) => return finish(say(&tr(HELP)), GOOD),
        Ok(Parsed::Version) => return finish(say(&format!("RustPDF {}", env!("CARGO_PKG_VERSION"))), GOOD),
        Ok(Parsed::Request(r)) => r,
        Err(e) => {
            complain(&tr(&e));
            complain(&tr("Escribe «rustpdf.com ayuda» para ver las órdenes."));
            return MISUSED;
        }
    };
    // Como con la ventana: ningún programa debe buscarse en la carpeta actual. Las rutas ya son completas.
    let _ = env::set_current_dir(crate::windows_folder());
    if let Err(e) = languages::activate(&settings.ocr) {
        complain(&tr(&e));
    }
    let dll = env::current_exe().map(|p| p.with_file_name("pdfium.dll")).unwrap_or_default();
    let (ocr, cancel) = (ocr::folder(), AtomicBool::new(false));
    let tools = Tools { dll: &dll, ocr: &ocr, cancel: &cancel, report: &|_, _, _| {} };
    execute(&tools, request)
}

fn parse(arguments: impl Iterator<Item = OsString>) -> Result<Parsed, String> {
    let (mut folder, mut level, mut rest) = (None, None, Vec::new());
    for argument in arguments {
        let text = argument.to_string_lossy();
        if let Some(name) = text.strip_prefix("--en=") {
            folder = Some(absolute(Path::new(name)));
        } else if let Some(name) = text.strip_prefix("--nivel=") {
            level = Some(match name {
                "sin-perdida" => Level::Lossless,
                "ligera" => Level::Light,
                "media" => Level::Medium,
                "fuerte" => Level::Strong,
                "bn" => Level::BlackAndWhite,
                _ => return Err("El nivel puede ser sin-perdida, ligera, media, fuerte o bn.".into()),
            });
        } else if text.starts_with("--") && !rest.is_empty() {
            return Err(format!("No existe la opción «{text}»."));
        } else {
            rest.push(argument);
        }
    }
    let mut rest = rest.into_iter();
    let order = rest.next().map(|o| o.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut work = match order.trim_start_matches('-') {
        "" | "ayuda" | "help" | "h" | "/?" => return Ok(Parsed::Help),
        "version" | "versión" => return Ok(Parsed::Version),
        "unir" => Work::Join(PathBuf::new()),
        "comprimir" => Work::Task(Task::Compress(level.unwrap_or(Level::Medium))),
        "ocr" => Work::Task(Task::Ocr),
        "word" => Work::Task(Task::ToWord),
        "excel" => Work::Task(Task::ToExcel),
        "texto" => Work::Task(Task::ToText),
        "pdf" => Work::Task(Task::ToPdf),
        "powerpoint" => Work::Export(Export::PowerPoint),
        "imagenes" | "imágenes" => Work::Export(Export::Images),
        "dividir" => Work::Export(Export::Split),
        "validar" => Work::Validate,
        other => return Err(format!("No existe la orden «{other}».")),
    };
    if level.is_some() && !matches!(work, Work::Task(Task::Compress(_))) {
        return Err("«--nivel» solo sirve con «comprimir».".into());
    }
    if folder.is_some() && matches!(work, Work::Join(_) | Work::Validate) {
        return Err("«--en» no sirve con esta orden.".into());
    }
    if let Work::Join(output) = &mut work {
        *output = rest.next().map(|p| absolute(Path::new(&p))).unwrap_or_default();
        if extension(output) != "pdf" {
            return Err("Después de «unir» va el nombre del resultado, terminado en .pdf.".into());
        }
    }
    let mut files = Vec::new();
    for item in rest {
        files.extend(expand(&absolute(Path::new(&item)), &work)?);
    }
    if files.is_empty() {
        return Err("Falta indicar los archivos.".into());
    }
    Ok(Parsed::Request(Request { work, folder, files }))
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

/// Archivos a los que se refiere un nombre: él mismo, los de una carpeta o los que encajan con `*` y `?`.
/// La consola de Windows no lo hace por su cuenta.
fn expand(path: &Path, work: &Work) -> Result<Vec<PathBuf>, String> {
    let task = if let Work::Task(task) = work { *task } else { Task::ToText };
    if path.is_dir() {
        return batch::inputs(path, task);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if !name.contains(['*', '?']) {
        return Ok(vec![path.to_owned()]);
    }
    let folder = path.parent().unwrap_or(Path::new("."));
    let entries = fs::read_dir(folder).map_err(|e| format!("No se pudo leer la carpeta: {e}"))?;
    let pattern: Vec<char> = name.chars().collect();
    let fits = |p: &PathBuf| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        p.is_file() && matches(&pattern, &name.chars().collect::<Vec<_>>())
    };
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(fits).collect();
    files.sort();
    if files.is_empty() { Err(format!("Ningún archivo encaja con «{name}».")) } else { Ok(files) }
}

/// Si un nombre encaja con un patrón. Recuerda el último `*` para volver a él: nunca tarda de más.
fn matches(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => {
                let Some((at, from)) = star else { return false };
                star = Some((at, from + 1));
                p = at + 1;
                n = from + 1;
            }
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

fn execute(tools: &Tools<'_>, request: Request) -> i32 {
    let Request { work, folder, files } = request;
    if let Some(folder) = &folder
        && let Err(e) = fs::create_dir_all(folder)
    {
        complain(&tr(&format!("No se pudo crear la carpeta de resultados: {e}")));
        return FAILED;
    }
    if let Work::Join(output) = work {
        return match join(tools, files, output) {
            Ok(path) => finish(say(&path.display().to_string()), GOOD),
            Err(e) => {
                complain(&format!("ERROR: {}", tr(&e)));
                FAILED
            }
        };
    }
    let list = (work == Work::Validate).then(TrustList::current);
    let mut code = GOOD;
    for file in &files {
        let beside = file.parent().unwrap_or(Path::new("."));
        let folder = folder.as_deref().unwrap_or(beside);
        let result = match &work {
            Work::Task(task) => batch::one_file(tools, file, *task, folder).map(|p| (p.display().to_string(), true)),
            Work::Export(kind) => pages(tools, file, kind, folder).map(|p| (p.display().to_string(), true)),
            Work::Validate => validate(tools, file, list.as_deref().unwrap_or(&TrustList::default())),
            Work::Join(_) => unreachable!("se atendió antes"),
        };
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let written = match result {
            Ok((text, is_good)) => {
                code = if is_good { code } else { FAILED };
                say(&format!("{name}: {text}"))
            }
            Err(e) => {
                code = FAILED;
                complain(&format!("{name}: ERROR: {}", tr(&e)));
                Ok(())
            }
        };
        // Si se cerró la consola, nadie espera el resto.
        if written.is_err() {
            tools.cancel.store(true, Ordering::Relaxed);
            return FAILED;
        }
    }
    code
}

fn join(tools: &Tools<'_>, files: Vec<PathBuf>, output: PathBuf) -> Result<PathBuf, String> {
    if output.exists() {
        return Err("El archivo de resultado ya existe. Elige otro nombre.".into());
    }
    let library = batch::load(tools)?;
    tools.finish(|| convert::combine(&library, files, output)).map(|f| f.path)
}

/// PowerPoint, imágenes o un PDF por página. Devuelve el primer archivo creado.
fn pages(tools: &Tools<'_>, file: &Path, kind: &Export, folder: &Path) -> Result<PathBuf, String> {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let output = match kind {
        Export::PowerPoint => free_path(folder, &stem, "pptx"),
        Export::Images => folder.join(format!("{stem}.jpg")),
        _ => folder.join(format!("{stem}.pdf")),
    };
    let library = batch::load(tools)?;
    tools
        .finish(|| {
            let doc = batch::open_to_copy(&library, file)?;
            convert::export(&library, &doc, None, kind.clone(), output)
        })
        .map(|f| f.path)
}

/// Conclusión de cada firma, y si todas son válidas y no hay cambios posteriores.
fn validate(tools: &Tools<'_>, file: &Path, list: &TrustList) -> Result<(String, bool), String> {
    let data = fs::read(file).map_err(|e| format!("No se pudo leer: {e}"))?;
    let library = batch::load(tools)?;
    let mut doc = batch::Held::new(|| library.open(file, None).map_err(|e| e.to_string()))?;
    let raw = doc.with(|d| signature::in_document(d, file));
    if raw.is_empty() {
        return Ok((tr("Sin firmas digitales").into_owned(), false));
    }
    let mut found: Vec<_> = raw.iter().map(|r| signature::verify_with(r, &data, list)).collect();
    for (s, raw) in found.iter_mut().zip(&raw).filter(|(s, _)| s.revocation == Revocation::Pending) {
        s.revocation = signature::revocation(raw, &data);
    }
    // La última firma debe cubrir el archivo entero: lo añadido después no lo firmó nadie.
    let is_changed = found.last().is_some_and(|s| s.extended_later);
    let is_good = !is_changed && found.iter().all(|s| s.verdict().0 == Verdict::Good);
    let mut text = String::new();
    for s in &found {
        text.push_str(&format!("\n  {} · {} · {}", tr(s.verdict().1), s.signer, s.date));
    }
    if is_changed {
        text.push_str(&format!("\n  {}", tr("Hay cambios posteriores a la última firma, que no ha firmado nadie.")));
    }
    Ok((text, is_good))
}

/// Escribe una línea. A diferencia de `println!`, no falla si se cerró la consola.
fn say(text: &str) -> io::Result<()> {
    writeln!(io::stdout(), "{text}")
}

fn complain(text: &str) {
    let _ = writeln!(io::stderr(), "{text}");
}

fn finish(written: io::Result<()>, code: i32) -> i32 {
    if written.is_ok() { code } else { FAILED }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{TEST_LOCK, test_dll};

    fn read(line: &[&str]) -> Result<Parsed, String> {
        parse(line.iter().map(OsString::from))
    }

    #[test]
    fn understands_orders() {
        assert_eq!(read(&[]), Ok(Parsed::Help));
        assert_eq!(read(&["--version"]), Ok(Parsed::Version));
        let Ok(Parsed::Request(r)) = read(&["comprimir", "--nivel=fuerte", "a.pdf", "--en=C:\\x"]) else {
            panic!("se entiende")
        };
        assert_eq!(r.work, Work::Task(Task::Compress(Level::Strong)));
        assert_eq!((r.folder, r.files.len()), (Some(PathBuf::from("C:\\x")), 1));
        assert!(r.files[0].is_absolute(), "la carpeta actual cambia después");
        for wrong in [
            &["volar", "a.pdf"][..],
            &["ocr"],
            &["unir", "a.txt", "b.pdf"],
            &["unir", "a.pdf"],
            &["ocr", "--nivel=media", "a.pdf"],
            &["validar", "--en=x", "a.pdf"],
            &["ocr", "--raro", "a.pdf"],
        ] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn patterns_match_like_the_console() {
        let fits = |p: &str, n: &str| matches(&p.chars().collect::<Vec<_>>(), &n.chars().collect::<Vec<_>>());
        assert!(fits("*.pdf", "acta 1.pdf") && fits("a*a?.pdf", "acta1.pdf") && fits("*", "x"));
        assert!(!fits("*.pdf", "acta.pdf.txt") && !fits("a?.pdf", "a.pdf") && !fits("", "a"));
    }

    #[test]
    fn works_without_a_window() {
        let _guard = TEST_LOCK.lock();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let folder = env::temp_dir().join(format!("rustpdf-consola-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("se crea");
        let input = folder.join("basico.pdf");
        fs::copy(root.join("tests/fixtures/basico.pdf"), &input).expect("se copia");
        let original = fs::read(&input).expect("se lee");
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let order = |line: &[&str]| match read(line) {
            Ok(Parsed::Request(r)) => execute(&tools, r),
            other => panic!("{other:?}"),
        };
        let path = |name: &str| folder.join(name).display().to_string();
        assert_eq!(order(&["dividir", &path("*.pdf"), &format!("--en={}", path("hojas"))]), GOOD);
        assert!(folder.join("hojas/basico_03.pdf").exists());
        assert_eq!(order(&["dividir", &path("basico.pdf"), &format!("--en={}", path("hojas"))]), FAILED);
        assert_eq!(order(&["unir", &path("todo.pdf"), &path("hojas")]), GOOD);
        let count = |p: &Path| batch::load(&tools).expect("pdfium").open(p, None).expect("es un PDF").page_count();
        assert_eq!(count(&folder.join("todo.pdf")), 3);
        assert_eq!(order(&["unir", &path("todo.pdf"), &path("basico.pdf")]), FAILED, "no se pisa nada");
        assert_eq!(order(&["texto", &path("basico.pdf"), &path("no.pdf")]), FAILED);
        assert!(fs::read_to_string(folder.join("basico.txt")).expect("se creó").contains("Análisis clínico"));
        assert_eq!(order(&["validar", &path("basico.pdf")]), FAILED, "no está firmado");
        assert_eq!(fs::read(&input).expect("se lee"), original);
        fs::remove_dir_all(&folder).expect("se limpia");
    }
}
