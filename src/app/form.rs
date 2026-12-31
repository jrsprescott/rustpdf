//! Cuadro de diálogo con un campo de texto y filas de opciones.

use super::elements::{Goal, ImageTask};
use super::functions::{self, Function};
use super::*;
use crate::batch::{TASKS, Task};
use crate::cleanup::{Backs, Clean};
use crate::comments::Comment;
use crate::compress::LEVELS;
use crate::contents::{self, Leader};
use crate::convert::{megabytes, page_ranges};
use crate::details::{Details, HIDDEN, Hidden, Properties};
use crate::dossier::{Bookmark, Dossier, display_name};
use crate::emblem::Emblem;
use crate::fields;
use crate::finder::Results;
use crate::i18n;
use crate::languages::{self, LANGUAGES};
use crate::links;
use crate::lots::MAX_SHEETS;
use crate::measure::{self, Scale, UNITS};
use crate::merge::{Book, Merge};
use crate::numbering::Report;
use crate::orders::{TranslatedAs, saved};
use crate::pdfium::{Align as BandAlign, Around, Band, Folio, LinkTarget, Numbers, Numerals, Place};
use crate::resize::Resize;
use crate::seals::{self, Draft};
use crate::settings::MAX_QUESTIONS;
use crate::sign::{Certificate, Corner, Sheet, Signing};
use crate::threats::Threat;
use crate::timestamp::{self, Service};
use crate::translate;

pub(super) enum FormKind {
    Folio,
    /// Números de página.
    Numbers,
    /// Quitar el fondo de una imagen y retocarla antes de colocarla.
    Image(Box<ImageTask>),
    Protect,
    /// Contraseña que levanta las restricciones del documento abierto.
    Permissions,
    Batch(PathBuf),
    Scan,
    Clean,
    Dossier(Vec<PathBuf>),
    Resize,
    /// Separar el documento en varios.
    Split,
    Compare,
    SplitLot,
    Sheets,
    /// Buscar en una carpeta.
    Search(PathBuf),
    Found(Results),
    Watch(PathBuf),
    AddBookmark {
        page: usize,
    },
    RenameBookmark {
        at: usize,
    },
    Properties(Properties),
    Attachments(Vec<String>),
    Hidden(Details),
    /// Tamaño actual y con cada nivel, cuando se conocen.
    Compress {
        sizes: Option<(u64, [u64; LEVELS.len()])>,
    },
    Seal,
    /// Contenido peligroso, y si se puede quitar.
    Threats {
        found: Vec<Threat>,
        can_remove: bool,
    },
    /// Idiomas del reconocimiento, con los bytes que falta descargar de cada uno.
    OcrLanguages {
        missing: Vec<u64>,
    },
    Language,
    Band,
    Replace,
    Comments(Vec<Comment>),
    /// Enlace nuevo o ya existente en una zona de la página.
    Link {
        page: usize,
        area: Rect,
        is_new: bool,
    },
    /// Campo rellenable nuevo.
    Field {
        page: usize,
        area: Rect,
    },
    /// Rellenar el documento con cada fila de un libro de Excel.
    Merge {
        book: Book,
        folder: PathBuf,
    },
    /// Escala de las medidas.
    Scale,
    /// Bytes que falta descargar de cada idioma, y el texto seleccionado.
    Translate {
        missing: Vec<u64>,
        selection: Option<String>,
    },
    /// Bytes que falta descargar para leer letra manuscrita.
    Handwriting {
        missing: u64,
    },
    /// Firmar esos archivos o, si no hay ninguno, el documento abierto.
    SignDigital {
        certificate: Certificate,
        files: Vec<PathBuf>,
    },
    /// Servicio de sellos de tiempo.
    TimeStamp,
    AutoBookmarks,
    /// Lo que está mal en la numeración.
    Numbering(Report),
    /// Preguntas guardadas del asistente.
    Questions,
    /// Buscador de funciones, con lo encontrado.
    Functions(Vec<Function>),
    /// Versión nueva, si se conoce alguna.
    Updates(Option<Release>),
    About,
}

/// Campo de texto. Solo uno a la vez se escribe de verdad; los demás se dibujan.
pub(super) struct Field {
    pub label: &'static str,
    pub text: String,
}

impl Field {
    fn new(label: &'static str, text: &str) -> Self {
        Self { label, text: text.to_owned() }
    }
}

/// Aspecto pedido para una fila; `Auto` elige según lo que quepa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    Auto,
    /// Sí o no. La primera opción es «sí».
    Switch,
    /// Fichas con explicación.
    Cards,
    /// Una opción por línea, para nombres largos.
    List,
    /// Se pueden marcar varias.
    Checks,
    /// Solo informa: no se elige nada.
    Facts,
}

#[derive(Default)]
pub(super) struct Choice {
    pub title: String,
    pub detail: String,
    /// Dato corto a la derecha.
    pub tag: String,
    /// Es un nombre propio o un dato: no se traduce.
    pub is_literal: bool,
}

pub(super) struct Row {
    pub label: &'static str,
    pub options: Vec<Choice>,
    pub chosen: usize,
    /// Opciones marcadas, si se admiten varias.
    pub marks: Vec<usize>,
    pub look: Look,
}

impl Row {
    pub fn is_marked(&self, option: usize) -> bool {
        self.marks.contains(&option)
    }
}

pub(super) struct Form {
    pub kind: FormKind,
    pub title: &'static str,
    pub note: &'static str,
    pub fields: Vec<Field>,
    /// Campo que se está escribiendo.
    pub active: usize,
    pub rows: Vec<Row>,
    pub error: Option<&'static str>,
    /// Hay un servicio de sellos de tiempo elegido.
    pub has_clock: bool,
    /// Cuánto se ha desplazado el contenido, si no cabe.
    pub scroll: i32,
}

impl Form {
    /// Qué está elegido en una fila.
    pub fn chosen(&self, row: usize) -> usize {
        self.rows.get(row).map_or(0, |r| r.chosen)
    }

    /// Explicación o error que se muestra bajo el título.
    pub fn message(&self) -> String {
        match (self.error, &self.kind) {
            (Some(e), _) => e.to_owned(),
            (None, FormKind::Compress { sizes }) => match sizes {
                None => "Se creará una copia más ligera. Calculando cuánto ocuparía con cada nivel…".to_owned(),
                Some((now, _)) => {
                    format!("Se creará una copia más ligera. Ahora ocupa {}.", megabytes(*now))
                }
            },
            (None, FormKind::Found(found)) => {
                let text = format!("«{}» está en {} de {} archivos", found.query, found.found.len(), found.searched);
                let mut text = i18n::tr(&text).into_owned();
                if found.found.len() > MAX_FOUND {
                    text.push_str(&i18n::tr(&format!("; se muestran los {MAX_FOUND} con más coincidencias")));
                }
                text.push_str(&found.pending());
                text
            }
            (None, FormKind::OcrLanguages { missing }) => {
                let chosen = |i: &usize| self.rows.first().is_some_and(|r| r.is_marked(*i));
                match (0..missing.len()).filter(chosen).map(|i| missing[i]).sum() {
                    0 => self.note.to_owned(),
                    size => format!("Se descargarán {} de la página oficial de Tesseract.", megabytes(size)),
                }
            }
            (None, FormKind::Translate { missing, .. }) => {
                // Con el inglés no hay nada que descargar aparte: cada idioma trae la ida y la vuelta.
                let (from, to) = (self.chosen(0), self.chosen(1));
                match if from == to { 0 } else { missing[from] + missing[to] } {
                    0 => self.note.to_owned(),
                    size => {
                        let first =
                            format!("La primera vez se descargarán {}. Después no necesita Internet.", megabytes(size));
                        format!("{} {}", i18n::tr(&first), i18n::tr(self.note))
                    }
                }
            }
            (None, FormKind::Handwriting { missing }) if *missing > 0 => {
                let first =
                    format!("La primera vez se descargarán {}. Después no necesita Internet.", megabytes(*missing));
                format!("{} {}", i18n::tr(&first), i18n::tr(self.note))
            }
            (None, FormKind::SignDigital { certificate, files }) => {
                let who = match files.len() {
                    0 => format!("Firmarás como «{}».", certificate.name()),
                    n => format!("Firmarás {n} archivos como «{}».", certificate.name()),
                };
                let clock = if self.has_clock { "Llevará la hora certificada." } else { "" };
                format!("{} {} {}", i18n::tr(&who), i18n::tr(self.note), i18n::tr(clock)).trim_end().to_owned()
            }
            (None, FormKind::Merge { book, .. }) => {
                let titles: Vec<&str> = book.titles.iter().map(String::as_str).filter(|t| !t.is_empty()).collect();
                let shown = titles.iter().take(8).copied().collect::<Vec<_>>().join(", ");
                let more = if titles.len() > 8 { "…" } else { "" };
                let first =
                    i18n::tr(&format!("Filas con datos: {}. Columnas: {shown}{more}.", book.rows.len())).into_owned();
                format!("{first} {}", i18n::tr(self.note))
            }
            (None, FormKind::Numbering(report)) => {
                let all = report.findings.len();
                let shown = if all > MAX_COMMENTS { MAX_COMMENTS } else { all };
                format!("Problemas encontrados: {all}. Se muestran {shown}. Elige uno para ir a su página.")
            }
            (None, FormKind::Functions(found)) if found.is_empty() => {
                "No se encontró nada parecido. Prueba con otra palabra.".to_owned()
            }
            (None, FormKind::Comments(all)) if all.len() > MAX_COMMENTS => {
                format!("Se muestran los primeros {MAX_COMMENTS} de {}. Guarda la lista para verlos todos.", all.len())
            }
            (None, FormKind::Updates(release)) => update::explanation(release.as_ref()),
            _ => self.note.to_owned(),
        }
    }
}

impl Form {
    /// Icono de la cabecera.
    pub fn icon(&self) -> &'static str {
        match self.kind {
            FormKind::Folio => "\u{E9D5}",
            FormKind::Numbers => "\u{E8EC}",
            FormKind::Image(_) => "\u{E8B9}",
            FormKind::Protect | FormKind::Permissions => "\u{E72E}",
            FormKind::Batch(_) => "\u{E8B7}",
            FormKind::Scan => "\u{E8FE}",
            FormKind::Clean => "\u{E771}",
            FormKind::Dossier(_) => "\u{E8F1}",
            FormKind::Resize => "\u{E7A8}",
            FormKind::Compare => "\u{E8AB}",
            FormKind::Split | FormKind::SplitLot => "\u{E8C6}",
            FormKind::Sheets => "\u{ED14}",
            FormKind::Search(_) | FormKind::Found(_) => "\u{E721}",
            FormKind::Watch(_) => "\u{E890}",
            FormKind::AddBookmark { .. } | FormKind::RenameBookmark { .. } => "\u{E8A4}",
            FormKind::Properties(_) => "\u{E946}",
            FormKind::Attachments(_) => "\u{E723}",
            FormKind::Hidden(_) => "\u{ED1A}",
            FormKind::Compress { .. } => "\u{E73F}",
            FormKind::Seal => "\u{E73A}",
            FormKind::Threats { .. } => "\u{E7BA}",
            FormKind::OcrLanguages { .. } => "\u{F2B7}",
            FormKind::Language => "\u{E774}",
            FormKind::Band => "\u{E8A1}",
            FormKind::Replace => "\u{E8EE}",
            FormKind::Comments(_) => "\u{E8F2}",
            FormKind::Link { .. } => "\u{E71B}",
            FormKind::Scale => "\u{E799}",
            FormKind::Field { .. } => "\u{F0E3}",
            FormKind::Merge { .. } => "\u{E8A9}",
            FormKind::Translate { .. } => "\u{F2B7}",
            FormKind::Handwriting { .. } => "\u{EE56}",
            FormKind::SignDigital { .. } => "\u{EB95}",
            FormKind::TimeStamp => "\u{E823}",
            FormKind::AutoBookmarks => "\u{E8FD}",
            FormKind::Numbering(_) => "\u{E9D9}",
            FormKind::Questions => "\u{E734}",
            FormKind::Functions(_) => "\u{EA80}",
            FormKind::Updates(_) => "\u{E895}",
            FormKind::About => "\u{E946}",
        }
    }

    pub fn is_warning(&self) -> bool {
        matches!(self.kind, FormKind::Threats { .. })
    }

    /// Es el buscador de funciones: se escribe y la lista cambia.
    pub fn is_finder(&self) -> bool {
        matches!(self.kind, FormKind::Functions(_))
    }

    /// Alto de la muestra de cómo quedará, si la lleva.
    pub fn preview_height(&self) -> Option<i32> {
        match self.kind {
            FormKind::Seal => Some(132),
            FormKind::Image(_) => Some(200),
            _ => None,
        }
    }
}

/// Formas de guardar una traducción.
const LAYOUTS: [(TranslatedAs, &str); 3] = [
    (TranslatedAs::SameLook, "PDF con el mismo diseño"),
    (TranslatedAs::Both, "PDF con el original y la traducción"),
    (TranslatedAs::Word, "Documento de Word"),
];

/// Resultados que caben en el cuadro.
const MAX_FOUND: usize = 10;
/// Comentarios que se muestran; el resto está en la lista que se guarda.
const MAX_COMMENTS: usize = 100;

/// Tarea elegida en las filas de los cuadros por lotes.
fn task(task: usize, level: usize) -> Task {
    match TASKS[task.min(TASKS.len() - 1)].0 {
        Task::Compress(_) => Task::Compress(LEVELS[level.min(LEVELS.len() - 1)].0),
        task => task,
    }
}

fn named(title: &str) -> Choice {
    Choice { title: title.to_owned(), ..Choice::default() }
}

fn literal(title: &str) -> Choice {
    Choice { is_literal: true, ..named(title) }
}

fn choices<S: Into<String>>(titles: impl IntoIterator<Item = S>) -> Vec<Choice> {
    titles.into_iter().map(|t| Choice { title: t.into(), ..Choice::default() }).collect()
}

fn row(label: &'static str, options: &[&'static str]) -> Row {
    Row { label, options: choices(options.iter().copied()), chosen: 0, marks: Vec::new(), look: Look::Auto }
}

/// Interruptor. `chosen` vale 0 cuando está encendido.
fn switch(label: &'static str, is_on: bool) -> Row {
    Row { look: Look::Switch, chosen: usize::from(!is_on), ..row(label, &["Sí"]) }
}

const PLACES: [(Place, &str); 6] = [
    (Place::TopRight, "Arriba derecha"),
    (Place::TopCenter, "Arriba centro"),
    (Place::TopLeft, "Arriba izquierda"),
    (Place::BottomRight, "Abajo derecha"),
    (Place::BottomCenter, "Abajo centro"),
    (Place::BottomLeft, "Abajo izquierda"),
];

/// Letra de los folios y los números de página, en puntos.
const NUMBER_SIZES: [(u8, &str); 4] = [(9, "9"), (12, "12"), (16, "16"), (20, "20")];

/// Lo que puede acompañar a un folio, dentro de [`Around::ALL`].
const FOLIO_AROUND: [Around; 3] = [Around::Nothing, Around::Dashes, Around::Total];

fn around_name(around: Around) -> &'static str {
    Around::ALL.iter().find(|a| a.0 == around).map_or("", |a| a.1)
}

const CORNERS: [(Option<Corner>, &str); 5] = [
    (Some(Corner::BottomRight), "Abajo derecha"),
    (Some(Corner::BottomLeft), "Abajo izquierda"),
    (Some(Corner::TopRight), "Arriba derecha"),
    (Some(Corner::TopLeft), "Arriba izquierda"),
    (None, "No mostrar"),
];

/// Nivel de compresión que se propone, dentro de [`LEVELS`].
const MEDIUM: usize = 2;

fn seal_draft(form: &Form) -> Draft {
    let value = |i: usize| form.fields.get(i).map_or("", |f| f.text.trim()).to_owned();
    Draft {
        title: value(0),
        office: value(1),
        person: value(2),
        number: value(3),
        has_date: form.chosen(3) == 0,
        color: form.chosen(1),
    }
}

impl App {
    pub(super) fn open_form(&mut self, kind: FormKind) {
        self.close_inline();
        let (title, note, fields, rows) = match &kind {
            FormKind::Folio => (
                "Foliar el documento",
                "Escribe el primer folio tal como debe verse: con ceros o con una palabra delante, por ejemplo «Folio 12».",
                vec![Field::new("Primer folio", "000001")],
                vec![
                    row("Tipo de número", &Numerals::ALL.map(|n| n.1)),
                    row("Formato", &FOLIO_AROUND.map(around_name)),
                    row("Posición", &PLACES.map(|p| p.1)),
                    Row { chosen: 1, ..row("Tamaño de la letra", &NUMBER_SIZES.map(|s| s.1)) },
                    row("Orden", &["De la primera a la última", "De la última a la primera"]),
                    switch("Añadir debajo el número en letras", false),
                ],
            ),
            FormKind::Numbers => (
                "Numerar las páginas",
                "Elige cómo se escribe el número y en qué lugar de la hoja va. Se deshace con Ctrl+Z.",
                vec![Field::new("Empezar en", "1")],
                vec![
                    row("Tipo de número", &Numerals::ALL.map(|n| n.1)),
                    Row { chosen: 5, ..row("Formato", &Around::ALL.map(|a| a.1)) },
                    Row { chosen: 4, ..row("Posición", &PLACES.map(|p| p.1)) },
                    row("Tamaño de la letra", &NUMBER_SIZES.map(|s| s.1)),
                    switch("Omitir la primera página", false),
                ],
            ),
            FormKind::Image(task) => {
                let is_signature = matches!(task.goal, Goal::Insert { is_signature: true });
                let start = task.picture.suggest(is_signature);
                let mut rows = vec![
                    Row {
                        chosen: start.backdrop as usize,
                        ..row("Fondo", &["Quitar todo", "Quitar alrededor", "Dejarlo"])
                    },
                    Row { chosen: start.strength, ..row("Intensidad", &["Suave", "Normal", "Fuerte"]) },
                    Row { chosen: start.ink as usize, ..row("Tinta", &["Original", "Más oscura", "Azul", "Negra"]) },
                    switch("Recortar los bordes vacíos", start.trims),
                ];
                if is_signature {
                    rows.push(switch("Guardar esta firma para reutilizarla", false));
                }
                (
                    if is_signature { "Preparar la firma" } else { "Preparar la imagen" },
                    if is_signature {
                        "Los cuadros grises señalan lo transparente. Si la guardas, quedará cifrada y solo podrá usarla tu usuario de Windows."
                    } else {
                        "Los cuadros grises señalan lo transparente. «Quitar alrededor» conserva el blanco que está dentro del dibujo."
                    },
                    Vec::new(),
                    rows,
                )
            }
            FormKind::Protect => (
                "Poner contraseña",
                "Se creará una copia cifrada. Si olvidas la contraseña, no hay forma de recuperarla. Los programas de PDF \
                 respetan los permisos, pero nada impide una foto de la pantalla.",
                vec![Field::new("Contraseña para abrirlo", ""), Field::new("Contraseña de los permisos", "")],
                vec![switch("Permitir imprimir", true), switch("Permitir copiar el contenido", true)],
            ),
            FormKind::Permissions => (
                "Quitar las restricciones",
                "Escribe la contraseña de los permisos. El documento se volverá a abrir sin restricciones.",
                vec![Field::new("Contraseña de los permisos", "")],
                Vec::new(),
            ),
            FormKind::Batch(_) => (
                "Trabajo por lotes",
                "Se aplicará a los archivos de la carpeta. Los resultados van a una carpeta nueva; los originales no se tocan.",
                Vec::new(),
                vec![
                    row("Tarea", &TASKS.map(|t| t.1)),
                    Row { chosen: MEDIUM, ..row("Al comprimir", &LEVELS.map(|l| l.1)) },
                ],
            ),
            FormKind::Scan => (
                "Escanear a PDF",
                "Elegirás el escáner en la ventana de Windows. Con texto buscable tarda unos segundos más por hoja.",
                Vec::new(),
                vec![switch("Reconocer el texto de las hojas", true)],
            ),
            FormKind::Clean => (
                "Limpiar escaneo",
                "Solo cambia las hojas escaneadas. Puedes deshacerlo con Ctrl+Z.",
                Vec::new(),
                vec![
                    switch("Quitar las hojas en blanco", true),
                    switch("Enderezar las hojas torcidas", true),
                    switch("Poner del derecho las hojas giradas", true),
                    row("Orden de las caras", &["Como están", "Intercalar reversos", "Intercalar, reversos en orden"]),
                ],
            ),
            FormKind::Dossier(files) => (
                "Armar expediente",
                "Los archivos se unen por el orden de su nombre. Deja vacío lo que no quieras en la carátula.",
                vec![
                    Field::new("Título", &files.first().map(|f| display_name(f)).unwrap_or_default()),
                    Field::new("Expediente", ""),
                    Field::new("Oficina", ""),
                    Field::new("Primer folio", "000001"),
                ],
                vec![
                    switch("Crear un índice de los archivos", true),
                    row("Línea de relleno", &Leader::ALL.map(|l| l.1)),
                    row("Foliar", &["De la primera a la última", "De la última a la primera", "No"]),
                ],
            ),
            FormKind::Compare => (
                "Comparar dos versiones",
                "Este documento es la versión nueva. A continuación elegirás la anterior y dónde guardar el resultado.",
                vec![],
                vec![Row {
                    look: Look::Cards,
                    options: vec![
                        Choice {
                            detail: "En rojo lo que se quitó y en verde lo que se añadió".into(),
                            ..named("Lado a lado")
                        },
                        Choice {
                            detail: "Lo añadido en verde y una nota con lo que decía antes".into(),
                            ..named("Marcas sobre la nueva")
                        },
                    ],
                    ..row("Resultado", &[])
                }],
            ),
            FormKind::Resize => (
                "Ajustar páginas",
                "Recortar solo oculta los márgenes; no borra nada. Varias por hoja crea un archivo nuevo.",
                Vec::new(),
                vec![row("Qué hacer", &["Todas en A4", "Recortar márgenes", "2 por hoja", "4 por hoja"])],
            ),
            FormKind::Split => (
                "Separar PDF",
                "Cada rango será un archivo: con 1-3, 4-8 se crean dos. Las páginas que no escribas no se copian. El \
                 original no cambia.",
                vec![Field::new("Rangos", "")],
                vec![row("Cómo separar", &["Un archivo por página", "Por rangos"])],
            ),
            FormKind::SplitLot => (
                "Separar un lote por códigos QR",
                "El nombre puede llevar {codigo}, {archivo}, {n}, {fecha} y {año}. Después elegirás la carpeta.",
                vec![Field::new("Nombre", "{codigo}")],
                vec![row("Separar en", &["Hojas separadoras", "Toda página con un QR"])],
            ),
            FormKind::Sheets => (
                "Crear hojas separadoras",
                "Una hoja por nombre, separados por punto y coma. Se colocan delante de cada documento al escanear.",
                vec![Field::new("Nombres", &i18n::tr("Documento 1; Documento 2; Documento 3"))],
                Vec::new(),
            ),
            FormKind::Search(_) => (
                "Buscar en una carpeta",
                "Busca en todos sus PDF y subcarpetas, sin distinguir mayúsculas ni tildes. Los escaneos necesitan texto reconocido.",
                vec![Field::new("Texto", "")],
                Vec::new(),
            ),
            FormKind::Found(found) => (
                "Resultados de la búsqueda",
                "",
                Vec::new(),
                vec![Row {
                    label: "",
                    options: found
                        .found
                        .iter()
                        .take(MAX_FOUND)
                        .map(|f| Choice { tag: f.hits.to_string(), ..literal(&display_name(&f.path)) })
                        .collect(),
                    look: Look::List,
                    ..row("", &[])
                }],
            ),
            FormKind::Watch(_) => (
                "Vigilar carpeta",
                "Solo mientras RustPDF esté abierto. Los originales no se tocan; los resultados van a «Procesados».",
                Vec::new(),
                vec![
                    row("Tarea", &TASKS.map(|t| t.1)),
                    Row { chosen: MEDIUM, ..row("Al comprimir", &LEVELS.map(|l| l.1)) },
                ],
            ),
            FormKind::AddBookmark { page } => (
                "Añadir marcador",
                "Aparecerá en el panel «Índice» y llevará a la página actual.",
                vec![Field::new("Nombre", &i18n::tr(&format!("Página {}", page + 1)))],
                Vec::new(),
            ),
            FormKind::RenameBookmark { at } => (
                "Renombrar marcador",
                "Solo cambia el nombre en el panel «Índice».",
                vec![Field::new("Nombre", self.outline.get(*at).map_or("", |o| &o.1))],
                Vec::new(),
            ),
            FormKind::Properties(p) => (
                "Propiedades del documento",
                "Son los datos que muestran Windows y los buscadores. Vacía un campo para quitarlo.",
                vec![
                    Field::new("Título", &p.title),
                    Field::new("Autor", &p.author),
                    Field::new("Asunto", &p.subject),
                    Field::new("Palabras clave", &p.keywords),
                ],
                Vec::new(),
            ),
            FormKind::Attachments(names) if names.is_empty() => (
                "Archivos adjuntos",
                "Este documento no tiene archivos adjuntos. Puedes agregar uno.",
                Vec::new(),
                Vec::new(),
            ),
            FormKind::Attachments(names) => (
                "Archivos adjuntos",
                "Guarda solo adjuntos de quien confíes: pueden ser cualquier tipo de archivo.",
                Vec::new(),
                vec![
                    row("Acción", &["Guardar", "Quitar", "Agregar otro"]),
                    Row {
                        options: names.iter().map(|n| literal(n)).collect(),
                        look: Look::List,
                        ..row("Archivo", &[])
                    },
                ],
            ),
            FormKind::Hidden(found) => (
                "Quitar datos ocultos",
                if found.has_layers {
                    "También hay capas, que pueden estar apagadas y no se quitan aquí: revísalas y usa «Marcar zona»."
                } else {
                    "Esto lleva el documento además de lo que se lee. Puedes deshacerlo antes de guardar."
                },
                Vec::new(),
                HIDDEN.iter().filter(|(h, _)| found.hidden.contains(h)).map(|(_, name)| switch(name, true)).collect(),
            ),
            FormKind::Compress { .. } => {
                let levels = LEVELS.iter().map(|(_, name, about)| Choice { detail: (*about).into(), ..named(name) });
                let row = Row { options: levels.collect(), chosen: MEDIUM, look: Look::Cards, ..row("", &[]) };
                ("Comprimir PDF", "", Vec::new(), vec![row])
            }
            FormKind::Seal => {
                let draft = self.settings.borrow().seal.clone().unwrap_or_else(Draft::first);
                let model = seals::MODELS.iter().position(|m| i18n::tr(m.1) == draft.title);
                (
                    "Poner un sello",
                    "Es una marca visible con tus datos; no reemplaza a la firma. Después haz clic donde quieras ponerlo.",
                    vec![
                        Field::new("Texto", &draft.title),
                        Field::new("Oficina", &draft.office),
                        Field::new("Responsable", &draft.person),
                        Field::new("Número", &draft.number),
                    ],
                    vec![
                        Row { chosen: model.unwrap_or(usize::MAX), ..row("Modelo", &seals::MODELS.map(|m| m.0)) },
                        Row { chosen: draft.color, ..row("Color", &seals::COLORS.map(|c| c.0)) },
                        row("Páginas", &["Donde haga clic", "En todas"]),
                        switch("Incluir la fecha y la hora", draft.has_date),
                    ],
                )
            }
            FormKind::Threats { found, can_remove } => (
                "Contenido que puede ser peligroso",
                if *can_remove {
                    "RustPDF no ejecuta nada de esto, pero otros programas sí podrían. Puedes quitarlo sin tocar las páginas."
                } else {
                    "RustPDF no ejecuta nada de esto, pero otros programas sí podrían. No se puede quitar porque está firmado."
                },
                Vec::new(),
                vec![Row {
                    options: found.iter().map(|t| Choice { detail: t.detail(), ..named(t.title()) }).collect(),
                    look: Look::Facts,
                    ..row("", &[])
                }],
            ),
            FormKind::OcrLanguages { missing } => {
                let options = LANGUAGES.iter().zip(missing).map(|(l, &size)| Choice {
                    tag: if size > 0 { megabytes(size) } else { String::new() },
                    ..named(l.name)
                });
                let chosen = &self.settings.borrow().ocr;
                let marks = (0..LANGUAGES.len()).filter(|&i| chosen.iter().any(|c| c == LANGUAGES[i].code)).collect();
                let row = Row { options: options.collect(), marks, look: Look::Checks, ..row("", &[]) };
                (
                    "Idiomas del reconocimiento de texto",
                    "Marca solo los que uses: con más idiomas tarda más y se equivoca más.",
                    Vec::new(),
                    vec![row],
                )
            }
            FormKind::Language => {
                let options = i18n::LANGUAGES.iter().map(|l| literal(l.1)).collect();
                let row = Row { options, chosen: i18n::current(), ..row("", &[]) };
                ("Idioma del programa", "Cambia los menús y los mensajes, no tus documentos.", Vec::new(), vec![row])
            }
            FormKind::Band => (
                "Encabezado y pie de página",
                "Puedes escribir {pagina}, {paginas} y {fecha}. Deja vacío lo que no necesites.",
                vec![
                    Field::new("Encabezado", ""),
                    Field::new("Pie de página", &i18n::tr("Página {pagina} de {paginas}")),
                ],
                vec![
                    Row { chosen: 1, ..row("Alineación", &["Izquierda", "Centro", "Derecha"]) },
                    switch("Omitir la primera página", false),
                ],
            ),
            FormKind::Replace => (
                "Buscar y reemplazar",
                "Cambia el texto en todas las páginas. Se deshace con Ctrl+Z. No toca lo que está dentro de una imagen.",
                vec![Field::new("Buscar", &self.search_text()), Field::new("Reemplazar por", "")],
                vec![switch("Distinguir mayúsculas y tildes", true)],
            ),
            FormKind::Comments(all) => {
                let options = all.iter().take(MAX_COMMENTS).map(|c| Choice {
                    tag: i18n::tr(&format!("{} · pág. {}", c.kind, c.page + 1)).into_owned(),
                    ..literal(if c.text.is_empty() { "—" } else { &c.text })
                });
                (
                    "Comentarios",
                    "Elige uno para ir a su página, o guarda la lista para abrirla en Excel.",
                    Vec::new(),
                    vec![
                        row("Acción", &["Ir al comentario", "Guardar la lista"]),
                        Row { options: options.collect(), look: Look::List, ..row("", &[]) },
                    ],
                )
            }
            FormKind::Link { is_new, .. } => (
                if *is_new { "Enlace nuevo" } else { "Cambiar enlace" },
                "Escribe un número de página de este documento, una dirección web o un correo.",
                vec![Field::new("Lleva a", "")],
                if *is_new { Vec::new() } else { vec![row("Acción", &["Cambiar", "Quitar"])] },
            ),
            FormKind::Field { .. } => (
                "Campo nuevo",
                "El nombre es lo que se pide, como «DNI». Las opciones son solo para una lista: sepáralas con punto y coma.",
                vec![Field::new("Nombre", ""), Field::new("Opciones", "")],
                vec![row("Tipo", &["Texto", "Texto de varias líneas", "Casilla", "Lista"])],
            ),
            FormKind::Merge { book, .. } => {
                let first = book.titles.iter().find(|t| !t.is_empty()).map(|t| format!("{{{t}}}")).unwrap_or_default();
                (
                    "Rellenar desde Excel",
                    "Cada fila creará un PDF en una carpeta nueva, junto al Excel. Cada columna rellena el campo que se llama igual o la marca {Columna} escrita en el texto.",
                    vec![Field::new("Nombre del PDF", &first)],
                    vec![switch("Dejar los datos fijos, sin que se puedan cambiar", true)],
                )
            }
            FormKind::Scale => {
                let scale = self.scale_used();
                (
                    "Escala de las medidas",
                    "Es la que figura en el plano, por ejemplo 1:100. Para medir el papel tal cual, usa 1:1.",
                    vec![Field::new("Escala", &format!("1:{}", scale.ratio))],
                    vec![Row { chosen: scale.unit, ..row("Unidad", &UNITS.map(|u| u.0)) }],
                )
            }
            FormKind::Translate { selection, .. } => {
                let names = translate::LANGUAGES.map(|l| l.1);
                let at = |code: &str| translate::LANGUAGES.iter().position(|l| l.0 == code).unwrap_or(0);
                let page = self.pages.get(&self.current_page());
                let whole = || page.map(|p| p.text.slice(0, p.text.chars.len())).unwrap_or_default();
                let text = selection.clone().unwrap_or_else(whole);
                let from = at(crate::text::guess_language(&text).unwrap_or("es"));
                let own = at(i18n::LANGUAGES[i18n::current()].0);
                let to = if own != from { own } else { usize::from(from == 0) };
                let mut rows =
                    vec![Row { chosen: from, ..row("Del", &names) }, Row { chosen: to, ..row("Al", &names) }];
                if selection.is_some() {
                    rows.push(row("Qué traducir", &["La selección", "Todo el documento"]));
                    rows.push(row("Guardar el documento en", &LAYOUTS.map(|l| l.1)));
                    (
                        "Traducir",
                        "La selección se muestra aquí; el documento entero se guarda aparte. Es automática: revísala. \
                         Nada sale de esta PC.",
                        Vec::new(),
                        rows,
                    )
                } else {
                    rows.push(row("Guardar el documento en", &LAYOUTS.map(|l| l.1)));
                    (
                        "Traducir el documento",
                        "Es una traducción automática: revísala antes de usarla. Nada sale de esta PC.",
                        Vec::new(),
                        rows,
                    )
                }
            }
            FormKind::Handwriting { .. } => (
                "Leer letra manuscrita",
                "Cada página tarda uno o varios minutos, según la PC. Puede equivocarse, sobre todo con letra antigua o \
                 poco clara: compárala con el original. Nada sale de esta PC.",
                Vec::new(),
                vec![row("Qué leer", &["Esta página", "Todo el documento"])],
            ),
            FormKind::SignDigital { files, .. } => (
                if files.is_empty() { "Firmar con certificado" } else { "Firmar varios documentos" },
                if !files.is_empty() {
                    "Las copias firmadas van a una carpeta nueva junto a los archivos; los originales no se tocan."
                } else if self.locked {
                    "Se añade a las firmas que ya tiene, que siguen siendo válidas."
                } else {
                    "Se crea una copia que ya no se podrá modificar, solo firmar otra vez."
                },
                vec![Field::new("Motivo", ""), Field::new("Lugar", "")],
                vec![
                    row("Firma visible", &CORNERS.map(|c| c.1)),
                    if files.is_empty() {
                        row("En la página", &["Actual", "Primera", "Última"])
                    } else {
                        row("En la página", &["Última", "Primera"])
                    },
                    match Emblem::saved() {
                        Some(_) => Row { chosen: 1, ..row("Logo", &["Sin logo", "El guardado", "Elegir otro"]) },
                        None => row("Logo", &["Sin logo", "Elegir una imagen"]),
                    },
                ],
            ),
            FormKind::TimeStamp => {
                let saved = Service::saved();
                let chosen = saved.as_ref().map_or(0, |s| if s.url == timestamp::FREE { 1 } else { 2 });
                let own = saved.filter(|_| chosen == 2);
                let value = |f: fn(&Service) -> &String| Field::new("", own.as_ref().map_or("", |s| f(s)));
                (
                    "Hora certificada",
                    "Un servicio de sello de tiempo prueba a qué hora se firmó. Solo recibe una huella, nunca el \
                     documento. Para trámites, usa uno acreditado por el Indecopi.",
                    vec![
                        Field { label: "Dirección del servicio", ..value(|s| &s.url) },
                        Field { label: "Usuario", ..value(|s| &s.user) },
                        Field { label: "Contraseña", ..value(|s| &s.password) },
                    ],
                    vec![Row { chosen, ..row("Servicio", &["No usar", "DigiCert (gratuito)", "Otro"]) }],
                )
            }
            FormKind::AutoBookmarks => (
                "Crear el índice",
                "Los títulos se reconocen por su letra y su numeración, y pasan a ser los marcadores. Se deshace con Ctrl+Z.",
                Vec::new(),
                vec![
                    Row {
                        chosen: usize::from(!self.outline.is_empty()),
                        ..row("Con", &["Los títulos", "Los marcadores actuales", "Tablas y figuras"])
                    },
                    Row {
                        chosen: 1, ..row("Incluir", &["Solo títulos", "Títulos y subtítulos", "Todos los niveles"])
                    },
                    switch("Añadir una página con el índice", true),
                    row("Diseño", &contents::Design::ALL.map(|d| d.1)),
                    row("Línea de relleno", &Leader::ALL.map(|l| l.1)),
                    row("Lugar", &["Al principio", "Detrás de la carátula"]),
                ],
            ),
            FormKind::Numbering(report) => {
                let options = report.findings.iter().take(MAX_COMMENTS).map(|f| Choice {
                    tag: i18n::tr(&format!("pág. {}", f.page + 1)).into_owned(),
                    ..literal(&f.text())
                });
                let row = Row { options: options.collect(), look: Look::List, ..row("", &[]) };
                ("Revisión de la numeración", "", Vec::new(), vec![row])
            }
            FormKind::Questions => {
                let saved = self.questions();
                let draft = self.draft_question();
                let mut rows = Vec::new();
                if !saved.is_empty() {
                    rows.push(Row {
                        chosen: usize::from(!draft.is_empty()),
                        ..row("Acción", &["Preguntar", "Guardar la nueva", "Quitar"])
                    });
                    let options = saved.iter().map(|q| literal(q)).collect();
                    rows.push(Row { options, look: Look::List, ..row("", &[]) });
                }
                (
                    "Preguntas guardadas",
                    "Elige una para hacérsela al asistente, o escribe otra y guárdala para la próxima vez.",
                    vec![Field::new("Pregunta nueva", &draft)],
                    rows,
                )
            }
            FormKind::Functions(_) => (
                "¿Qué quieres hacer?",
                "Escribe una palabra, como «foliar». Elige con las flechas y pulsa Intro.",
                vec![Field::new("Buscar", "")],
                vec![Row { look: Look::Cards, ..row("", &[]) }],
            ),
            FormKind::About => (
                "Acerca de RustPDF",
                "Lector y editor de PDF para Windows, libre y gratuito. Tus documentos no salen de este equipo.",
                Vec::new(),
                vec![Row {
                    options: [
                        ("Versión", env!("CARGO_PKG_VERSION")),
                        ("Licencia", "MIT: se puede usar, copiar y modificar"),
                        ("Motor de PDF", "PDFium"),
                        ("Proyecto", "github.com/jrsprescott/rustpdf"),
                    ]
                    .map(|(title, detail)| Choice { detail: detail.into(), ..named(title) })
                    .into(),
                    look: Look::Facts,
                    ..row("", &[])
                }],
            ),
            FormKind::Updates(release) => (
                if release.is_some() { "Hay una versión nueva" } else { "Actualizaciones" },
                "",
                Vec::new(),
                vec![switch("Avisarme cuando haya una versión nueva", self.settings.borrow().checks_updates)],
            ),
        };
        let has_field = !fields.is_empty();
        // El foco empieza en lo que ya está elegido.
        let first = rows.first().filter(|r| r.look != Look::Facts).map(|r| Item::Choice(0, r.chosen));
        // Este cuadro puede salir solo: una tecla pulsada sin querer no debe cambiar ni instalar nada.
        let first = if matches!(kind, FormKind::Updates(_)) { Some(Item::ModalCancel) } else { first };
        // Lo propuesto suele bastar: Intro coloca la imagen sin más.
        let first = first.filter(|_| !matches!(kind, FormKind::Image(_)));
        let text = fields.first().map(|f| f.text.clone()).unwrap_or_default();
        self.modal = Some(Modal::Form(Box::new(Form {
            kind,
            title,
            note,
            fields,
            active: 0,
            rows,
            error: None,
            has_clock: Service::saved().is_some(),
            scroll: 0,
        })));
        self.focused = None;
        self.put(self.controls.input, &text);
        self.refresh_functions("");
        self.place();
        if has_field {
            self.focus(self.controls.input);
        } else {
            self.focused = first.or(Some(Item::ModalOk));
            self.focus_document();
            self.redraw();
        }
    }

    /// Aplica el cuadro. Si falta algo, vuelve a mostrarlo con la explicación.
    pub(super) fn accept_form(&mut self, mut form: Box<Form>) -> Option<Action> {
        if let Some(field) = form.fields.get_mut(form.active) {
            field.text = get_text(self.controls.input);
        }
        let value = |i: usize| form.fields.get(i).map_or("", |f| f.text.trim()).to_owned();
        // Una contraseña puede llevar espacios a propósito.
        let text = form.fields.first().map(|f| f.text.clone()).unwrap_or_default();
        let chosen = |i: usize| form.rows.get(i).map_or(0, |r| r.chosen);
        let error = match &form.kind {
            FormKind::Image(task) => self.accept_image(&form, task)?,
            FormKind::Folio => match Folio::parse(&text) {
                Some((prefix, first, digits)) => {
                    self.worker.edit(Edit::Folio(Folio {
                        prefix,
                        first,
                        digits,
                        numerals: Numerals::ALL[chosen(0).min(Numerals::ALL.len() - 1)].0,
                        around: FOLIO_AROUND[chosen(1).min(FOLIO_AROUND.len() - 1)],
                        place: PLACES[chosen(2).min(PLACES.len() - 1)].0,
                        size: NUMBER_SIZES[chosen(3).min(NUMBER_SIZES.len() - 1)].0,
                        descending: chosen(4) == 1,
                        in_words: chosen(5) == 0,
                    }));
                    return None;
                }
                None => "El primer folio debe terminar en un número, por ejemplo 000125.",
            },
            FormKind::Numbers => match value(0).parse() {
                Ok(first) => {
                    self.worker.edit(Edit::NumberPages(Numbers {
                        numerals: Numerals::ALL[chosen(0).min(Numerals::ALL.len() - 1)].0,
                        around: Around::ALL[chosen(1).min(Around::ALL.len() - 1)].0,
                        place: PLACES[chosen(2).min(PLACES.len() - 1)].0,
                        size: NUMBER_SIZES[chosen(3).min(NUMBER_SIZES.len() - 1)].0,
                        first,
                        skips_first: chosen(4) == 0,
                    }));
                    return None;
                }
                Err(_) => "Escribe un número entero, por ejemplo 1.",
            },
            FormKind::Permissions if text.is_empty() => "Escribe una contraseña.",
            FormKind::Permissions => {
                self.open_with(text);
                return None;
            }
            FormKind::Protect => {
                let rights = Rights::new(chosen(0) == 0, chosen(1) == 0);
                let owner = form.fields.get(1).map(|f| f.text.clone()).unwrap_or_default();
                if text.len().max(owner.len()) > crate::crypt::MAX_PASSWORD {
                    "La contraseña es demasiado larga."
                } else if rights != Rights::ALL && owner.is_empty() {
                    "Para no permitir algo hace falta la contraseña de los permisos, que es la que lo levanta."
                } else if rights != Rights::ALL && owner == text {
                    "Las dos contraseñas deben ser distintas: la de los permisos deja hacerlo todo."
                } else if text.is_empty() && rights == Rights::ALL {
                    "Escribe una contraseña."
                } else {
                    let owner = if owner.is_empty() { text.clone() } else { owner };
                    return Some(Action::Export(Export::Protect(Box::new(Lock { open: text, owner, rights }))));
                }
            }
            FormKind::Batch(folder) => {
                self.progress = Some("Preparando los archivos…".into());
                self.worker.batch(folder.clone(), task(chosen(0), chosen(1)));
                return None;
            }
            FormKind::Compress { .. } => {
                // La estimación ya no hace falta.
                self.worker.cancel();
                return Some(Action::Make(Make::Compressed(LEVELS[chosen(0).min(LEVELS.len() - 1)].0)));
            }
            FormKind::Dossier(files) => {
                let first_folio = (chosen(2) < 2).then(|| value(3));
                if first_folio.as_deref().is_some_and(|f| Folio::parse(f).is_none()) {
                    "El primer folio debe terminar en un número, por ejemplo 000001."
                } else {
                    let dossier = Dossier {
                        title: value(0),
                        number: value(1),
                        office: value(2),
                        has_index: chosen(0) == 0,
                        leader: Leader::ALL[chosen(1).min(Leader::ALL.len() - 1)].0,
                        first_folio,
                        descending: chosen(2) == 1,
                    };
                    return Some(Action::Dossier(files.clone(), dossier));
                }
            }
            FormKind::Compare => {
                use crate::compare::Look;
                return Some(Action::Compare(if chosen(0) == 0 { Look::Sides } else { Look::Marks }));
            }
            FormKind::Resize => match chosen(0) {
                n @ (2 | 3) => return Some(Action::Make(Make::PerSheet(if n == 2 { 2 } else { 4 }))),
                n => {
                    self.worker.order(Order::Resize(if n == 0 { Resize::A4 } else { Resize::Trim }));
                    return None;
                }
            },
            FormKind::Split if chosen(0) == 0 => return Some(Action::Export(Export::Split)),
            FormKind::Split => match page_ranges(&text, self.layout.len()) {
                Ok(ranges) => return Some(Action::Export(Export::Ranges(ranges))),
                Err(e) => e,
            },
            FormKind::SplitLot if value(0).is_empty() => "Escribe cómo se llamarán los archivos.",
            FormKind::SplitLot => {
                let marker = if chosen(0) == 0 { Marker::Sheet } else { Marker::AnyCode };
                return Some(Action::SplitLot { marker, template: value(0) });
            }
            FormKind::Sheets => {
                let names: Vec<String> =
                    value(0).split([';', '\n']).map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect();
                if names.is_empty() {
                    "Escribe al menos un nombre."
                } else if names.len() > MAX_SHEETS {
                    "Son demasiados nombres: el máximo es 200."
                } else {
                    return Some(Action::Sheets(names));
                }
            }
            FormKind::Search(_) if value(0).is_empty() => "Escribe qué quieres buscar.",
            FormKind::Search(folder) => {
                self.progress = Some("Buscando en la carpeta… · Esc cancela".into());
                self.worker.find_in(folder.clone(), value(0));
                return None;
            }
            FormKind::Found(found) => {
                let hit = found.found.get(chosen(0))?;
                return Some(Action::OpenHit { path: hit.path.clone(), query: found.query.clone() });
            }
            FormKind::Watch(folder) => return Some(Action::Watch(folder.clone(), task(chosen(0), chosen(1)))),
            FormKind::AddBookmark { .. } | FormKind::RenameBookmark { .. } if value(0).is_empty() => {
                "Escribe un nombre para el marcador."
            }
            FormKind::AddBookmark { page } => {
                self.side = Side::Outline;
                self.worker.order(Order::Bookmark(Bookmark::Add { title: value(0), page: *page }));
                return None;
            }
            FormKind::RenameBookmark { at } => {
                self.worker.order(Order::Bookmark(Bookmark::Rename { at: *at, title: value(0) }));
                return None;
            }
            FormKind::Properties(_) => {
                let new = Properties { title: value(0), author: value(1), subject: value(2), keywords: value(3) };
                self.worker.order(Order::SetProperties(new));
                return None;
            }
            FormKind::Attachments(names) if names.is_empty() => return Some(Action::ChooseAttachment),
            FormKind::Attachments(names) => {
                let at = chosen(1);
                return match chosen(0) {
                    0 => names.get(at).map(|n| Action::SaveAttachment { at, name: n.clone() }),
                    1 => {
                        self.worker.order(Order::Detach(at));
                        None
                    }
                    _ => Some(Action::ChooseAttachment),
                };
            }
            FormKind::Hidden(found) => {
                let present = HIDDEN.iter().map(|h| h.0).filter(|h| found.hidden.contains(h));
                let what: Vec<Hidden> = present.enumerate().filter(|(i, _)| chosen(*i) == 0).map(|(_, h)| h).collect();
                if !what.is_empty() {
                    self.worker.order(Order::Hide(what));
                }
                return None;
            }
            FormKind::Clean => {
                self.worker.order(Order::Clean(Clean {
                    drop_blank: chosen(0) == 0,
                    straighten: chosen(1) == 0,
                    orient: chosen(2) == 0,
                    interleave: [None, Some(Backs::Reversed), Some(Backs::SameOrder)][chosen(3).min(2)],
                }));
                return None;
            }
            FormKind::Scan => return Some(Action::Scan { with_text: chosen(0) == 0 }),
            FormKind::Seal if value(0).is_empty() => "Escribe el texto del sello.",
            FormKind::Seal => {
                let draft = seal_draft(&form);
                self.settings.borrow_mut().seal = Some(draft.clone());
                self.settings.borrow().save();
                self.set_tool(Tool::Place);
                self.seal = Some((draft, chosen(2) == 1));
                self.tell("Haz clic en la página donde quieras el sello");
                return None;
            }
            FormKind::Threats { can_remove, .. } => {
                if *can_remove {
                    self.is_disarming = true;
                    self.worker.order(Order::Disarm);
                }
                return None;
            }
            FormKind::OcrLanguages { .. } => {
                let codes: Vec<String> = form.rows.first().map_or_else(Vec::new, |r| {
                    LANGUAGES
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| r.is_marked(*i))
                        .map(|(_, l)| l.code.to_owned())
                        .collect()
                });
                if codes.is_empty() {
                    "Marca al menos un idioma."
                } else {
                    if languages::missing_size(&codes) > 0 {
                        self.progress = Some("Conectando…".into());
                        self.worker.install_languages(codes);
                    } else {
                        self.use_languages(codes);
                    }
                    return None;
                }
            }
            FormKind::Language => {
                i18n::set(chosen(0));
                self.settings.borrow_mut().language = i18n::current();
                self.settings.borrow().save();
                return None;
            }
            FormKind::Band if value(0).is_empty() && value(1).is_empty() => "Escribe un encabezado o un pie de página.",
            FormKind::Band => {
                let align = [BandAlign::Left, BandAlign::Center, BandAlign::Right][chosen(0).min(2)];
                let band = Band { header: value(0), footer: value(1), align, skips_first: chosen(1) == 0 };
                self.worker.edit(Edit::Band(band));
                return None;
            }
            FormKind::Replace if value(0).is_empty() => "Escribe qué quieres buscar.",
            FormKind::Replace => {
                self.progress = Some("Reemplazando…".into());
                let with = form.fields.get(1).map(|f| f.text.clone()).unwrap_or_default();
                self.worker.change(Change::ReplaceText { find: value(0), with, exact: chosen(0) == 0 });
                return None;
            }
            FormKind::Comments(_) if chosen(0) == 1 => return Some(Action::Make(Make::Comments)),
            FormKind::Comments(all) => {
                let page = all.get(chosen(1))?.page;
                self.go_to(page);
                return None;
            }
            FormKind::Link { page, area, is_new } => {
                let is_removal = !is_new && chosen(0) == 1;
                match if is_removal { Ok(None) } else { links::parse(&text, self.layout.len()).map(Some) } {
                    Ok(target) if !self.worker.is_busy() => {
                        let change = links::Change { page: *page, area: *area, replaces: !is_new, target };
                        self.worker.order(Order::Link(change));
                        return None;
                    }
                    Ok(_) => "Espera a que termine el trabajo en curso",
                    Err(e) => e,
                }
            }
            FormKind::Field { .. } if value(0).is_empty() => "Escribe qué se pide en este campo.",
            FormKind::Field { page, area } => {
                let options: Vec<String> =
                    value(1).split(';').map(|o| o.trim().to_owned()).filter(|o| !o.is_empty()).collect();
                let kind = match chosen(0) {
                    0 => fields::Kind::Text { is_multiline: false },
                    1 => fields::Kind::Text { is_multiline: true },
                    2 => fields::Kind::Check,
                    _ => fields::Kind::List(options.clone()),
                };
                if chosen(0) == 3 && options.len() < 2 {
                    "Escribe al menos dos opciones, separadas por punto y coma."
                } else if self.worker.is_busy() {
                    "Espera a que termine el trabajo en curso"
                } else {
                    let field = fields::NewField { page: *page, area: *area, name: value(0), kind };
                    self.worker.order(Order::Field(fields::Change::Add(field)));
                    return None;
                }
            }
            FormKind::Merge { .. } if value(0).is_empty() => "Escribe cómo se llamarán los archivos.",
            FormKind::Merge { .. } if self.worker.is_busy() => "Espera a que termine el trabajo en curso",
            FormKind::Merge { book, folder } => {
                let merge =
                    Merge { book: book.clone(), folder: folder.clone(), name: value(0), is_fixed: chosen(0) == 0 };
                self.worker.order(Order::Merge(Box::new(merge)));
                return None;
            }
            FormKind::Scale => match measure::parse(&text) {
                Some(ratio) => {
                    let scale = Scale { ratio, unit: chosen(0).min(UNITS.len() - 1) };
                    self.use_scale(scale);
                    self.tell(&format!("Escala 1:{ratio}, en {}", UNITS[scale.unit].0));
                    return None;
                }
                None => "Escribe la escala como en el plano, por ejemplo 1:100.",
            },
            FormKind::Translate { .. } if chosen(0) == chosen(1) => "Elige dos idiomas distintos.",
            FormKind::Translate { missing, selection } => {
                let code = |i: usize| translate::LANGUAGES[i.min(translate::LANGUAGES.len() - 1)].0;
                let (from, to) = (code(chosen(0)), code(chosen(1)));
                let layout = LAYOUTS[chosen(if selection.is_some() { 3 } else { 2 }).min(LAYOUTS.len() - 1)].0;
                let selection = selection.clone().filter(|_| chosen(2) == 0);
                if missing[chosen(0)] + missing[chosen(1)] == 0 {
                    let Some(text) = selection else { return Some(Action::Make(Make::Translated(from, to, layout))) };
                    self.progress = Some("Traduciendo…".into());
                    self.worker.translate(text, from, to);
                    return None;
                }
                self.pending_translation = (selection, layout);
                self.progress = Some("Conectando…".into());
                self.worker.install_translation(from, to);
                return None;
            }
            FormKind::Handwriting { missing } => {
                let page = (chosen(0) == 0).then(|| self.current_page());
                if *missing == 0 {
                    return self.read_handwriting(page);
                }
                self.pending_reading = page;
                self.progress = Some("Conectando…".into());
                self.worker.install_reading();
                return None;
            }
            FormKind::SignDigital { certificate, files } => {
                let page = match (chosen(1), files.is_empty()) {
                    (0, true) => Sheet::At(self.current_page()),
                    (1, _) => Sheet::At(0),
                    _ => Sheet::Last,
                };
                let saved = Emblem::saved();
                let mark = CORNERS[chosen(0).min(CORNERS.len() - 1)].0.map(|corner| (page, corner));
                let picks = mark.is_some() && chosen(2) == if saved.is_some() { 2 } else { 1 };
                let signing = Box::new(Signing {
                    certificate: certificate.clone(),
                    reason: value(0),
                    place: value(1),
                    mark,
                    emblem: saved.filter(|_| chosen(2) == 1),
                    owner: self.hwnd as isize,
                    clock: Service::saved(),
                });
                let files = files.clone();
                return Some(if picks { Action::ChooseEmblem(signing, files) } else { Action::Sign(signing, files) });
            }
            FormKind::TimeStamp => {
                let service = match chosen(0) {
                    // Quien escribe una dirección quiere usarla.
                    0 | 1 if !value(0).is_empty() && Service::saved().is_none_or(|s| s.url != value(0)) => 2,
                    n => n,
                };
                let service = match service {
                    0 => None,
                    1 => Some(Service { url: timestamp::FREE.into(), user: String::new(), password: String::new() }),
                    _ => Some(Service { url: value(0), user: value(1), password: value(2) }),
                };
                if let Some(problem) = service.as_ref().and_then(Service::problem) {
                    problem
                } else {
                    match Service::save(service.as_ref()) {
                        Ok(()) if service.is_some() => self.tell("Tus firmas llevarán la hora certificada"),
                        Ok(()) => self.tell("Tus firmas llevarán la hora de este equipo"),
                        Err(e) => self.warn(&e),
                    }
                    return None;
                }
            }
            FormKind::AutoBookmarks => {
                use contents::{Contents, Design, Sheet, Source};
                let source = [Source::Headings, Source::Bookmarks, Source::Captions][chosen(0).min(2)];
                let sheet = (chosen(2) == 0).then(|| Sheet {
                    design: Design::ALL[chosen(3).min(Design::ALL.len() - 1)].0,
                    leader: Leader::ALL[chosen(4).min(Leader::ALL.len() - 1)].0,
                    after_cover: chosen(5) == 1,
                });
                if source != Source::Headings && sheet.is_none() {
                    "Sin la página del índice solo se pueden crear los marcadores a partir de los títulos."
                } else {
                    if source == Source::Headings {
                        self.side = Side::Outline;
                    }
                    let levels = [1, 2, usize::MAX][chosen(1).min(2)];
                    self.worker.order(Order::Contents(Contents { source, levels, sheet }));
                    return None;
                }
            }
            FormKind::Numbering(report) => {
                let page = report.findings.get(chosen(0))?.page;
                self.go_to(page);
                return None;
            }
            FormKind::Questions => {
                let mut saved = self.questions();
                let (action, at) = if saved.is_empty() { (1, 0) } else { (chosen(0), chosen(1)) };
                if action == 0 {
                    self.ask_saved(at);
                    return None;
                }
                if action == 1 && value(0).is_empty() {
                    "Escribe la pregunta que quieres guardar."
                } else if action == 1 && saved.len() >= MAX_QUESTIONS {
                    "Ya hay demasiadas preguntas guardadas: quita alguna."
                } else {
                    let message = if action == 1 {
                        saved.retain(|q| *q != value(0));
                        saved.insert(0, value(0));
                        "Pregunta guardada"
                    } else {
                        saved.remove(at.min(saved.len() - 1));
                        "Pregunta quitada"
                    };
                    self.settings.borrow_mut().questions = Some(saved);
                    self.settings.borrow().save();
                    self.tell(message);
                    return None;
                }
            }
            FormKind::Functions(found) => match found.get(chosen(0)) {
                Some(&(tab, button)) => {
                    // Se abre su pestaña: la próxima vez ya se sabe dónde está.
                    self.tab = tab.unwrap_or(self.tab);
                    if !self.is_ready() && !button.cmd.works_empty() {
                        self.warn("Abre primero un documento para usar esa función");
                        return None;
                    }
                    return self.command(button.cmd);
                }
                None => "No se encontró nada parecido. Prueba con otra palabra.",
            },
            FormKind::About => return Some(Action::Browse("https://github.com/jrsprescott/rustpdf".into())),
            FormKind::Updates(Some(_)) => {
                self.download_update();
                return None;
            }
            FormKind::Updates(None) => {
                self.progress = Some("Buscando una versión nueva…".into());
                self.worker.check_update(true);
                return None;
            }
        };
        form.error = Some(error);
        self.modal = Some(Modal::Form(form));
        self.place();
        self.focus(self.controls.input);
        None
    }

    /// Pone en uso idiomas ya instalados y los recuerda.
    pub(super) fn use_languages(&mut self, codes: Vec<String>) {
        match languages::activate(&codes) {
            Ok(()) => {
                self.settings.borrow_mut().ocr = codes;
                self.settings.borrow().save();
                self.tell("Idiomas del reconocimiento guardados");
            }
            Err(e) => self.warn(&e),
        }
    }

    /// Sello tal como va quedando mientras se escribe.
    pub(super) fn seal_preview(&self, form: &Form) -> seals::Seal {
        let mut draft = seal_draft(form);
        if self.is_shown {
            let now = get_text(self.controls.input).trim().to_owned();
            match form.active {
                0 => draft.title = now,
                1 => draft.office = now,
                2 => draft.person = now,
                _ => draft.number = now,
            }
        }
        draft.seal()
    }

    /// Lo escrito en el cuadro cambió.
    pub fn input_changed(&mut self) {
        let now = get_text(self.controls.input);
        if matches!(&self.modal, Some(Modal::Form(f)) if f.is_finder()) {
            self.refresh_functions(&now);
        }
        if let Some(Modal::Form(form)) = &mut self.modal
            && matches!(form.kind, FormKind::Questions | FormKind::Split)
            && !now.trim().is_empty()
            && let Some(action) = form.rows.first_mut().filter(|r| r.chosen == 0)
        {
            // Quien escribe una pregunta nueva quiere guardarla; quien escribe rangos, separar por ellos.
            action.chosen = 1;
            self.redraw();
        }
        if matches!(&self.modal, Some(Modal::Form(f)) if matches!(f.kind, FormKind::Seal)) {
            self.redraw();
        }
        if self.modal.is_none() && self.inline.is_some() {
            // El campo crece con lo que se escribe.
            self.place_input();
            self.redraw();
        }
    }

    /// Pone en la lista lo que encaja con lo escrito.
    fn refresh_functions(&mut self, query: &str) {
        let Some(Modal::Form(form)) = &mut self.modal else { return };
        let FormKind::Functions(found) = &mut form.kind else { return };
        *found = functions::find(query);
        let tab_name = |tab: Option<Tab>| ribbon::TABS.iter().find(|t| Some(t.0) == tab).map_or("", |t| t.1);
        let options = found.iter().map(|(tab, b)| Choice {
            detail: if b.label.is_empty() { String::new() } else { b.hint.to_owned() },
            tag: i18n::tr(tab_name(*tab)).into_owned(),
            ..named(functions::name(b))
        });
        if let Some(row) = form.rows.first_mut() {
            (row.options, row.chosen) = (options.collect(), 0);
        }
        form.error = None;
        self.place();
        self.redraw();
    }

    /// Pasa al resultado siguiente o al anterior del buscador de funciones. Devuelve si está abierto.
    pub fn step_function(&mut self, forward: bool) -> bool {
        let Some(Modal::Form(form)) = &mut self.modal else { return false };
        if !form.is_finder() {
            return false;
        }
        let Some(row) = form.rows.first_mut() else { return true };
        let last = row.options.len().saturating_sub(1);
        row.chosen = if forward { (row.chosen + 1).min(last) } else { row.chosen.saturating_sub(1) };
        let chosen = row.chosen;
        self.reveal_in_form(Item::Choice(0, chosen));
        self.redraw();
        true
    }

    /// Elige o desmarca una opción de un cuadro.
    pub(super) fn choose(&mut self, at: usize, option: usize) {
        let Some(Modal::Form(form)) = &mut self.modal else { return };
        let Some(row) = form.rows.get_mut(at) else { return };
        match row.look {
            Look::Switch => row.chosen = 1 - row.chosen.min(1),
            Look::Checks if row.is_marked(option) => row.marks.retain(|m| *m != option),
            Look::Checks => row.marks.push(option),
            _ => row.chosen = option,
        }
        if matches!(form.kind, FormKind::Updates(_)) {
            // Es una preferencia: vale aunque el cuadro se cierre sin actualizar.
            self.settings.borrow_mut().checks_updates = row.chosen == 0;
            self.settings.borrow().save();
        }
        // El modelo de sello propone su texto, que después se puede cambiar.
        if at == 0
            && matches!(form.kind, FormKind::Seal)
            && let (Some((_, text)), Some(field)) = (seals::MODELS.get(option), form.fields.first_mut())
        {
            let text = i18n::tr(text);
            field.text = text.clone().into_owned();
            if form.active == 0 {
                self.put(self.controls.input, &text);
            }
        }
        self.place();
        self.renew_preview();
    }

    /// Pasa a escribir en otro campo del cuadro.
    pub(super) fn activate_field(&mut self, at: usize) {
        let now = get_text(self.controls.input);
        if let Some(Modal::Form(form)) = &mut self.modal
            && at < form.fields.len()
        {
            if at != form.active {
                form.fields[form.active].text = now;
                form.active = at;
                let text = form.fields[at].text.clone();
                self.put(self.controls.input, &text);
            }
            self.focused = None;
            self.place();
        }
        self.focus(self.controls.input);
        self.redraw();
    }

    /// Abre el cuadro que pidió los datos del documento.
    pub(super) fn open_details(&mut self, ask: Ask, details: Details) {
        if self.modal.is_some() {
            return;
        }
        match ask {
            Ask::Properties => self.open_form(FormKind::Properties(details.properties)),
            Ask::Attachments if self.locked && details.attachments.is_empty() => {
                self.tell("No tiene archivos adjuntos")
            }
            Ask::Attachments => self.open_form(FormKind::Attachments(details.attachments)),
            Ask::Hidden if details.hidden.is_empty() && !details.has_layers => {
                self.tell("No se encontraron datos ocultos");
            }
            Ask::Hidden => self.open_form(FormKind::Hidden(details)),
        }
    }

    pub fn ask_dossier(&mut self, mut files: Vec<PathBuf>) {
        files.sort();
        self.open_form(FormKind::Dossier(files));
    }

    /// Muestra cuánto ocuparía cada nivel, si el cuadro sigue abierto.
    pub(super) fn show_estimates(&mut self, result: Result<[u64; LEVELS.len()], String>) {
        let now = self.path.as_ref().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
        let Some(Modal::Form(form)) = &mut self.modal else { return };
        let FormKind::Compress { sizes } = &mut form.kind else { return };
        let Some(row) = form.rows.first_mut() else { return };
        match result {
            Ok(found) => {
                *sizes = Some((now, found));
                for (option, size) in row.options.iter_mut().zip(found) {
                    option.tag = match saved(now, size) {
                        0 => "No reduce".to_owned(),
                        less => format!("≈ {}  (−{less} %)", megabytes(size)),
                    };
                }
            }
            Err(e) => crate::log::error("estimación", &e),
        }
        self.place();
    }

    pub fn ask_search(&mut self, folder: PathBuf) {
        self.open_form(FormKind::Search(folder));
    }

    pub fn ask_watch(&mut self, folder: PathBuf) {
        self.open_form(FormKind::Watch(folder));
    }

    pub(super) fn show_found(&mut self, found: Results) {
        if found.found.is_empty() {
            let state = if found.was_cancelled { "Búsqueda cancelada" } else { "Sin resultados" };
            let text = i18n::tr(&format!("{state} en {} archivos", found.searched)).into_owned() + &found.pending();
            self.tell(&text);
        } else if self.modal.is_none() {
            self.open_form(FormKind::Found(found));
        }
    }

    pub fn ask_signing(&mut self, certificate: Certificate, files: Vec<PathBuf>) {
        self.open_form(FormKind::SignDigital { certificate, files });
        self.redraw();
    }

    /// Lee lo escrito a mano en una página o en todo el documento.
    pub(super) fn read_handwriting(&mut self, page: Option<usize>) -> Option<Action> {
        let Some(page) = page else { return Some(Action::Make(Make::Handwriting)) };
        self.progress = Some("Leyendo la letra manuscrita…".into());
        self.worker.order(Order::Read(page));
        None
    }

    pub(super) fn ask_translation(&mut self) {
        // Con el inglés de pareja se sabe lo que falta de cada uno.
        let missing = translate::LANGUAGES.iter().map(|l| translate::missing_size(l.0, "en")).collect();
        let selection = self.selected_text().filter(|t| !t.trim().is_empty());
        self.open_form(FormKind::Translate { missing, selection });
    }

    /// Pregunta adónde lleva un enlace. `target` es el que tiene, si ya existe.
    pub(super) fn ask_link(&mut self, page: usize, area: Rect, target: Option<LinkTarget>) {
        self.open_form(FormKind::Link { page, area, is_new: target.is_none() });
        let text = match target {
            Some(LinkTarget::Page(n)) => (n + 1).to_string(),
            Some(LinkTarget::Uri(uri)) => uri,
            None => return,
        };
        self.put(self.controls.input, &text);
        if let Some(Modal::Form(form)) = &mut self.modal
            && let Some(field) = form.fields.first_mut()
        {
            field.text = text;
        }
    }

    /// Pregunta cómo rellenar el documento con un libro de Excel.
    pub fn ask_merge(&mut self, book: Book, folder: PathBuf) {
        self.open_form(FormKind::Merge { book, folder });
    }

    /// Lo que está escrito en el buscador.
    fn search_text(&self) -> String {
        if self.is_shown { get_text(self.controls.search) } else { String::new() }
    }

    pub fn ask_batch(&mut self, folder: PathBuf) {
        self.open_form(FormKind::Batch(folder));
    }
}
