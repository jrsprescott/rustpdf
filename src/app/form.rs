//! Cuadro de diálogo con un campo de texto y filas de opciones.

use super::*;
use crate::batch::{TASKS, Task};
use crate::cleanup::{Backs, Clean};
use crate::compress::LEVELS;
use crate::convert::megabytes;
use crate::details::{Details, HIDDEN, Hidden, Properties};
use crate::dossier::{Bookmark, Dossier, display_name};
use crate::finder::Results;
use crate::lots::MAX_SHEETS;
use crate::orders::saved;
use crate::pdfium::{Folio, Place};
use crate::resize::Resize;

pub(super) enum FormKind {
    Folio,
    Protect,
    Batch(PathBuf),
    Scan,
    Clean,
    Dossier(Vec<PathBuf>),
    Resize,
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

pub(super) struct Row {
    pub label: &'static str,
    pub options: Vec<String>,
    pub chosen: usize,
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
            (None, FormKind::Compress { sizes }) => {
                let (_, name, about) = LEVELS[self.chosen(0).min(LEVELS.len() - 1)];
                let state = match sizes {
                    None => "Calculando cuánto ocuparía…".to_owned(),
                    Some((now, _)) => format!("Ahora ocupa {}.", megabytes(*now)),
                };
                format!("{name}. {about}. {state}")
            }
            (None, FormKind::Found(found)) => {
                let mut text =
                    format!("«{}» está en {} de {} archivos", found.query, found.found.len(), found.searched);
                if found.found.len() > MAX_FOUND {
                    text.push_str(&format!("; se muestran los {MAX_FOUND} con más coincidencias"));
                }
                text.push_str(&found.pending());
                text
            }
            _ => self.note.to_owned(),
        }
    }
}

/// Resultados que caben en el cuadro.
const MAX_FOUND: usize = 10;

/// Tarea elegida en las filas de los cuadros por lotes.
fn task(task: usize, level: usize) -> Task {
    match TASKS[task.min(TASKS.len() - 1)].0 {
        Task::Compress(_) => Task::Compress(LEVELS[level.min(LEVELS.len() - 1)].0),
        task => task,
    }
}

/// Nombre recortado para que quepa en un botón.
fn short(name: &str) -> String {
    const MAX: usize = 48;
    if name.chars().count() <= MAX { name.to_owned() } else { name.chars().take(MAX - 1).chain(['…']).collect() }
}

/// Posición de cada parte del cuadro.
#[derive(Default)]
pub(super) struct FormLayout {
    pub all: RECT,
    pub note: RECT,
    /// Nombre y recuadro de cada campo.
    pub fields: Vec<(RECT, RECT)>,
    pub labels: Vec<RECT>,
    pub options: Vec<(usize, usize, RECT)>,
}

fn row(label: &'static str, options: &[&'static str]) -> Row {
    Row { label, options: options.iter().map(|o| (*o).to_owned()).collect(), chosen: 0 }
}

const PLACES: [(Place, &str); 4] = [
    (Place::TopRight, "Arriba derecha"),
    (Place::TopLeft, "Arriba izquierda"),
    (Place::BottomRight, "Abajo derecha"),
    (Place::BottomCenter, "Abajo centro"),
];

/// Nivel de compresión que se propone, dentro de [`LEVELS`].
const MEDIUM: usize = 2;

impl App {
    pub(super) fn open_form(&mut self, kind: FormKind) {
        self.close_inline();
        let (title, note, fields, rows) = match &kind {
            FormKind::Folio => (
                "Foliar el documento",
                "Escribe el primer folio tal como debe verse: con ceros o con una palabra delante, por ejemplo «Folio 12».",
                vec![Field::new("Primer folio", "000001")],
                vec![
                    row("Posición", &PLACES.map(|p| p.1)),
                    row("Orden", &["De la primera a la última", "De la última a la primera"]),
                    row("En letras", &["No", "Sí"]),
                ],
            ),
            FormKind::Protect => (
                "Poner contraseña",
                "Se creará una copia cifrada que pide esta contraseña. Si la olvidas, no hay forma de recuperarla.",
                vec![Field::new("Contraseña", "")],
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
                vec![row("Texto buscable", &["Sí", "No"])],
            ),
            FormKind::Clean => (
                "Limpiar escaneo",
                "Solo cambia las hojas escaneadas. Puedes deshacerlo con Ctrl+Z.",
                Vec::new(),
                vec![
                    row("En blanco", &["Quitar", "Dejar"]),
                    row("Torcidas", &["Enderezar", "Dejar"]),
                    row("Giradas", &["Poner del derecho", "Dejar"]),
                    row("Caras", &["Como están", "Intercalar reversos", "Intercalar, reversos en orden"]),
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
                    row("Índice", &["Sí", "No"]),
                    row("Foliar", &["De la primera a la última", "De la última a la primera", "No"]),
                ],
            ),
            FormKind::Resize => (
                "Ajustar páginas",
                "Recortar solo oculta los márgenes; no borra nada. Varias por hoja crea un archivo nuevo.",
                Vec::new(),
                vec![row("Qué hacer", &["Todas en A4", "Recortar márgenes", "2 por hoja", "4 por hoja"])],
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
                vec![Field::new("Nombres", "Documento 1; Documento 2; Documento 3")],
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
                    label: "Abrir",
                    options: found
                        .found
                        .iter()
                        .take(MAX_FOUND)
                        .map(|f| format!("{} · {}", short(&display_name(&f.path)), f.hits))
                        .collect(),
                    chosen: 0,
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
                vec![Field::new("Nombre", &format!("Página {}", page + 1))],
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
                    Row { label: "Archivo", options: names.iter().map(|n| short(n)).collect(), chosen: 0 },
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
                HIDDEN
                    .iter()
                    .filter(|(h, _)| found.hidden.contains(h))
                    .map(|(_, name)| row(name, &["Quitar", "Dejar"]))
                    .collect(),
            ),
            FormKind::Compress { .. } => {
                ("Comprimir PDF", "", Vec::new(), vec![Row { chosen: MEDIUM, ..row("Nivel", &LEVELS.map(|l| l.1)) }])
            }
        };
        let has_field = !fields.is_empty();
        // El foco empieza en lo que ya está elegido.
        let first = rows.first().map(|r| Item::Choice(0, r.chosen));
        let text = fields.first().map(|f| f.text.clone()).unwrap_or_default();
        self.modal = Some(Modal::Form(Box::new(Form { kind, title, note, fields, active: 0, rows, error: None })));
        self.focused = None;
        self.put(self.controls.input, &text);
        self.place();
        if has_field {
            self.focus(self.controls.input);
        } else {
            self.focused = first.or(Some(Item::ModalOk));
            self.focus_document();
            self.redraw();
        }
    }

    pub(super) fn form_layout(&self, form: &Form) -> FormLayout {
        let (w, h) = self.client();
        let (width, pad, line) = (self.px(560), self.px(22), self.px(32));
        let inner = width - pad * 2;
        let label_w = self.px(110);
        let mut l = FormLayout { note: rect(pad, self.px(50), inner, self.px(38)), ..FormLayout::default() };
        let mut y = self.px(100);
        for _ in &form.fields {
            l.fields.push((rect(pad, y, label_w, line), rect(pad + label_w, y, inner - label_w, line)));
            y += line + self.px(12);
        }
        for (r, row) in form.rows.iter().enumerate() {
            l.labels.push(rect(pad, y, label_w, line));
            let mut x = pad + label_w;
            for (o, option) in row.options.iter().enumerate() {
                let size = self.px(option.chars().count() as i32 * 7 + 24);
                if x + size > pad + inner && x > pad + label_w {
                    x = pad + label_w;
                    y += line + self.px(6);
                }
                l.options.push((r, o, rect(x, y, size, line)));
                x += size + self.px(6);
            }
            y += line + self.px(14);
        }
        let height = y + self.px(56);
        let (dx, dy) = ((w - width) / 2, (h - height) / 2);
        let shift = |r: &mut RECT| {
            *r = RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy };
        };
        shift(&mut l.note);
        l.fields.iter_mut().for_each(|(a, b)| [a, b].into_iter().for_each(shift));
        l.labels.iter_mut().for_each(shift);
        l.options.iter_mut().for_each(|o| shift(&mut o.2));
        l.all = rect(dx, dy, width, height);
        l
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
            FormKind::Folio => match Folio::parse(&text) {
                Some((prefix, first, digits)) => {
                    self.worker.edit(Edit::Folio(Folio {
                        prefix,
                        first,
                        digits,
                        place: PLACES[chosen(0).min(PLACES.len() - 1)].0,
                        descending: chosen(1) == 1,
                        in_words: chosen(2) == 1,
                    }));
                    return None;
                }
                None => "El primer folio debe terminar en un número, por ejemplo 000125.",
            },
            FormKind::Protect if text.is_empty() => "Escribe una contraseña.",
            FormKind::Protect if text.len() > crate::crypt::MAX_PASSWORD => "La contraseña es demasiado larga.",
            FormKind::Protect => return Some(Action::Export(Export::Protect(text))),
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
                let first_folio = (chosen(1) < 2).then(|| value(3));
                if first_folio.as_deref().is_some_and(|f| Folio::parse(f).is_none()) {
                    "El primer folio debe terminar en un número, por ejemplo 000001."
                } else {
                    let dossier = Dossier {
                        title: value(0),
                        number: value(1),
                        office: value(2),
                        has_index: chosen(0) == 0,
                        first_folio,
                        descending: chosen(1) == 1,
                    };
                    return Some(Action::Dossier(files.clone(), dossier));
                }
            }
            FormKind::Resize => match chosen(0) {
                n @ (2 | 3) => return Some(Action::Make(Make::PerSheet(if n == 2 { 2 } else { 4 }))),
                n => {
                    self.worker.order(Order::Resize(if n == 0 { Resize::A4 } else { Resize::Trim }));
                    return None;
                }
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
        };
        form.error = Some(error);
        self.modal = Some(Modal::Form(form));
        self.place();
        self.focus(self.controls.input);
        None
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
                row.options = LEVELS
                    .iter()
                    .zip(found)
                    .map(|((_, name, _), size)| match saved(now, size) {
                        0 => format!("{name} · no reduce"),
                        less => format!("{name} · ≈ {} (−{less} %)", megabytes(size)),
                    })
                    .collect();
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
            let text = format!("{state} en {} archivos{}", found.searched, found.pending());
            self.tell(&text);
        } else if self.modal.is_none() {
            self.open_form(FormKind::Found(found));
        }
    }

    pub fn ask_batch(&mut self, folder: PathBuf) {
        self.open_form(FormKind::Batch(folder));
    }
}
