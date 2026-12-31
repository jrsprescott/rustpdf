//! Hilo que posee el documento. La interfaz le deja peticiones y recibe [`Event`].
//!
//! Prioridad: abrir, cambios, dibujar lo visible, texto, búsqueda, miniaturas y trabajos largos.
//! Estos avanzan página a página para que el desplazamiento siga siendo fluido.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

use crate::batch::{self, MIN_CHARS};
use crate::compare::Look;
use crate::compress::LEVELS;
use crate::convert::{self, Export, Finished, Job, Progress, Temporary};
use crate::crypt::{Lock, Rights};
use crate::details::Details;
use crate::dossier::Dossier;
use crate::orders::{self, Ask, Copy, Make, Order, Outcome};
use crate::pdfium::{
    self, AnnotInfo, Document, Edit, Image, Library, LineInfo, Link, OcrWord, PdfError, Purpose, RawSignature, Region,
    Target,
};
use crate::print::Printer;
use crate::recovery::{self, Backup, Orphan};
use crate::relayout::Unit;
use crate::signature::{self, Integrity, Revocation, Signature, Trust};
use crate::text::{PageText, Personal, Rect};
use crate::threats::{self, Threat};
use crate::trust::TrustList;
use crate::update::{Installer, Release};

/// Tope de coincidencias que se conservan.
const MAX_HITS: usize = 20_000;
/// Memoria máxima para deshacer. Un documento mayor que la mitad se edita sin historial.
const MAX_HISTORY: usize = 128 << 20;
/// Espera entre un cambio y la copia de recuperación.
const BACKUP_DELAY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 45 });
const LOCKED: &str = "Este documento tiene firma digital: es de solo lectura para no invalidarla.";

/// Qué se puede hacer ahora con el documento.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Debug)]
pub enum Change {
    /// Varias ediciones que se deshacen juntas.
    Edit(Vec<Edit>),
    /// Cambio pensado para una versión concreta: si el documento ya es otro, no se aplica.
    EditVersion(u64, Edit),
    /// Borra de verdad lo que hay bajo cada zona.
    Redact(Vec<(usize, Rect)>),
    /// Cambia un texto por otro en todas las páginas.
    ReplaceText {
        find: String,
        with: String,
        exact: bool,
    },
    /// Dibuja una zona de una página, con la vista girada esos cuartos de vuelta.
    Snapshot(usize, Rect, u8),
    /// Busca datos personales en todas las páginas.
    FindPersonal,
    /// Resultado de un encargo hecho sobre una versión concreta.
    Replace {
        version: u64,
        data: Vec<u8>,
        message: String,
    },
    Erase {
        page: usize,
        at: (f32, f32),
    },
    Undo,
    Redo,
    FormClick {
        page: usize,
        at: (f32, f32),
    },
    FormChar {
        page: usize,
        c: u32,
    },
    FormKey {
        page: usize,
        key: u16,
    },
    Save(PathBuf),
    Pick {
        page: usize,
        at: (f32, f32),
    },
    /// Elegir una anotación, o la última de la página.
    Select {
        page: usize,
        annot: Option<usize>,
    },
    Line {
        page: usize,
        index: usize,
    },
    /// Pide el párrafo que contiene un carácter y un punto.
    Paragraph {
        page: usize,
        index: usize,
        at: (f32, f32),
    },
    /// Leer la imagen de una anotación, para volver a prepararla.
    Grab {
        page: usize,
        annot: usize,
    },
}

impl Change {
    /// Si puede dejar cambios sin guardar.
    fn modifies(&self) -> bool {
        !matches!(
            self,
            Self::Pick { .. }
                | Self::Select { .. }
                | Self::Line { .. }
                | Self::Paragraph { .. }
                | Self::Grab { .. }
                | Self::Save(_)
                | Self::FindPersonal
                | Self::Replace { .. }
        )
    }
}

/// Marcadores: nivel, título y página de destino.
pub type Outline = Vec<(usize, String, Option<usize>)>;

/// Identifica cada apertura para descartar resultados de un documento anterior.
pub type DocId = u32;

#[derive(Debug)]
pub enum Event {
    Opened {
        sizes: Vec<(f32, f32)>,
        outline: Outline,
        /// Con firma digital: solo lectura.
        locked: bool,
        /// Lo que permite quien lo protegió.
        rights: Rights,
    },
    /// Firmas comprobadas, con lo que se leyó del archivo.
    Signatures(Vec<Signature>, Vec<RawSignature>),
    /// Respuesta de la entidad emisora sobre la firma con ese número.
    Revocation(usize, Revocation),
    /// Comentarios de todo el documento.
    Comments(Vec<crate::comments::Comment>),
    /// Resultado de revisar la numeración.
    Numbering(crate::numbering::Report),
    /// Cuántas veces aparecía un texto y cuántas se cambió.
    Replaced(usize, usize),
    /// Avance de la lectura en voz alta con ese número.
    Spoken(u32, Result<crate::voice::Spoken, String>),
    /// Terminó la descarga de los idiomas para traducir del primero al segundo.
    Translation(Result<(&'static str, &'static str), String>),
    /// Traducción de un texto suelto.
    Translated(Result<String, String>),
    /// Lo que está escrito a mano en una página.
    Handwriting(String),
    /// Terminó la descarga para leer letra manuscrita.
    ReadingReady(Result<(), String>),
    /// Terminó un cambio pedido, saliera bien o mal.
    Settled,
    /// Tamaño aproximado con cada nivel de compresión.
    Estimates(Result<[u64; LEVELS.len()], String>),
    /// Datos del documento para el cuadro que los pidió.
    Details(Ask, Details),
    /// Contenido peligroso. `true` si alguien pidió la revisión y espera la respuesta.
    Threats(Vec<Threat>, bool),
    /// Trozo de la respuesta del asistente, y su final.
    Answer(String),
    Answered(Result<(), String>),
    /// Terminó de instalarse el modelo del asistente.
    Model(Result<(), String>),
    /// Idiomas del reconocimiento de texto ya instalados.
    Languages(Result<Vec<String>, String>),
    /// Si hay una versión nueva del programa, y si alguien lo preguntó y espera la respuesta.
    Update(Result<bool, String>, bool),
    /// Instalador de la versión nueva ya descargado.
    Installer(Result<Installer, String>),
    /// Marcadores del documento, tras un cambio que pudo tocarlos.
    Outline(Outline),
    /// Zona de una página, dibujada: ancho, alto y puntos.
    Snapshot(i32, i32, Vec<u32>),
    /// Zonas que podrían tener datos personales.
    Personal(Vec<(usize, Rect)>),
    /// Cambió una página, o todo el documento si `page` es `None`.
    Changed {
        page: Option<usize>,
        sizes: Vec<(f32, f32)>,
        status: Status,
    },
    ChangeFailed(String),
    Saved(Result<(PathBuf, Status), String>),
    Picked {
        page: usize,
        found: Option<(Target, Rect)>,
        /// Sus datos, si es una anotación.
        info: Option<AnnotInfo>,
        /// Es un texto del propio documento.
        is_text: bool,
    },
    /// Lo que hay insertado en una página.
    Elements {
        page: usize,
        annots: Vec<AnnotInfo>,
    },
    /// Imagen de una anotación.
    Grabbed {
        page: usize,
        annot: usize,
        image: Image,
    },
    /// Línea para editar y versión del documento a la que pertenece.
    Line(LineInfo, Option<Unit>, u64),
    /// Si el punto pulsado es un campo de formulario que acepta teclado.
    FormFocus(bool),
    Thumb {
        region: Region,
        pixels: Vec<u32>,
    },
    Working {
        what: &'static str,
        done: usize,
        total: usize,
    },
    Finished(Result<Finished, String>),
    /// Aviso de un trabajo que sigue en marcha.
    Notice(String),
    /// Archivos de una carpeta con el texto buscado.
    Found(crate::finder::Results),
    OpenFailed(PdfError),
    Rendered {
        region: Region,
        pixels: Vec<u32>,
    },
    Text {
        page: usize,
        text: PageText,
        links: Vec<Link>,
        annots: Vec<AnnotInfo>,
    },
    /// Cada coincidencia puede ocupar varias líneas.
    Hits {
        search: u32,
        page: usize,
        hits: Vec<Vec<Rect>>,
    },
    SearchDone {
        search: u32,
    },
    Printing {
        done: usize,
        total: usize,
    },
    Printed(Result<(), String>),
}

pub struct PrintJob {
    pub printer: Printer,
    pub pages: Range<usize>,
}

struct Search {
    id: u32,
    query: String,
    pages: VecDeque<usize>,
    found: usize,
}

struct ActivePrint {
    job: PrintJob,
    total: usize,
}

enum JobRequest {
    Export(Export, PathBuf),
    /// Los temporales se borran al terminar.
    Combine(Vec<PathBuf>, PathBuf, Vec<Temporary>),
    /// Versión anterior y archivo de resultado.
    Compare(PathBuf, PathBuf, Look),
    Ocr,
    Order(Order),
}

/// Resultado de reconocer una página en un intento concreto.
struct Recognized {
    attempt: u32,
    page: usize,
    words: Result<Vec<OcrWord>, String>,
}

#[derive(Default)]
struct Queue {
    /// Última apertura pedida: lo preparado para otra se descarta.
    current: DocId,
    open: Option<(DocId, Source)>,
    renders: VecDeque<Region>,
    rendering: Option<Region>,
    texts: VecDeque<usize>,
    /// Páginas de las que falta saber qué tienen insertado.
    elements: VecDeque<usize>,
    changes: VecDeque<Change>,
    thumbs: VecDeque<Region>,
    job: Option<JobRequest>,
    /// Hay un trabajo largo en marcha en el hilo.
    job_active: bool,
    /// El trabajo tiene un paso listo para ejecutar.
    job_running: bool,
    recognized: Vec<Recognized>,
    search: Option<Search>,
    print: Option<ActivePrint>,
    /// Cuándo toca la próxima copia de recuperación.
    backup_at: Option<Instant>,
    quit: bool,
}

/// Qué abrir. Si es una copia recuperada, `path` es la ruta del documento original.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub path: PathBuf,
    pub password: Option<String>,
    pub orphan: Option<Orphan>,
}

/// Copia de recuperación, compartida para que cerrar la pestaña la borre al momento.
#[derive(Default)]
struct BackupSlot {
    backup: Option<Backup>,
    is_closed: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    cancel: AtomicBool,
    backup: Mutex<BackupSlot>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().expect("el hilo de trabajo terminó de forma inesperada")
    }

    fn backup(&self) -> MutexGuard<'_, BackupSlot> {
        self.backup.lock().expect("el hilo de trabajo terminó de forma inesperada")
    }
}

pub struct Worker {
    shared: Arc<Shared>,
    pub events: mpsc::Receiver<(DocId, Event)>,
    publish: Arc<dyn Fn(DocId, Event) + Send + Sync>,
    doc: DocId,
    search: u32,
    pages: usize,
    dll: PathBuf,
    ocr: PathBuf,
    /// Cambios enviados que aún no tienen respuesta.
    pending: Cell<usize>,
}

impl Worker {
    /// Arranca el hilo. `notify` se llama desde él tras publicar cada evento.
    pub fn spawn(dll: PathBuf, ocr: PathBuf, notify: impl Fn() + Send + Sync + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        let (tx, events) = mpsc::channel();
        let publish: Arc<dyn Fn(DocId, Event) + Send + Sync> = Arc::new(move |doc, event| {
            // Si la ventana ya se cerró, el resultado no le interesa a nadie.
            if tx.send((doc, event)).is_ok() {
                notify();
            }
        });
        let (theirs, send) = (Arc::clone(&shared), Arc::clone(&publish));
        let folders = (dll.clone(), ocr.clone());
        thread::spawn(move || run(&theirs, &folders.0, &folders.1, &send));
        Self { shared, events, publish, doc: 0, search: 0, pages: 0, dll, ocr, pending: Cell::new(0) }
    }

    pub fn doc(&self) -> DocId {
        self.doc
    }

    pub fn search_id(&self) -> u32 {
        self.search
    }

    /// Informa del número de páginas, necesario para repartir la búsqueda.
    pub fn set_page_count(&mut self, pages: usize) {
        self.pages = pages;
    }

    fn update(&self, change: impl FnOnce(&mut Queue)) {
        change(&mut self.shared.lock());
        self.shared.ready.notify_one();
    }

    /// Abre un documento y descarta el trabajo del anterior.
    pub fn open(&mut self, source: Source) {
        self.doc += 1;
        self.pending.set(0);
        self.pages = 0;
        let doc = self.doc;
        self.update(|q| {
            q.current = doc;
            q.open = Some((doc, source));
            q.renders.clear();
            q.texts.clear();
            q.elements.clear();
            q.thumbs.clear();
            q.changes.clear();
            q.search = None;
        });
    }

    pub fn change(&self, change: Change) {
        if change.modifies() {
            self.pending.set(self.pending.get() + 1);
        }
        self.update(|q| q.changes.push_back(change));
    }

    /// Hay cambios enviados cuyo resultado todavía no se conoce.
    pub fn has_pending(&self) -> bool {
        self.pending.get() > 0
    }

    /// Anota que llegó la respuesta de un cambio.
    pub fn settle(&self) {
        self.pending.set(self.pending.get().saturating_sub(1));
    }

    pub fn edit(&self, edit: Edit) {
        self.change(Change::Edit(vec![edit]));
    }

    /// Sustituye las miniaturas pendientes.
    pub fn thumbs(&self, regions: Vec<Region>) {
        self.update(|q| q.thumbs = regions.into());
    }

    /// Hay un trabajo largo pendiente o en marcha.
    pub fn is_busy(&self) -> bool {
        let q = self.shared.lock();
        q.job_active || q.job.is_some()
    }

    /// Detiene el trabajo largo en cuanto acabe el paso que está haciendo.
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
        self.shared.ready.notify_one();
    }

    /// Hace ya la copia de recuperación de lo que esté sin guardar.
    pub fn back_up_now(&self) {
        self.update(|q| q.backup_at = Some(Instant::now()));
    }

    /// Compara el documento con su versión anterior y deja las marcas en `output`.
    pub fn compare(&self, old: PathBuf, output: PathBuf, look: Look) {
        self.update(|q| q.job = Some(JobRequest::Compare(old, output, look)));
    }

    pub fn batch(&self, folder: PathBuf, task: batch::Task) {
        self.aside(move |tools| batch::run(tools, &folder, task));
    }

    /// Firma varios archivos seguidos con el mismo certificado.
    pub fn sign_all(&self, files: Vec<PathBuf>, how: Box<crate::sign::Signing>) {
        self.aside(move |tools| batch::sign(tools, &files, &how));
    }

    /// Traduce un texto suelto, con los idiomas ya descargados.
    pub fn translate(&self, text: String, from: &'static str, to: &'static str) {
        self.aside_with(move |tools| Event::Translated(crate::translate::text(tools, &text, from, to)));
    }

    /// Vigila una carpeta. No cuenta como trabajo en curso: puede durar horas.
    pub fn watch(&self, folder: PathBuf, task: batch::Task) -> crate::watch::Watch {
        let (publish, doc) = (Arc::clone(&self.publish), self.doc);
        crate::watch::start(folder, task, self.dll.clone(), self.ocr.clone(), move |text| {
            publish(doc, Event::Notice(text));
        })
    }

    /// Busca un texto en los PDF de una carpeta.
    pub fn find_in(&self, folder: PathBuf, query: String) {
        self.aside_with(move |tools| match crate::finder::search(tools, &folder, &query) {
            Ok(results) => Event::Found(results),
            Err(e) => Event::Finished(Err(e)),
        });
    }

    /// Instala el modelo del asistente: el de esa posición, descargado, o uno que ya está en un archivo.
    pub fn install_model(&self, source: Result<usize, PathBuf>) {
        self.aside_with(move |tools| {
            let report = in_megabytes(
                tools,
                if source.is_ok() { "Descargando el asistente (MB)" } else { "Copiando el asistente (MB)" },
            );
            Event::Model(match source {
                Ok(at) => crate::assistant::download(at, &report),
                Err(path) => crate::assistant::import(&path, &report),
            })
        });
    }

    /// Descarga los idiomas que falten para el reconocimiento de texto.
    pub fn install_languages(&self, codes: Vec<String>) {
        self.aside_with(move |tools| {
            let report = in_megabytes(tools, "Descargando idiomas (MB)");
            Event::Languages(crate::languages::install(&codes, &report).map(|()| codes))
        });
    }

    /// Descarga lo que falte para leer letra manuscrita.
    pub fn install_reading(&self) {
        self.aside_with(move |tools| {
            let report = in_megabytes(tools, "Descargando el lector de letra manuscrita (MB)");
            Event::ReadingReady(crate::assistant::download_reading(&report))
        });
    }

    /// Reúne en una hoja de Excel lo escrito en varios formularios.
    pub fn form_data(&self, files: Vec<PathBuf>, output: PathBuf) {
        self.aside(move |tools| crate::forms::to_excel(tools, &files, &output));
    }

    /// Descarga lo que falte para traducir de un idioma a otro.
    pub fn install_translation(&self, from: &'static str, to: &'static str) {
        self.aside_with(move |tools| {
            let report = in_megabytes(tools, "Descargando idiomas (MB)");
            Event::Translation(crate::translate::install(from, to, &report).map(|()| (from, to)))
        });
    }

    /// Lee en voz alta hasta que se suelte lo que devuelve. No cuenta como trabajo en curso.
    pub fn speak(&self, text: &str, language: &'static str, id: u32) -> crate::voice::Reading {
        let (publish, doc) = (Arc::clone(&self.publish), self.doc);
        crate::voice::read(text, language, move |spoken| publish(doc, Event::Spoken(id, spoken)))
    }

    /// Mira si hay una versión nueva. No cuenta como trabajo en curso: nadie tiene que esperarlo.
    pub fn check_update(&self, is_asked: bool) {
        let (publish, doc) = (Arc::clone(&self.publish), self.doc);
        thread::spawn(move || publish(doc, Event::Update(crate::update::check(is_asked), is_asked)));
    }

    pub fn download_update(&self, release: Release) {
        self.aside_with(move |tools| {
            let report = in_megabytes(tools, "Descargando la actualización (MB)");
            Event::Installer(release.download(&report))
        });
    }

    pub fn sheets(&self, names: Vec<String>, output: PathBuf) {
        self.aside(move |tools| {
            let library = batch::load(tools)?;
            let _turn = pdfium::background_turn();
            let data = crate::lots::sheets(&library, &names)?;
            convert::write_file(&output, &data)?;
            let message = format!("{} hojas separadoras listas para imprimir", names.len());
            Ok(Finished { message, path: output })
        });
    }

    pub fn repair(&self, input: PathBuf, output: PathBuf) {
        self.aside(move |tools| crate::repair::repair(tools, &input, &output));
    }

    pub fn dossier(&self, inputs: Vec<PathBuf>, dossier: Dossier, output: PathBuf) {
        self.aside(move |tools| crate::dossier::build(tools, &inputs, &dossier, &output));
    }

    pub fn scan(&self, output: PathBuf, with_text: bool) {
        self.aside(move |tools| batch::scan(tools, &output, with_text));
    }

    /// Ejecuta un trabajo en su propio hilo; cuenta como trabajo en curso de esta pestaña.
    fn aside(&self, work: impl FnOnce(&batch::Tools<'_>) -> Result<Finished, String> + Send + 'static) {
        self.aside_with(|tools| Event::Finished(work(tools)));
    }

    /// Igual que [`Self::aside`], para los que no terminan en un archivo.
    fn aside_with(&self, work: impl FnOnce(&batch::Tools<'_>) -> Event + Send + 'static) {
        self.shared.lock().job_active = true;
        self.shared.cancel.store(false, Ordering::Relaxed);
        let (shared, publish, doc) = (Arc::clone(&self.shared), Arc::clone(&self.publish), self.doc);
        let (dll, ocr) = (self.dll.clone(), self.ocr.clone());
        thread::spawn(move || {
            let report = |what, done, total| publish(doc, Event::Working { what, done, total });
            let event = work(&batch::Tools { dll: &dll, ocr: &ocr, cancel: &shared.cancel, report: &report });
            shared.lock().job_active = false;
            publish(doc, event);
        });
    }

    pub fn export(&self, kind: Export, output: PathBuf) {
        self.update(|q| q.job = Some(JobRequest::Export(kind, output)));
    }

    /// Hace un encargo sobre una copia del documento, en otro hilo.
    pub fn order(&self, order: Order) {
        self.update(|q| q.job = Some(JobRequest::Order(order)));
    }

    pub fn ocr(&self) {
        self.update(|q| q.job = Some(JobRequest::Ocr));
    }

    /// Une PDF, imágenes y archivos de Office en un PDF. Office trabaja en otro hilo.
    pub fn combine(&self, inputs: Vec<PathBuf>, output: PathBuf) {
        let is_office = |p: &PathBuf| crate::office::OFFICE_EXTENSIONS.contains(&convert::extension(p).as_str());
        if !inputs.iter().any(is_office) {
            self.update(|q| q.job = Some(JobRequest::Combine(inputs, output, Vec::new())));
            return;
        }
        self.shared.lock().job_active = true;
        self.shared.cancel.store(false, Ordering::Relaxed);
        let (shared, publish, doc) = (Arc::clone(&self.shared), Arc::clone(&self.publish), self.doc);
        thread::spawn(move || {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let total = inputs.len();
            let start = (Vec::new(), Vec::new());
            let result = inputs.into_iter().enumerate().try_fold(start, |(mut ready, mut temps), (i, input)| {
                if shared.cancel.load(Ordering::Relaxed) {
                    return Err("Trabajo cancelado.".to_owned());
                }
                publish(doc, Event::Working { what: "Convirtiendo con Office", done: i, total });
                if is_office(&input) {
                    let n = NEXT.fetch_add(1, Ordering::Relaxed);
                    let pdf = Temporary(env::temp_dir().join(format!("rustpdf-{}-{n}.pdf", process::id())));
                    crate::office::to_pdf(&input, &pdf.0)?;
                    ready.push(pdf.0.clone());
                    temps.push(pdf);
                } else {
                    ready.push(input);
                }
                Ok((ready, temps))
            });
            let mut q = shared.lock();
            q.job_active = false;
            match result {
                Ok((ready, temps)) => q.job = Some(JobRequest::Combine(ready, output, temps)),
                Err(e) => publish(doc, Event::Finished(Err(e))),
            }
            drop(q);
            shared.ready.notify_one();
        });
    }

    /// Cambia una línea con una fuente que antes se descarga de Google Fonts.
    /// Hasta que llega se puede seguir editando: `version` evita aplicarlo a otra línea.
    pub fn edit_with_download(&self, version: u64, mut edit: Edit, request: FontRequest) {
        self.pending.set(self.pending.get() + 1);
        let (shared, publish, doc) = (Arc::clone(&self.shared), Arc::clone(&self.publish), self.doc);
        thread::spawn(move || {
            let data = crate::fonts::download(&request.family, request.bold, request.italic);
            if let Err(e) = &data {
                publish(doc, Event::ChangeFailed(format!("{e} Se usó una fuente parecida.")));
            }
            if let Edit::ReplaceLine { font, .. } = &mut edit {
                *font = data.ok();
            }
            let mut q = shared.lock();
            if q.current != doc {
                return;
            }
            q.changes.push_back(Change::EditVersion(version, edit));
            drop(q);
            shared.ready.notify_one();
        });
    }

    /// Sustituye los dibujos pendientes: solo importa la vista más reciente.
    pub fn render(&self, regions: Vec<Region>) {
        self.update(|q| {
            q.renders = regions.into_iter().filter(|r| q.rendering != Some(*r)).collect();
        });
    }

    pub fn text(&self, page: usize) {
        self.update(|q| q.texts.push_back(page));
    }

    /// Pide lo insertado en unas páginas. Sin prisa: primero va lo que se está viendo.
    pub fn elements(&self, pages: impl IntoIterator<Item = usize>) {
        self.update(|q| {
            for page in pages {
                if !q.elements.contains(&page) {
                    q.elements.push_back(page);
                }
            }
        });
    }

    /// Busca desde `from` y da la vuelta. Una consulta vacía cancela.
    pub fn search(&mut self, query: &str, from: usize) {
        self.search += 1;
        let (id, pages) = (self.search, self.pages);
        let query = query.trim().to_owned();
        self.update(|q| {
            q.search = (!query.is_empty() && pages > 0).then(|| Search {
                id,
                query,
                pages: (from..pages).chain(0..from.min(pages)).collect(),
                found: 0,
            });
        });
    }

    pub fn print(&self, job: PrintJob) {
        let total = job.pages.len();
        self.update(|q| q.print = Some(ActivePrint { job, total }));
    }

    pub fn is_printing(&self) -> bool {
        self.shared.lock().print.is_some()
    }
}

/// Informa de una descarga en megabytes, solo cuando el número cambia.
fn in_megabytes<'t>(
    tools: &'t batch::Tools<'_>,
    what: &'static str,
) -> impl Fn(u64, u64) -> Result<(), String> + use<'t> {
    let last = Cell::new(usize::MAX);
    move |done, total| {
        tools.check()?;
        let done = (done >> 20) as usize;
        if last.replace(done) != done {
            (tools.report)(what, done, total.div_ceil(1 << 20) as usize);
        }
        Ok(())
    }
}

/// Variante de una familia de Google Fonts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontRequest {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
        self.update(|q| q.quit = true);
        // El proceso puede acabar antes que el hilo: la copia se borra desde aquí.
        let mut slot = self.shared.backup();
        slot.is_closed = true;
        slot.backup = None;
    }
}

enum Task {
    Open(DocId, Source),
    Backup,
    Render(Region),
    Text(usize),
    Elements(usize),
    Search { id: u32, query: String, page: Option<usize> },
    Change(Change),
    Thumb(Region),
    StartJob(JobRequest),
    JobStep,
    Print,
}

fn next_task(shared: &Shared) -> Option<Task> {
    let mut q = shared.lock();
    loop {
        if q.quit {
            return None;
        }
        // Una impresión en curso termina antes de cambiar de documento.
        if q.print.is_none()
            && let Some((id, source)) = q.open.take()
        {
            return Some(Task::Open(id, source));
        }
        if q.open.is_none() {
            if let Some(change) = q.changes.pop_front() {
                return Some(Task::Change(change));
            }
            if let Some(region) = q.renders.pop_front() {
                q.rendering = Some(region);
                return Some(Task::Render(region));
            }
            if let Some(page) = q.texts.pop_front() {
                return Some(Task::Text(page));
            }
            if let Some(s) = &mut q.search {
                let page = if s.found < MAX_HITS { s.pages.pop_front() } else { None };
                let task = Task::Search { id: s.id, query: s.query.clone(), page };
                if page.is_none() {
                    q.search = None;
                }
                return Some(task);
            }
            if let Some(region) = q.thumbs.pop_front() {
                return Some(Task::Thumb(region));
            }
            if let Some(page) = q.elements.pop_front() {
                return Some(Task::Elements(page));
            }
        }
        let left = q.backup_at.map(|at| at.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            q.backup_at = None;
            return Some(Task::Backup);
        }
        if q.print.is_some() {
            return Some(Task::Print);
        }
        if !q.job_active
            && let Some(job) = q.job.take()
        {
            q.job_active = true;
            shared.cancel.store(false, Ordering::Relaxed);
            return Some(Task::StartJob(job));
        }
        if q.job_running || !q.recognized.is_empty() {
            return Some(Task::JobStep);
        }
        const LOST: &str = "el hilo de la interfaz terminó de forma inesperada";
        q = match left {
            Some(left) => shared.ready.wait_timeout(q, left).expect(LOST).0,
            None => shared.ready.wait(q).expect(LOST),
        };
    }
}

type Publish = Arc<dyn Fn(DocId, Event) + Send + Sync>;

/// Copia del documento antes de un cambio.
struct Snapshot {
    data: Vec<u8>,
    version: u64,
}

/// Documento abierto con su historial.
struct Session {
    library: Library,
    /// `None` solo mientras se sustituye.
    doc: Option<Document>,
    path: PathBuf,
    password: Option<String>,
    /// La protección que lleva, para volver a ponerla al cambiar todo el contenido.
    lock: Option<Lock>,
    locked: bool,
    signatures: Vec<RawSignature>,
    /// Copia recuperada de la que salió: se borra cuando exista otra más reciente.
    orphan: Option<Orphan>,
    version: u64,
    next_version: u64,
    saved: u64,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Ya hay una copia previa a lo que se está escribiendo en un formulario.
    filling: bool,
}

impl Session {
    fn doc(&self) -> Result<&Document, String> {
        self.doc.as_ref().ok_or_else(|| "El documento no está disponible.".to_owned())
    }

    fn status(&self) -> Status {
        Status { dirty: self.version != self.saved, can_undo: !self.undo.is_empty(), can_redo: !self.redo.is_empty() }
    }

    fn snapshot(&self) -> Result<Snapshot, String> {
        let data = self.doc()?.to_bytes().map_err(|e| e.to_string())?;
        Ok(Snapshot { data, version: self.version })
    }

    /// Guarda lo pendiente en la carpeta de recuperación.
    fn back_up(&mut self, shared: &Shared) -> Result<(), String> {
        if !self.status().dirty {
            return Ok(());
        }
        let data = self.doc()?.to_bytes().map_err(|e| e.to_string())?;
        let mut slot = shared.backup();
        if slot.is_closed {
            return Ok(());
        }
        if slot.backup.is_none() {
            let folder = recovery::folder().ok_or("Falta la carpeta de datos del usuario.")?;
            slot.backup = Some(Backup::new(&folder, &self.path).map_err(|e| e.to_string())?);
        }
        if let Some(backup) = &slot.backup {
            backup.write(&data)?;
        }
        if let Some(orphan) = self.orphan.take() {
            orphan.discard();
        }
        Ok(())
    }

    fn redact(&mut self, marks: &[(usize, Rect)]) -> Result<(), String> {
        if self.locked {
            return Err(LOCKED.into());
        }
        if marks.is_empty() {
            return Err("No hay nada marcado para censurar.".into());
        }
        self.end_filling();
        let data = convert::redact(&self.library, self.doc()?, marks).map_err(|e| e.to_string())?;
        self.replace(data)
    }

    /// Cambia todo el contenido por otro sin contraseña; se puede deshacer.
    fn replace(&mut self, mut data: Vec<u8>) -> Result<(), String> {
        if self.locked {
            return Err(LOCKED.into());
        }
        let check = self.library.open_bytes(data.clone(), None).map_err(|e| e.to_string())?;
        if check.page_count() == 0 {
            return Err("El resultado quedaría sin páginas; no se cambió nada.".into());
        }
        drop(check);
        if let Some(lock) = &self.lock {
            data = crate::crypt::protect(&data, lock)?;
        }
        let before = self.snapshot()?;
        self.restore(data)?;
        self.remember(before);
        Ok(())
    }

    fn restore(&mut self, data: Vec<u8>) -> Result<(), String> {
        let doc = self.library.open_bytes(data, self.password.as_deref()).map_err(|e| e.to_string())?;
        self.doc = Some(doc);
        Ok(())
    }

    /// Guarda una copia previa en el historial y recorta lo más antiguo.
    fn remember(&mut self, before: Snapshot) {
        self.redo.clear();
        if before.data.len() > MAX_HISTORY / 2 {
            self.undo.clear();
        } else {
            self.undo.push(before);
        }
        while self.undo.iter().map(|s| s.data.len()).sum::<usize>() > MAX_HISTORY {
            self.undo.remove(0);
        }
        self.next_version += 1;
        self.version = self.next_version;
    }

    /// Ejecuta un cambio; si falla, el documento vuelve a como estaba.
    fn modify(&mut self, action: impl FnOnce(&Document) -> Result<(), PdfError>) -> Result<(), String> {
        if self.locked {
            return Err(LOCKED.into());
        }
        self.end_filling();
        let before = self.snapshot()?;
        match action(self.doc()?) {
            Ok(()) => {
                self.remember(before);
                Ok(())
            }
            Err(e) => {
                self.restore(before.data)?;
                Err(e.to_string())
            }
        }
    }

    fn step_history(&mut self, back: bool) -> Result<bool, String> {
        self.end_filling();
        let Some(target) = (if back { self.undo.pop() } else { self.redo.pop() }) else { return Ok(false) };
        let now = self.snapshot()?;
        if back { &mut self.redo } else { &mut self.undo }.push(now);
        self.version = target.version;
        self.restore(target.data)?;
        Ok(true)
    }

    /// Cierra el campo de formulario en uso para que lo escrito quede en el documento.
    fn end_filling(&mut self) {
        if let Some(doc) = &self.doc {
            doc.form_commit();
        }
        self.filling = false;
    }

    fn begin_filling(&mut self) -> Result<(), String> {
        if self.locked {
            return Err(LOCKED.into());
        }
        if !self.filling {
            let before = self.snapshot()?;
            self.remember(before);
            self.filling = true;
        }
        Ok(())
    }

    fn save(&mut self, path: PathBuf) -> Result<(), String> {
        self.end_filling();
        if self.locked {
            // Una copia exacta conserva la firma; reescribir el archivo la invalidaría.
            if path != self.path {
                fs::copy(&self.path, &path).map_err(|e| format!("No se pudo guardar la copia: {e}"))?;
                self.path = path;
            }
            return Ok(());
        }
        let password = self.password.as_deref();
        let data = convert::clean_bytes(&self.library, self.doc()?, password).map_err(|e| e.to_string())?;
        let count = self.doc()?.page_count();
        // Antes de tocar el original se comprueba que lo escrito se puede volver a abrir.
        let check = self.library.open_bytes(data.clone(), self.password.as_deref()).map_err(|e| e.to_string())?;
        if check.page_count() != count {
            return Err("La copia guardada no coincide con el documento; no se modificó el archivo.".into());
        }
        // Hay que soltar el archivo abierto para poder sustituirlo.
        self.doc = Some(check);
        convert::write_file(&path, &data)?;
        self.path = path;
        self.saved = self.version;
        if let Some(orphan) = self.orphan.take() {
            orphan.discard();
        }
        // Se vuelve a leer del disco para no tener el documento entero en memoria.
        if let Ok(doc) = self.library.open(&self.path, self.password.as_deref()) {
            self.doc = Some(doc);
        }
        Ok(())
    }
}

/// Reconocimiento en marcha: varias páginas a la vez, y se aplican todas juntas.
struct Ocr {
    /// Distingue este intento de otro anterior que falló o se canceló.
    attempt: u32,
    pending: VecDeque<usize>,
    running: usize,
    total: usize,
    words: Vec<(usize, Vec<OcrWord>)>,
}

enum Active {
    Job(Job),
    Ocr(Ocr),
}

fn run(shared: &Arc<Shared>, dll: &Path, ocr_folder: &Path, publish: &Publish) {
    let send = |doc, event| publish(doc, event);
    let mut library: Option<Library> = None;
    let mut current: Option<Session> = None;
    let mut active: Option<Active> = None;
    let mut id = 0;
    while let Some(task) = next_task(shared) {
        let is_background =
            matches!(task, Task::JobStep | Task::Thumb(_) | Task::Elements(_) | Task::Backup | Task::Print);
        let _turn = if is_background { pdfium::background_turn() } else { pdfium::turn() };
        match task {
            Task::Open(new_id, source) => {
                id = new_id;
                // Se cierra el anterior primero para no tener dos documentos en memoria.
                current = None;
                shared.lock().backup_at = None;
                shared.backup().backup = None;
                if matches!(active, Some(Active::Ocr(_))) {
                    active = None;
                    end_job(shared);
                }
                match open(&mut library, dll, source) {
                    Ok(session) => {
                        if let Ok(doc) = session.doc() {
                            let (sizes, outline, rights) = (doc.page_sizes(), doc.outline(), doc.rights());
                            send(id, Event::Opened { sizes, outline, locked: session.locked, rights });
                            if session.locked {
                                verify(session.signatures.clone(), &session.path, id, publish);
                            }
                            review(&session, id, publish);
                            if session.orphan.is_some() {
                                let (page, sizes) = (Some(0), doc.page_sizes());
                                send(id, Event::Changed { page, sizes, status: session.status() });
                                shared.lock().backup_at = Some(Instant::now());
                            }
                        }
                        current = Some(session);
                    }
                    Err(e) => send(id, Event::OpenFailed(e)),
                }
                continue;
            }
            Task::StartJob(JobRequest::Order(order)) => {
                if let Err(e) = start_order(order, current.as_mut(), shared, (dll, ocr_folder), id, publish) {
                    end_job(shared);
                    send(id, Event::Finished(Err(e)));
                }
                continue;
            }
            Task::StartJob(request) => {
                match start_job(request, &mut library, dll, current.as_mut()) {
                    Ok(job) => {
                        active = Some(job);
                        shared.lock().job_running = true;
                    }
                    Err(e) => {
                        end_job(shared);
                        send(id, Event::Finished(Err(e)));
                    }
                }
                continue;
            }
            Task::Backup => {
                if let Some(session) = &mut current
                    && let Err(e) = session.back_up(shared)
                {
                    crate::log::error("recuperación", &e);
                }
                continue;
            }
            Task::JobStep if shared.cancel.load(Ordering::Relaxed) && active.is_some() => {
                active = None;
                end_job(shared);
                let message = "Trabajo cancelado".to_owned();
                send(id, Event::Finished(Ok(Finished { message, path: PathBuf::new() })));
                continue;
            }
            Task::JobStep => {
                let result = match &mut active {
                    Some(Active::Job(job)) => job().map(|p| match p {
                        Progress::Working { done, total } => {
                            send(id, Event::Working { what: "Convirtiendo", done, total });
                            None
                        }
                        Progress::Done(finished) => Some(finished),
                    }),
                    Some(Active::Ocr(ocr)) => match &mut current {
                        Some(session) => ocr_step(ocr, session, shared, ocr_folder, id, publish),
                        None => Err("El documento se cerró.".into()),
                    },
                    None => {
                        // Resultados de un reconocimiento cancelado.
                        let mut q = shared.lock();
                        q.recognized.clear();
                        q.job_running = false;
                        continue;
                    }
                };
                if let Some(result) = result.transpose() {
                    active = None;
                    end_job(shared);
                    send(id, Event::Finished(result));
                }
                continue;
            }
            _ => {}
        }
        let Some(session) = &mut current else {
            // Trabajo sin documento: solo una impresión necesita cerrarse.
            shared.lock().print = None;
            continue;
        };
        if let Task::Change(change) = task {
            let is_ocr = matches!(active, Some(Active::Ocr(_)));
            let modifies = change.modifies();
            on_change(session, change, is_ocr, &|event| send(id, event));
            if session.status().dirty {
                shared.lock().backup_at.get_or_insert(Instant::now() + BACKUP_DELAY);
            } else {
                // Guardado o deshecho del todo: la copia ya no hace falta.
                shared.lock().backup_at = None;
                shared.backup().backup = None;
            }
            if modifies {
                send(id, Event::Settled);
            }
            continue;
        }
        let Some(doc) = &session.doc else { continue };
        match task {
            Task::Render(region) => {
                // Una página ilegible se muestra en blanco en vez de reintentarse sin fin.
                let pixels = doc
                    .render(region, Purpose::Screen)
                    .unwrap_or_else(|_| vec![0xFFFF_FFFF; region.w.max(0) as usize * region.h.max(0) as usize]);
                shared.lock().rendering = None;
                send(id, Event::Rendered { region, pixels });
            }
            Task::Thumb(region) => {
                if let Ok(pixels) = doc.render(region, Purpose::Screen) {
                    send(id, Event::Thumb { region, pixels });
                }
            }
            Task::Text(page) => {
                let text = doc.text(page).unwrap_or_default();
                let links = doc.links(page).unwrap_or_default();
                let annots = doc.annotations(page).unwrap_or_default();
                send(id, Event::Text { page, text, links, annots });
            }
            Task::Elements(page) => {
                let annots = doc.annotations(page).unwrap_or_default();
                send(id, Event::Elements { page, annots });
            }
            Task::Search { id: search, page: None, .. } => send(id, Event::SearchDone { search }),
            Task::Search { id: search, query, page: Some(page) } => {
                let text = doc.text(page).unwrap_or_default();
                let hits: Vec<_> = text.find(&query).into_iter().map(|(a, b)| text.rects(a, b)).collect();
                if !hits.is_empty() {
                    if let Some(s) = shared.lock().search.as_mut().filter(|s| s.id == search) {
                        s.found += hits.len();
                    }
                    send(id, Event::Hits { search, page, hits });
                }
            }
            Task::Print => print_step(shared, doc, &|event| send(id, event)),
            Task::Open(..) | Task::StartJob(_) | Task::JobStep | Task::Change(_) | Task::Backup => {}
        }
    }
    // Cerrar documentos también usa PDFium.
    let _turn = pdfium::turn();
    drop((active, current, library));
}

fn load<'l>(library: &'l mut Option<Library>, dll: &Path) -> Result<&'l Library, PdfError> {
    let loaded = match library.take() {
        Some(l) => l,
        None => Library::load(dll)?,
    };
    Ok(library.insert(loaded))
}

fn open(
    library: &mut Option<Library>,
    dll: &Path,
    Source { path, password, orphan }: Source,
) -> Result<Session, PdfError> {
    let library = load(library, dll)?.clone();
    let doc = match &orphan {
        Some(orphan) => {
            let data = fs::read(&orphan.pdf).map_err(|e| PdfError::Read(e.to_string()))?;
            library.open_bytes(data, password.as_deref())?
        }
        None => library.open(&path, password.as_deref())?,
    };
    if doc.page_count() == 0 {
        return Err(PdfError::Invalid);
    }
    // Un documento firmado nunca se modifica, así que una copia recuperada no lo está.
    let signatures = if orphan.is_some() { Vec::new() } else { signature::in_document(&doc, &path) };
    // Una copia recuperada conserva la protección del original.
    let lock = found_lock(&library, &doc, password.as_deref());
    Ok(Session {
        library,
        doc: Some(doc),
        path,
        password,
        lock,
        locked: !signatures.is_empty(),
        signatures,
        // Lo recuperado está sin guardar.
        version: u64::from(orphan.is_some()),
        next_version: u64::from(orphan.is_some()),
        orphan,
        saved: 0,
        undo: Vec::new(),
        redo: Vec::new(),
        filling: false,
    })
}

/// Protección de un documento recién abierto con esa contraseña.
fn found_lock(library: &Library, doc: &Document, password: Option<&str>) -> Option<Lock> {
    let password = password.unwrap_or_default().to_owned();
    let rights = doc.reader_rights();
    if rights == Rights::ALL {
        return (!password.is_empty()).then(|| Lock { open: password.clone(), owner: password, rights });
    }
    if doc.rights() == Rights::ALL {
        // Es la contraseña de permisos; si además hace falta otra para abrirlo, no hay forma de saber cuál es.
        let is_free = doc.to_bytes().is_ok_and(|data| library.open_bytes(data, None).is_ok());
        return Some(Lock { open: if is_free { String::new() } else { password.clone() }, owner: password, rights });
    }
    // Sin conocer la contraseña de permisos, en lo que se cree nadie podrá levantar las restricciones.
    let owner = crate::crypt::random_token().ok()?;
    Some(Lock { open: password, owner, rights })
}

/// Comprueba las firmas en otro hilo: Windows puede tardar en construir la cadena de confianza.
/// Después pregunta por Internet si el certificado fue anulado, sin hacer esperar lo demás.
fn verify(raw: Vec<RawSignature>, path: &Path, id: DocId, publish: &Publish) {
    let (path, publish) = (path.to_owned(), Arc::clone(publish));
    thread::spawn(move || {
        let file = fs::read(path).unwrap_or_default();
        let mut found: Vec<Signature> = raw.iter().map(|r| signature::verify(r, &file)).collect();
        // A quien Windows no conoce se le busca en la lista oficial, que puede haber que descargar.
        let is_known = |s: &Signature| s.trust != Trust::UnknownIssuer && s.clock.as_ref().is_none_or(|c| c.is_trusted);
        if !found.iter().all(|s| s.integrity == Integrity::Broken || is_known(s)) {
            publish(id, Event::Signatures(found, raw.clone()));
            let list = TrustList::current();
            found = raw.iter().map(|r| signature::verify_with(r, &file, &list)).collect();
        }
        let ask: Vec<usize> = (0..found.len()).filter(|&i| found[i].revocation == Revocation::Pending).collect();
        publish(id, Event::Signatures(found, raw.clone()));
        for i in ask {
            publish(id, Event::Revocation(i, signature::revocation(&raw[i], &file)));
        }
    });
}

/// Busca contenido peligroso en otro hilo. Un archivo enorme se revisa solo si alguien lo pide.
fn review(session: &Session, id: DocId, publish: &Publish) {
    const MAX_FILE: u64 = 100 << 20;
    /// Quitar la contraseña ocupa al hilo del documento.
    const MAX_LOCKED: u64 = 20 << 20;
    let is_plain = session.password.is_none() && session.orphan.is_none();
    let size = fs::metadata(&session.path).map_or(0, |m| m.len());
    if size > if is_plain { MAX_FILE } else { MAX_LOCKED } {
        return;
    }
    let ready = if is_plain { None } else { session.doc().ok().and_then(|d| d.to_bytes_unlocked().ok()) };
    let (path, publish) = (session.path.clone(), Arc::clone(publish));
    thread::spawn(move || {
        let Some(data) = ready.or_else(|| fs::read(path).ok()) else { return };
        // Si la estructura está dañada, el propio visor ya hizo lo que pudo: no hay nada que afirmar.
        if let Ok(found) = threats::scan(&data)
            && !found.is_empty()
        {
            publish(id, Event::Threats(found, false));
        }
    });
}

fn end_job(shared: &Shared) {
    let mut q = shared.lock();
    q.job_active = false;
    q.job_running = false;
    q.recognized.clear();
}

fn start_job(
    request: JobRequest,
    library: &mut Option<Library>,
    dll: &Path,
    session: Option<&mut Session>,
) -> Result<Active, String> {
    let library = load(library, dll).map_err(|e| e.to_string())?;
    let session = session.ok_or("Abre primero un documento.");
    match request {
        JobRequest::Combine(inputs, output, temps) => {
            let mut job = convert::combine(library, inputs, output)?;
            Ok(Active::Job(Box::new(move || {
                let _alive = &temps;
                job()
            })))
        }
        JobRequest::Compare(old, output, look) => {
            let session = session?;
            session.end_filling();
            let password = session.password.as_deref();
            crate::compare::compare(library, session.doc()?, password, &old, output, look).map(Active::Job)
        }
        JobRequest::Export(kind, output) => {
            let session = session?;
            session.end_filling();
            convert::export(library, session.doc()?, session.password.as_deref(), kind, output).map(Active::Job)
        }
        JobRequest::Order(_) => Err("El encargo no empezó.".into()),
        JobRequest::Ocr => {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let session = session?;
            if session.locked {
                return Err(LOCKED.into());
            }
            let doc = session.doc()?;
            let pending: VecDeque<usize> =
                (0..doc.page_count()).filter(|&p| doc.text(p).map_or(0, |t| t.chars.len()) < MIN_CHARS).collect();
            if pending.is_empty() {
                return Err("Todas las páginas ya tienen texto que se puede buscar y copiar.".into());
            }
            let attempt = NEXT.fetch_add(1, Ordering::Relaxed);
            Ok(Active::Ocr(Ocr { attempt, total: pending.len(), pending, running: 0, words: Vec::new() }))
        }
    }
}

/// Saca una copia del documento y trabaja con ella en otro hilo.
fn start_order(
    order: Order,
    session: Option<&mut Session>,
    shared: &Arc<Shared>,
    (dll, ocr): (&Path, &Path),
    id: DocId,
    publish: &Publish,
) -> Result<(), String> {
    let session = session.ok_or("Abre primero un documento.")?;
    session.end_filling();
    let data = if session.locked && matches!(order, Order::Make(Make::Signed(_) | Make::Validation(..), _)) {
        // Las firmas que ya tiene solo valen con el archivo tal cual.
        fs::read(&session.path).map_err(|e| format!("No se pudo leer el documento: {e}"))?
    } else {
        session.doc()?.to_bytes_unlocked().map_err(|e| e.to_string())?
    };
    let size = fs::metadata(&session.path).map_or(data.len() as u64, |m| m.len());
    let (copy, version) = (Copy { data, lock: session.lock.clone(), is_signed: session.locked, size }, session.version);
    let (dll, ocr) = (dll.to_owned(), ocr.to_owned());
    let (shared, publish) = (Arc::clone(shared), Arc::clone(publish));
    thread::spawn(move || {
        let is_estimate = order == Order::Estimate;
        let report = |what, done, total| publish(id, Event::Working { what, done, total });
        let tools = batch::Tools { dll: &dll, ocr: &ocr, cancel: &shared.cancel, report: &report };
        if let Order::Consult(question) = &order {
            let say = |text| publish(id, Event::Answer(text));
            let result = crate::assistant::run(&tools, copy.data, question, &say);
            shared.lock().job_active = false;
            shared.ready.notify_one();
            publish(id, Event::Answered(result));
            return;
        }
        let result = orders::run(&tools, copy, order);
        let mut q = shared.lock();
        q.job_active = false;
        let event = match result {
            Ok(Outcome::Replace(data, message)) => {
                if q.current == id {
                    q.changes.push_back(Change::Replace { version, data, message });
                }
                None
            }
            Ok(Outcome::Finished(finished)) => Some(Event::Finished(Ok(finished))),
            Ok(Outcome::Details(ask, details)) => Some(Event::Details(ask, details)),
            Ok(Outcome::Threats(found)) => Some(Event::Threats(found, true)),
            Ok(Outcome::Comments(found)) => Some(Event::Comments(found)),
            Ok(Outcome::Text(text)) => Some(Event::Handwriting(text)),
            Ok(Outcome::Numbering(report)) => Some(Event::Numbering(report)),
            Ok(Outcome::Estimates(sizes)) => Some(Event::Estimates(Ok(sizes))),
            Err(e) if is_estimate => Some(Event::Estimates(Err(e))),
            Err(e) => Some(Event::Finished(Err(e))),
        };
        drop(q);
        shared.ready.notify_one();
        if let Some(event) = event {
            publish(id, event);
        }
    });
    Ok(())
}

/// Recoge lo reconocido y lanza más páginas. Termina cuando están todas.
fn ocr_step(
    ocr: &mut Ocr,
    session: &mut Session,
    shared: &Arc<Shared>,
    folder: &Path,
    id: DocId,
    publish: &Publish,
) -> Result<Option<Finished>, String> {
    let ready = std::mem::take(&mut shared.lock().recognized);
    for r in ready.into_iter().filter(|r| r.attempt == ocr.attempt) {
        ocr.running -= 1;
        ocr.words.push((r.page, r.words?));
    }
    publish(id, Event::Working { what: "Reconociendo texto", done: ocr.words.len(), total: ocr.total });
    if ocr.words.len() == ocr.total {
        let found: usize = ocr.words.iter().map(|w| w.1.len()).sum();
        if found == 0 {
            return Err("No se encontró texto en las páginas.".into());
        }
        session.modify(|doc| ocr.words.iter().try_for_each(|(page, words)| doc.add_ocr(*page, words)))?;
        publish(id, Event::Changed { page: None, sizes: session.doc()?.page_sizes(), status: session.status() });
        let message = format!("Se reconocieron {found} palabras. Ya puedes buscar y copiar");
        return Ok(Some(Finished { message, path: PathBuf::new() }));
    }
    let limit = crate::ocr::parallel();
    if ocr.running < limit
        && let Some(page) = ocr.pending.pop_front()
    {
        let doc = session.doc()?;
        let region = doc.region_at(page, crate::ocr::DPI).map_err(|e| e.to_string())?;
        let pixels = doc.render(region, Purpose::Print).map_err(|e| e.to_string())?;
        ocr.running += 1;
        let (shared, folder, attempt) = (Arc::clone(shared), folder.to_owned(), ocr.attempt);
        thread::spawn(move || {
            let words = crate::ocr::recognize(&folder, &pixels, region.w as usize, region.h as usize);
            shared.lock().recognized.push(Recognized { attempt, page, words });
            shared.ready.notify_one();
        });
    }
    // Con el cupo lleno se espera a que termine una página, sin dar vueltas en vacío.
    shared.lock().job_running = ocr.running < limit && !ocr.pending.is_empty();
    Ok(None)
}

fn on_change(session: &mut Session, change: Change, is_ocr: bool, send: &dyn Fn(Event)) {
    if is_ocr && change.modifies() {
        send(Event::ChangeFailed("Espera a que termine el reconocimiento de texto.".into()));
        return;
    }
    // `Some(página)` indica qué hay que volver a dibujar.
    let result: Result<Option<Option<usize>>, String> = match change {
        Change::Edit(edits) => {
            let mut pages = edits.iter().map(Edit::page);
            let first = pages.next().flatten();
            let page = first.filter(|_| pages.all(|p| p == first));
            session.modify(|doc| edits.iter().try_for_each(|e| doc.apply(e))).map(|()| Some(page))
        }
        Change::EditVersion(version, _) if version != session.version => {
            Err("El documento cambió mientras tanto. Vuelve a hacer clic en la línea.".into())
        }
        Change::EditVersion(_, edit) => session.modify(|doc| doc.apply(&edit)).map(|()| Some(edit.page())),
        Change::Redact(marks) => session.redact(&marks).map(|()| Some(None)),
        Change::Replace { version, data, message } => {
            let result = if version == session.version {
                session.replace(data)
            } else {
                Err("El documento cambió mientras tanto y no se aplicó. Vuelve a intentarlo.".into())
            };
            match result {
                Ok(()) => {
                    send(Event::Outline(session.doc().map(Document::outline).unwrap_or_default()));
                    send(Event::Finished(Ok(Finished { message, path: PathBuf::new() })));
                    Ok(Some(None))
                }
                Err(e) => {
                    send(Event::Finished(Err(e)));
                    Ok(None)
                }
            }
        }
        Change::ReplaceText { find, with, exact } => {
            let mut counts = (0, 0);
            let result = session.modify(|doc| {
                counts = doc.replace_text(&find, &with, exact)?;
                match counts {
                    (_, 1..) => Ok(()),
                    // Sin cambios no debe quedar nada que deshacer.
                    (0, _) => Err(PdfError::Edit(format!("No se encontró «{find}»"))),
                    _ => Err(PdfError::Edit("Lo encontrado está partido entre líneas y no se puede cambiar".into())),
                }
            });
            result.map(|()| {
                send(Event::Replaced(counts.0, counts.1));
                Some(None)
            })
        }
        Change::FindPersonal => session.doc().and_then(|doc| personal(&session.library, doc)).map(|found| {
            send(Event::Personal(found));
            None
        }),
        Change::Erase { page, at } => {
            let found = session.doc().and_then(|d| d.annotations(page).map_err(|e| e.to_string()));
            match found.map(|a| a.into_iter().rev().find(|a| a.rect.contains(at.0, at.1))) {
                Ok(Some(a)) => {
                    let edit = Edit::Delete { page, target: Target::Annot(a.index) };
                    session.modify(|doc| doc.apply(&edit)).map(|()| Some(Some(page)))
                }
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            }
        }
        Change::Undo | Change::Redo => session.step_history(matches!(change, Change::Undo)).map(|done| {
            send(Event::Outline(session.doc().map(Document::outline).unwrap_or_default()));
            done.then_some(None)
        }),
        Change::FormClick { page, at } => form_click(session, page, at).map(|hit| {
            send(Event::FormFocus(hit));
            Some(Some(page))
        }),
        Change::FormChar { page, c } => session
            .begin_filling()
            .and_then(|()| session.doc()?.form_char(page, c).map_err(|e| e.to_string()))
            .map(|()| Some(Some(page))),
        Change::FormKey { page, key } => session
            .begin_filling()
            .and_then(|()| session.doc()?.form_key(page, key).map_err(|e| e.to_string()))
            .map(|()| Some(Some(page))),
        Change::Save(path) => {
            let result = session.save(path);
            send(Event::Saved(result.map(|()| (session.path.clone(), session.status()))));
            Ok(None)
        }
        Change::Pick { page, at } => {
            let found = session.doc().ok().filter(|_| !session.locked).and_then(|d| d.pick(page, at).ok().flatten());
            let info = found.and_then(|(target, _)| match target {
                Target::Annot(i) => session.doc().ok()?.annotations(page).ok()?.into_iter().find(|a| a.index == i),
                Target::Object(_) => None,
            });
            let is_text = matches!((found, session.doc()), (Some((Target::Object(i), _)), Ok(d)) if d.is_text(page, i));
            send(Event::Picked { page, found, info, is_text });
            Ok(None)
        }
        Change::Select { page, annot } => {
            let all = session.doc().ok().filter(|_| !session.locked).and_then(|d| d.annotations(page).ok());
            let info = all.and_then(|a| a.into_iter().rfind(|a| annot.is_none_or(|i| a.index == i)));
            let found = info.as_ref().map(|a| (Target::Annot(a.index), a.rect));
            send(Event::Picked { page, found, info, is_text: false });
            Ok(None)
        }
        Change::Grab { page, annot } => {
            session.doc().and_then(|d| d.annot_image(page, annot).map_err(|e| e.to_string())).map(|image| {
                send(Event::Grabbed { page, annot, image });
                None
            })
        }
        Change::Snapshot(page, rect, turns) => {
            /// Se ve bien impresa y pegada en otro documento.
            const DPI: f64 = 300.0;
            let draw = |d: &Document| {
                let all = d.region_at(page, DPI)?;
                let full = if turns % 2 == 1 { (all.full.1, all.full.0) } else { all.full };
                let (r, (w, h)) = (rect.rotated(turns), (full.0 as f32, full.1 as f32));
                let (x, y) = ((r.x0.max(0.0) * w) as i32, (r.y0.max(0.0) * h) as i32);
                let (right, bottom) = ((r.x1.min(1.0) * w).ceil() as i32, (r.y1.min(1.0) * h).ceil() as i32);
                let (w, h) = ((right - x).max(1), (bottom - y).max(1));
                let zone = Region { page, full, x, y, w, h, rotation: turns };
                Ok((w, h, d.render(zone, Purpose::Print)?))
            };
            session.doc().and_then(|d| draw(d).map_err(|e: crate::pdfium::PdfError| e.to_string())).map(
                |(w, h, pixels)| {
                    send(Event::Snapshot(w, h, pixels));
                    None
                },
            )
        }
        Change::Line { page, index } => {
            session.doc().and_then(|d| d.line_info(page, index).map_err(|e| e.to_string())).map(|line| {
                send(Event::Line(line, None, session.version));
                None
            })
        }
        Change::Paragraph { page, index, at } => {
            let find = |d: &Document| {
                let unit = crate::relayout::paragraph_at(d, page, at)?;
                let line = d.line_info(page, index).map_err(|e| e.to_string())?;
                // De la línea se aprovecha la fuente; lo demás es del párrafo entero.
                let (rect, text, style) = (unit.rect, unit.text.clone(), unit.style.clone());
                Ok((LineInfo { rect, text, style, ..line }, unit))
            };
            session.doc().and_then(find).map(|(line, unit)| {
                send(Event::Line(line, Some(unit), session.version));
                None
            })
        }
    };
    match result {
        Ok(Some(page)) => {
            let sizes = session.doc().map(Document::page_sizes).unwrap_or_default();
            send(Event::Changed { page, sizes, status: session.status() });
        }
        Ok(None) => {}
        Err(e) => {
            // El cambio pudo restaurar una copia: se redibuja por si acaso.
            send(Event::ChangeFailed(e));
        }
    }
}

/// Zonas de cada página que parecen datos personales.
///
/// Se buscan en una copia con las anotaciones y los campos fijados: su contenido no forma parte del
/// texto de la página, pero se ve igual.
fn personal(library: &Library, doc: &Document) -> Result<Vec<(usize, Rect)>, String> {
    const KINDS: [Personal; 3] = [Personal::Dni, Personal::Phone, Personal::Email];
    let error = |e: PdfError| e.to_string();
    let flat = library.open_bytes(doc.to_bytes_unlocked().map_err(error)?, None).map_err(error)?;
    flat.apply(&Edit::Flatten).map_err(error)?;
    let mut found = Vec::new();
    for page in 0..doc.page_count() {
        // El texto de una nota solo se lee al abrirla: se señala la nota entera.
        for note in doc.annotations(page).map_err(error)?.into_iter().filter(|a| a.is_note) {
            let text = PageText::plain(&note.contents);
            if KINDS.iter().any(|k| !text.find_personal(*k).is_empty()) {
                found.push((page, note.rect));
            }
        }
        let text = flat.text(page).map_err(error)?;
        for kind in KINDS {
            for (a, b) in text.find_personal(kind) {
                found.extend(text.rects(a, b).into_iter().map(|r| (page, r)));
            }
        }
    }
    Ok(found)
}

/// Pulsa un campo. Una casilla cambia con el propio clic, así que se guarda la copia previa.
fn form_click(session: &mut Session, page: usize, at: (f32, f32)) -> Result<bool, String> {
    let error = |e: PdfError| e.to_string();
    if !session.doc()?.form_at(page, at).map_err(error)? {
        session.end_filling();
        return Ok(false);
    }
    if session.locked {
        return Err(LOCKED.into());
    }
    session.end_filling();
    let before = session.snapshot()?;
    let hit = session.doc()?.form_click(page, at).map_err(error)?;
    if session.doc()?.to_bytes().map_err(error)? != before.data {
        session.remember(before);
    }
    Ok(hit)
}

/// Imprime una sola página y cede el turno.
fn print_step(shared: &Shared, doc: &Document, send: &dyn Fn(Event)) {
    // La interfaz no toca un trabajo en curso, así que puede sacarse mientras se dibuja.
    let (page, printer) = {
        let mut q = shared.lock();
        let Some(active) = &mut q.print else { return };
        (active.job.pages.next(), active.job.printer.clone())
    };
    let result = match page {
        Some(page) => printer.page(doc, page).map(|()| false),
        None => printer.finish().map(|()| true),
    };
    match result {
        Ok(false) => {
            if let Some(active) = &shared.lock().print {
                send(Event::Printing { done: active.total - active.job.pages.len(), total: active.total });
            }
        }
        Ok(true) => {
            shared.lock().print = None;
            send(Event::Printed(Ok(())));
        }
        Err(e) => {
            printer.abort();
            shared.lock().print = None;
            send(Event::Printed(Err(e)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::LinkTarget;

    const TIMEOUT: Duration = Duration::from_secs(30);

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    fn worker() -> Worker {
        Worker::spawn(root().join("vendor/pdfium/pdfium.dll"), root().join("vendor/ocr"), || {})
    }

    fn fixture(name: &str) -> PathBuf {
        root().join("tests/fixtures").join(name)
    }

    /// Espera el primer evento que acepte `pick`.
    fn wait<T>(w: &Worker, mut pick: impl FnMut(Event) -> Option<T>) -> T {
        let end = Instant::now() + TIMEOUT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let (_, event) = w.events.recv_timeout(left).expect("el evento esperado no llegó");
            if let Some(v) = pick(event) {
                return v;
            }
        }
    }

    fn open(w: &mut Worker, path: PathBuf, password: Option<&str>) -> Result<Vec<(f32, f32)>, PdfError> {
        w.open(Source { path, password: password.map(str::to_owned), orphan: None });
        let result = wait(w, |e| match e {
            Event::Opened { sizes, .. } => Some(Ok(sizes)),
            Event::OpenFailed(e) => Some(Err(e)),
            _ => None,
        });
        if let Ok(sizes) = &result {
            w.set_page_count(sizes.len());
        }
        result
    }

    #[test]
    fn opens_renders_searches_and_reports_errors() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        let sizes = open(&mut w, fixture("basico.pdf"), None).expect("el PDF es válido");
        assert_eq!(sizes.len(), 3);
        assert!(sizes[1].0 > sizes[1].1, "la página 2 lleva /Rotate 90 y debe verse apaisada");

        // La zona parcial debe coincidir con el recorte de la página completa.
        let whole = Region { page: 0, full: (595, 842), x: 0, y: 0, w: 595, h: 842, rotation: 0 };
        let part = Region { x: 60, y: 40, w: 200, h: 100, ..whole };
        w.render(vec![whole, part]);
        let mut images = Vec::new();
        while images.len() < 2 {
            images.push(wait(&w, |e| match e {
                Event::Rendered { pixels, .. } => Some(pixels),
                _ => None,
            }));
        }
        assert!(images[0].iter().any(|p| p & 0xFF_FFFF == 0), "la página debe tener texto negro");
        // El campo de formulario tiene fondo celeste y texto: no puede quedar en blanco.
        let field: Vec<u32> = (192..210).flat_map(|y| images[0][y * 595 + 75..][..180].to_vec()).collect();
        assert!(field.iter().all(|p| p & 0xFF_FFFF != 0xFF_FFFF), "falta el fondo del campo");
        assert!(field.iter().any(|p| p & 0xFF < 0x60), "falta el texto del campo");
        let crop: Vec<u32> = (40..140).flat_map(|y| images[0][y * 595 + 60..][..200].to_vec()).collect();
        let different = crop.iter().zip(&images[1]).filter(|(a, b)| a != b).count();
        assert!(different < crop.len() / 100, "difieren {different} píxeles");

        w.text(0);
        let (text, links) = wait(&w, |e| match e {
            Event::Text { text, links, .. } => Some((text, links)),
            _ => None,
        });
        assert!(text.slice(0, usize::MAX - 1).contains("Análisis clínico"));
        let targets: Vec<_> = links.iter().map(|l| l.target.clone()).collect();
        assert!(targets.contains(&LinkTarget::Uri("https://example.com/".into())), "{targets:?}");
        assert!(targets.contains(&LinkTarget::Page(2)), "{targets:?}");

        // El resultado cae sobre el texto también en la página girada.
        w.search("analisis", 1);
        let mut pages = Vec::new();
        wait(&w, |e| match e {
            Event::Hits { page, hits, .. } => {
                let r = hits[0][0];
                assert!(!r.is_empty() && r.x0 >= 0.0 && r.y1 <= 1.0, "{r:?}");
                if page == 1 {
                    assert!(r.y1 < 0.3 && r.x1 - r.x0 > r.y1 - r.y0, "{r:?}");
                }
                pages.push(page);
                None
            }
            Event::SearchDone { .. } => Some(()),
            _ => None,
        });
        assert_eq!(pages, [1, 2, 0]);

        assert_eq!(open(&mut w, fixture("clave.pdf"), None), Err(PdfError::Password));
        assert_eq!(open(&mut w, fixture("clave.pdf"), Some("mala")), Err(PdfError::Password));
        assert_eq!(open(&mut w, fixture("clave.pdf"), Some("secreta")).map(|s| s.len()), Ok(3));
        assert_eq!(open(&mut w, root().join("Cargo.toml"), None), Err(PdfError::Invalid));
        assert!(matches!(open(&mut w, fixture("no-existe.pdf"), None), Err(PdfError::Read(_))));
    }

    fn changed(w: &Worker) -> Result<(Option<usize>, Status), String> {
        wait(w, |e| match e {
            Event::Changed { page, status, .. } => Some(Ok((page, status))),
            Event::ChangeFailed(e) => Some(Err(e)),
            _ => None,
        })
    }

    fn finished(w: &Worker) -> Result<Finished, String> {
        wait(w, |e| if let Event::Finished(r) = e { Some(r) } else { None })
    }

    fn temp(name: &str) -> PathBuf {
        env::temp_dir().join(format!("rustpdf-{}-{name}", process::id()))
    }

    #[test]
    fn selects_lists_and_reads_what_was_inserted() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        open(&mut w, fixture("basico.pdf"), None).expect("el PDF es válido");
        let count = |w: &Worker| {
            w.elements([0]);
            wait(w, |e| if let Event::Elements { page: 0, annots } = e { Some(annots.len()) } else { None })
        };
        let before = count(&w);
        let image = Image::Pixels { data: [0, 0, 255, 255].repeat(900 * 600), width: 900, height: 600 };
        let rect = Rect { x0: 0.6, y0: 0.6, x1: 0.8, y1: 0.7 };
        w.edit(Edit::Image { page: 0, rect, image });
        w.change(Change::Select { page: 0, annot: None });
        let picked = |e| if let Event::Picked { found, info, .. } = e { Some(found.zip(info)) } else { None };
        let ((target, _), info) = wait(&w, picked).expect("queda elegida la última");
        assert_eq!((target, info.kind), (Target::Annot(info.index), crate::pdfium::IMAGE));
        assert_eq!(count(&w), before + 1);
        w.change(Change::Grab { page: 0, annot: info.index });
        let width = wait(&w, |e| if let Event::Grabbed { image, .. } = e { Some(image.size().0) } else { None });
        assert!(width.abs_diff(900) <= 2, "volver a editarla no le quita resolución: {width}");
        w.change(Change::Select { page: 0, annot: Some(999) });
        assert!(wait(&w, picked).is_none());
    }

    #[test]
    fn edits_undoes_and_saves() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        let path = temp("editar.pdf");
        fs::copy(fixture("basico.pdf"), &path).expect("se copia");
        open(&mut w, path.clone(), None).expect("el PDF es válido");
        w.edit(Edit::InsertBlank { at: 0 });
        w.edit(Edit::NumberPages(crate::pdfium::Numbers::default()));
        assert_eq!(changed(&w), Ok((None, Status { dirty: true, can_undo: true, can_redo: false })));
        changed(&w).expect("numera");
        w.change(Change::Undo);
        assert_eq!(changed(&w), Ok((None, Status { dirty: true, can_undo: true, can_redo: true })));
        w.change(Change::Undo);
        assert_eq!(changed(&w), Ok((None, Status { dirty: false, can_undo: false, can_redo: true })));
        w.change(Change::Redo);
        changed(&w).expect("rehace");
        // Un cambio imposible no estropea el documento.
        w.edit(Edit::DeletePages(vec![0, 1, 2, 3]));
        assert!(changed(&w).is_err());
        // Escribir en un campo es un solo paso de deshacer.
        w.change(Change::FormClick { page: 1, at: (0.35, 0.239) });
        assert!(wait(&w, |e| if let Event::FormFocus(f) = e { Some(f) } else { None }));
        changed(&w).expect("se dibuja el campo");
        for c in "ZQ".chars() {
            w.change(Change::FormChar { page: 1, c: c as u32 });
            changed(&w).expect("escribe");
            // Leer otra página no debe quitarle el teclado al campo.
            w.text(2);
            wait(&w, |e| matches!(e, Event::Text { .. }).then_some(()));
        }
        w.change(Change::Save(path.clone()));
        let (_, status) = wait(&w, |e| if let Event::Saved(r) = e { Some(r) } else { None }).expect("se guarda");
        assert!(!status.dirty && status.can_undo);
        let saved = fs::read(&path).expect("se lee");
        assert!(
            saved.windows(2).any(|p| p == b"ZQ") || saved.windows(4).any(|p| p == b"\0Z\0Q"),
            "se guarda lo escrito"
        );
        w.change(Change::Undo);
        assert!(changed(&w).expect("deshace").1.dirty, "deshacer tras guardar deja cambios pendientes");
        assert_eq!(open(&mut w, path.clone(), None).map(|s| s.len()), Ok(4));
        drop(w);
        thread::sleep(Duration::from_millis(100));
        fs::remove_file(&path).expect("se limpia");
    }

    #[test]
    fn saves_protected_files_with_their_password() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        open(&mut w, fixture("clave.pdf"), Some("secreta")).expect("se abre");
        w.edit(Edit::InsertBlank { at: 0 });
        changed(&w).expect("inserta");
        w.change(Change::Undo);
        changed(&w).expect("deshace");
        w.change(Change::Redo);
        changed(&w).expect("rehace");
        let copy = temp("clave.pdf");
        w.change(Change::Save(copy.clone()));
        wait(&w, |e| if let Event::Saved(r) = e { Some(r) } else { None }).expect("se guarda");
        assert_eq!(open(&mut w, copy.clone(), None), Err(PdfError::Password), "la copia debe seguir protegida");
        assert_eq!(open(&mut w, copy.clone(), Some("secreta")).map(|s| s.len()), Ok(4));
        drop(w);
        thread::sleep(Duration::from_millis(100));
        fs::remove_file(&copy).expect("se limpia");
    }

    /// Lo que se borra no debe quedar oculto dentro del archivo guardado.
    #[test]
    fn deleted_pages_leave_no_trace() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        let (one, copy) = (temp("marcada.pdf"), temp("sin-pagina.pdf"));
        open(&mut w, fixture("basico.pdf"), None).expect("el PDF es válido");
        let size = |p: &PathBuf| fs::metadata(p).expect("existe").len();
        let saved = |w: &Worker| wait(w, |e| if let Event::Saved(r) = e { Some(r) } else { None }).expect("se guarda");
        let noise =
            (0..300 * 300u32).flat_map(|i| (i.wrapping_mul(2_654_435_761) | 0xFF00_0000).to_le_bytes()).collect();
        let image = crate::pdfium::Image::Pixels { data: noise, width: 300, height: 300 };
        w.edit(Edit::Image { page: 2, rect: Rect { x0: 0.1, y0: 0.1, x1: 0.5, y1: 0.4 }, image });
        changed(&w).expect("inserta");
        w.change(Change::Save(one.clone()));
        saved(&w);
        w.edit(Edit::DeletePages(vec![2]));
        changed(&w).expect("elimina");
        w.change(Change::Save(copy.clone()));
        saved(&w);
        assert!(size(&copy) + 100_000 < size(&one), "{} → {}", size(&one), size(&copy));
        drop(w);
        thread::sleep(Duration::from_millis(100));
        for f in [one, copy] {
            fs::remove_file(f).expect("se limpia");
        }
    }

    #[test]
    fn redacts_and_keeps_the_password() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        open(&mut w, fixture("clave.pdf"), Some("secreta")).expect("se abre");
        w.change(Change::Redact(vec![(0, Rect { x0: 0.0, y0: 0.0, x1: 1.0, y1: 0.5 })]));
        assert!(w.has_pending());
        assert!(changed(&w).expect("censura").1.dirty);
        wait(&w, |e| matches!(e, Event::Settled).then(|| w.settle()));
        assert!(!w.has_pending());
        let copy = temp("censurado.pdf");
        w.change(Change::Save(copy.clone()));
        wait(&w, |e| if let Event::Saved(r) = e { Some(r) } else { None }).expect("se guarda");
        assert_eq!(open(&mut w, copy.clone(), None), Err(PdfError::Password), "sigue pidiendo la contraseña");
        open(&mut w, copy.clone(), Some("secreta")).expect("se abre");
        w.text(0);
        let text = wait(&w, |e| if let Event::Text { text, .. } = e { Some(text) } else { None });
        let text = text.slice(0, usize::MAX - 1);
        assert!(!text.contains("clínico") && text.contains("Línea 20"), "{text}");
        drop(w);
        thread::sleep(Duration::from_millis(100));
        fs::remove_file(&copy).expect("se limpia");
    }

    #[test]
    fn suggests_personal_data() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        open(&mut w, fixture("basico.pdf"), None).expect("se abre");
        let style = crate::pdfium::TextStyle {
            family: crate::pdfium::Family::Sans,
            bold: false,
            italic: false,
            size: 11.0,
            color: crate::pdfium::Rgb(0, 0, 0),
        };
        let lines = vec!["DNI 12345678 correo a.b@ejemplo.pe".to_owned()];
        w.edit(Edit::Text { page: 1, at: (0.1, 0.5), lines, style, frame: None });
        changed(&w).expect("escribe");
        w.change(Change::FindPersonal);
        let found = wait(&w, |e| if let Event::Personal(p) = e { Some(p) } else { None });
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [1, 1], "{found:?}");
        let text = "Llamar al 987 654 321".to_owned();
        w.edit(Edit::Note { page: 2, at: (0.5, 0.5), text, color: crate::pdfium::Rgb(255, 220, 0) });
        changed(&w).expect("anota");
        w.change(Change::FindPersonal);
        let found = wait(&w, |e| if let Event::Personal(p) = e { Some(p) } else { None });
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [1, 1, 2], "{found:?}");
    }

    /// Poner y quitar la contraseña desde un documento abierto.
    #[test]
    fn protects_and_unlocks_copies() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        let (closed, plain) = (temp("protegido.pdf"), temp("libre.pdf"));
        open(&mut w, fixture("basico.pdf"), None).expect("se abre");
        w.export(Export::Protect(Box::new(Lock::simple("Clave ñ 2026"))), closed.clone());
        finished(&w).expect("protege");
        assert_eq!(open(&mut w, closed.clone(), None), Err(PdfError::Password));
        assert_eq!(open(&mut w, closed.clone(), Some("clave ñ 2026")), Err(PdfError::Password));
        assert_eq!(open(&mut w, closed.clone(), Some("Clave ñ 2026")).map(|s| s.len()), Ok(3));
        w.export(Export::Unlock, plain.clone());
        finished(&w).expect("quita la contraseña");
        assert_eq!(open(&mut w, plain.clone(), None).map(|s| s.len()), Ok(3));
        w.text(0);
        let text = wait(&w, |e| if let Event::Text { text, .. } = e { Some(text) } else { None });
        assert!(text.slice(0, usize::MAX - 1).contains("Análisis clínico"));
        drop(w);
        thread::sleep(Duration::from_millis(100));
        for f in [closed, plain] {
            fs::remove_file(f).expect("se limpia");
        }
    }

    #[test]
    fn recovers_unsaved_work() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mine = || -> Vec<PathBuf> {
            let folder = recovery::folder().expect("hay carpeta");
            let prefix = format!("{}-", process::id());
            let files = fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
            files.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix))).collect()
        };
        let mut w = worker();
        open(&mut w, fixture("basico.pdf"), None).expect("se abre");
        w.edit(Edit::InsertBlank { at: 0 });
        changed(&w).expect("inserta");
        let end = Instant::now() + TIMEOUT;
        let pdf = loop {
            assert!(Instant::now() < end, "no se hizo la copia");
            match mine().into_iter().find(|p| p.extension().is_some_and(|e| e == "pdf")) {
                Some(p) => break p,
                None => thread::sleep(Duration::from_millis(50)),
            }
        };
        // Se simula lo que queda tras un cierre inesperado.
        let left = temp("huerfano.pdf");
        fs::copy(&pdf, &left).expect("se copia");
        drop(w);
        assert_eq!(mine(), Vec::<PathBuf>::new(), "cerrar bien borra la copia");
        let mut w = worker();
        let original = temp("original.pdf");
        let orphan = Orphan { pdf: left.clone(), original: original.clone() };
        w.open(Source { path: original.clone(), password: None, orphan: Some(orphan) });
        let (_, status) = changed(&w).expect("se abre como modificado");
        assert!(status.dirty);
        w.change(Change::Save(original.clone()));
        let (path, status) = wait(&w, |e| if let Event::Saved(r) = e { Some(r) } else { None }).expect("se guarda");
        assert!(path == original && !status.dirty && !left.exists());
        assert_eq!(open(&mut w, original.clone(), None).map(|s| s.len()), Ok(4));
        drop(w);
        thread::sleep(Duration::from_millis(100));
        fs::remove_file(&original).expect("se limpia");
    }

    /// Un documento escaneado queda con texto que se puede buscar.
    #[test]
    fn recognizes_scanned_pages() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        let (jpg, pdf) = (temp("escaneo.jpg"), temp("escaneo.pdf"));
        open(&mut w, fixture("basico.pdf"), None).expect("el PDF es válido");
        w.ocr();
        assert!(finished(&w).is_err(), "ya tiene texto");
        w.export(Export::Images, jpg.clone());
        let first = finished(&w).expect("crea las imágenes").path;
        w.combine(vec![first.clone()], pdf.clone());
        finished(&w).expect("crea el PDF");
        open(&mut w, pdf.clone(), None).expect("se abre");
        w.ocr();
        finished(&w).expect("reconoce");
        assert!(!w.is_busy());
        w.search("analisis clinico", 0);
        let found = wait(&w, |e| match e {
            Event::Hits { .. } => Some(true),
            Event::SearchDone { .. } => Some(false),
            _ => None,
        });
        assert!(found, "no se encontró el texto reconocido");
        drop(w);
        thread::sleep(Duration::from_millis(100));
        let page = |n: u32| first.with_file_name(format!("rustpdf-{}-escaneo_{n:02}.jpg", process::id()));
        for f in [page(1), page(2), page(3), pdf] {
            fs::remove_file(f).expect("se limpia");
        }
    }

    #[test]
    #[ignore = "necesita docs/DOC CON FIRMA DIGITAL.pdf"]
    fn signed_documents_are_read_only() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let mut w = worker();
        let path = root().join("docs/DOC CON FIRMA DIGITAL.pdf");
        let original = fs::read(&path).expect("existe");
        w.open(Source { path: path.clone(), password: None, orphan: None });
        assert!(wait(&w, |e| if let Event::Opened { locked, .. } = e { Some(locked) } else { None }));
        assert_eq!(wait(&w, |e| if let Event::Signatures(s, _) = e { Some(s.len()) } else { None }), 2);
        w.edit(Edit::NumberPages(crate::pdfium::Numbers::default()));
        assert_eq!(changed(&w), Err(LOCKED.to_owned()));
        w.ocr();
        assert_eq!(finished(&w), Err(LOCKED.to_owned()));
        let copy = temp("firmado.pdf");
        w.change(Change::Save(copy.clone()));
        wait(&w, |e| if let Event::Saved(r) = e { Some(r) } else { None }).expect("se copia");
        assert!(fs::read(&copy).expect("existe") == original, "la copia debe ser idéntica");
        assert!(fs::read(&path).expect("existe") == original, "el original no debe cambiar");
        fs::remove_file(&copy).expect("se limpia");
    }

    /// Mide y recorre un PDF real: `RUSTPDF_PRUEBA=archivo cargo test --release -- --ignored real`.
    #[test]
    #[ignore = "necesita Word y un .docx en RUSTPDF_WORD"]
    fn office_and_pdf_combine() {
        let _guard = crate::pdfium::TEST_LOCK.lock();
        let input = PathBuf::from(std::env::var_os("RUSTPDF_WORD").expect("falta RUSTPDF_WORD"));
        let output = temp("unido.pdf");
        let w = worker();
        w.combine(vec![input, fixture("basico.pdf")], output.clone());
        let done = finished(&w).expect("se convierte y une");
        assert_eq!(done.path, output);
        let library = Library::load(&crate::pdfium::test_dll()).expect("carga");
        let doc = library.open(&output, None).expect("se abre");
        assert!(doc.page_count() > 3, "{} páginas", doc.page_count());
        drop(doc);
        fs::remove_file(&output).expect("se limpia");
    }

    #[test]
    #[ignore = "necesita un PDF externo"]
    fn real_file() {
        let path = PathBuf::from(std::env::var_os("RUSTPDF_PRUEBA").expect("falta RUSTPDF_PRUEBA"));
        let mut w = worker();
        let start = Instant::now();
        let sizes = open(&mut w, path, None).expect("el PDF se abre");
        let opened = start.elapsed();
        let start = Instant::now();
        for (page, (pw, ph)) in sizes.iter().enumerate() {
            let full = ((pw * 1.5) as i32, (ph * 1.5) as i32);
            w.render(vec![Region { page, full, x: 0, y: 0, w: full.0, h: full.1, rotation: 0 }]);
            wait(&w, |e| matches!(e, Event::Rendered { .. }).then_some(()));
        }
        println!("{} páginas, abrir {opened:?}, dibujar todo {:?}", sizes.len(), start.elapsed());
    }

    /// Imprime a un archivo con la impresora virtual de Windows, sin diálogos ni papel.
    #[test]
    #[ignore = "necesita «Microsoft Print to PDF»"]
    fn prints_to_file() {
        use windows_sys::Win32::Graphics::Gdi::CreateDCW;
        let output = root().join("pruebas/impreso.pdf");
        std::fs::create_dir_all(root().join("pruebas")).expect("se puede crear la carpeta");
        let name = crate::wide("Microsoft Print to PDF");
        let mut w = worker();
        open(&mut w, fixture("basico.pdf"), None).expect("el PDF es válido");
        // SAFETY: cadena terminada en NUL; el contexto pasa a ser de `Printer`.
        let printer = unsafe {
            let hdc = CreateDCW(std::ptr::null(), name.as_ptr(), std::ptr::null(), std::ptr::null());
            assert!(!hdc.is_null(), "falta la impresora");
            Printer::start(hdc, "prueba", Some(&output)).expect("la impresora acepta el trabajo")
        };
        w.print(PrintJob { printer, pages: 0..3 });
        wait(&w, |e| if let Event::Printed(r) = e { Some(r) } else { None }).expect("se imprime");
        let end = Instant::now() + TIMEOUT;
        while open(&mut w, output.clone(), None).map(|s| s.len()) != Ok(3) {
            assert!(Instant::now() < end, "la copia impresa no tiene 3 páginas");
            thread::sleep(Duration::from_millis(200));
        }
    }
}
