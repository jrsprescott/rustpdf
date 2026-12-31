//! Estado de la ventana. La entrada está en `input` y el dibujo en `paint`.

mod access;
mod bar;
mod chat;
mod dialog;
mod elements;
mod form;
mod functions;
mod input;
mod narration;
mod paint;

pub use elements::{Look, SIZES, field_on_page};
pub use input::Pointer;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HFONT, InvalidateRect};
use windows_sys::Win32::UI::Controls::{EM_SETMARGINS, EM_SETSEL};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EC_LEFTMARGIN, EC_RIGHTMARGIN, GetClientRect, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, KillTimer,
    MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, SetCursor, SetTimer, SetWindowTextW, ShowWindow, WM_SETFONT,
};

use crate::batch::Task;
use crate::convert::{Export, Finished};
use crate::crypt::{Lock, Rights};
use crate::dossier::Dossier;
use crate::gfx::{self, rect, text_width};
use crate::layout::{Anchor, Fit, Layout, PxRect};
use crate::lots::Marker;
use crate::orders::{self, Ask, Make, Order, TranslatedAs};
use crate::pdfium::{
    AnnotInfo, Dash, Edit, Ends, Flow, Flush, LineInfo, Link, PdfError, RawSignature, Region, Rgb, Target, Typed,
};
use crate::phrase::{Case, ListMark};
use crate::recovery::Orphan;
use crate::relayout::Unit;
use crate::ribbon::{self, Button, COLORS, Cell, Cmd, Kind, Tab, Tint, Tool, WIDTHS};
use crate::seals::Draft;
use crate::settings::Settings;
use crate::sign::Signing;
use crate::signature::Signature;
use crate::stamps::{self, Saved, Stamp};
use crate::text::{PageText, Rect};
use crate::theme::{DARK, LIGHT, Theme};
use crate::threats::Threat;
use crate::update::{self, Installer, Release};
use crate::wide;
use crate::worker::{Change, Event, FontRequest, Outline, Source, Status, Worker};
use chat::Chat;
use form::{Form, FormKind};
use narration::Narration;

/// Por encima de este tamaño solo se dibuja la zona visible, para acotar la memoria.
const MAX_FULL_PAGE_PIXELS: i64 = 5_000_000;
const ZOOM_STEP: f64 = 1.2;
const TITLE_H: i32 = 46;
const RIBBON_H: i32 = 84;
/// Alto del nombre de cada grupo de la cinta.
const GROUP_H: i32 = 15;
/// Espacio entre los colores y la letra.
const LETTER_GAP: i32 = 10;
const BANNER_H: i32 = 34;
/// Franja de versión nueva: más alta para que se note.
const UPDATE_H: i32 = 46;
/// Franja de documentos abiertos.
const DOCS_H: i32 = 34;
const STATUS_H: i32 = 32;
const SIDE_W: i32 = 190;
const THUMB_W: i32 = 116;
/// Alto de la ficha de cada firma.
const CARD_H: i32 = 290;
/// Miniaturas que se conservan en memoria.
const MAX_THUMBS: usize = 80;
pub const TIMER_SCROLL: usize = 1;
pub const TIMER_NOTICE: usize = 2;
/// El 3 lo usa la ventana.
pub const TIMER_POINTER: usize = 4;

/// Acción que abre ventanas de Windows y por eso se ejecuta fuera del préstamo del estado.
/// Botón que abre una lista: izquierda, arriba, derecha y abajo.
pub type Zone = [i32; 4];

fn zone(r: RECT) -> Zone {
    [r.left, r.top, r.right, r.bottom]
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    OpenDialog,
    /// Abrir un archivo concreto, tras preguntar por los cambios sin guardar.
    OpenPath(PathBuf),
    Save,
    SaveAs,
    PrintDialog,
    FullScreen,
    Slides,
    /// Preguntar si se instala la versión descargada.
    OfferInstall(Installer),
    /// Cerrar todo e instalarla.
    Install(Installer),
    Close,
    Copy(String),
    /// Copiar una imagen: ancho, alto y puntos.
    CopyImage(i32, i32, Vec<u32>),
    /// Pasar el documento a otra ventana, al lado.
    TwoWindows,
    /// Abrir lo que quedó abierto la última vez.
    Reopen,
    Browse(String),
    ShowError(String),
    /// Elegir una imagen para colocarla; si es una firma, se ofrece guardarla.
    ChooseStamp {
        is_signature: bool,
    },
    /// Menú con las fuentes instaladas, o con los tamaños, en un punto de la ventana.
    PickFont(Zone),
    PickSize(Zone),
    /// Menú con las pestañas que no caben.
    PickTab(Zone),
    ChooseBatch,
    Scan {
        with_text: bool,
    },
    Compare(crate::compare::Look),
    /// Confirmar la censura.
    Redact,
    ShowLog,
    /// Mostrar otro documento abierto.
    Activate(usize),
    /// Avanzar o retroceder entre los documentos abiertos.
    NextTab {
        forward: bool,
    },
    /// Cerrar un documento, o el actual.
    CloseTab(Option<usize>),
    InsertPdf,
    Export(Export),
    Make(Make),
    /// Elegir el certificado con que se firmará este documento.
    ChooseCertificate,
    /// Elegir varios archivos y el certificado con que se firmarán.
    ChooseToSign,
    /// Elegir los formularios que se reúnen en una hoja de Excel.
    ChooseForms,
    /// Elegir el Excel con que se rellena el documento.
    ChooseBook,
    /// Firmar esos archivos o, si no hay ninguno, este documento.
    Sign(Box<Signing>, Vec<PathBuf>),
    /// Elegir el logo que acompañará a la firma, y firmar.
    ChooseEmblem(Box<Signing>, Vec<PathBuf>),
    SplitLot {
        marker: Marker,
        template: String,
    },
    Sheets(Vec<String>),
    Repair,
    ChooseSearchFolder,
    /// Abrir un archivo encontrado y buscar en él lo mismo.
    OpenHit {
        path: PathBuf,
        query: String,
    },
    /// Elegir una carpeta para vigilar, o dejar de hacerlo.
    ToggleWatch,
    Watch(PathBuf, Task),
    ChooseDossier,
    Dossier(Vec<PathBuf>, Dossier),
    ChooseAttachment,
    /// Elegir un modelo para el asistente guardado en un archivo.
    ChooseModel,
    SaveAttachment {
        at: usize,
        name: String,
    },
    FromOffice(Kind),
    FromImages,
    Merge,
    Confirm(&'static str, Box<Edit>),
    /// Falta la fuente original: se pregunta si descargarla.
    MissingFont {
        version: u64,
        edit: Box<Edit>,
        font: FontRequest,
    },
    Launch(PathBuf),
    Reveal(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Thumbs,
    Outline,
    Signatures,
}

/// Zona sensible al ratón fuera de la página.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Item {
    Ribbon(&'static Button),
    Small(&'static Button),
    Card(&'static Button),
    OpenBig,
    Tab(Tab),
    /// Pestañas que no caben.
    MoreTabs,
    Color(Rgb),
    Width(f32),
    /// Fuente, tamaño y estilo de lo que se escribe.
    Font,
    Size,
    Bold,
    Italic,
    Underline,
    Strike,
    Flush(Flush),
    /// Interlineado, en centésimas.
    Spacing(u16),
    List(ListMark),
    Case(Case),
    /// Barra de lo elegido: desplegables y lo que ofrecen.
    Drop(bar::Drop),
    Dash(Dash),
    Fill(Option<Rgb>),
    Opacity(u8),
    Ends(Ends),
    /// Valor de un área encima de la figura, o debajo.
    Above(bool),
    Unit(usize),
    Ratio(u32),
    MoreScales,
    /// Dar por bueno lo que se dibujó, escribió o eligió.
    Accept,
    /// Quitar la última esquina del área que se mide.
    CornerBack,
    /// Editar o borrar lo elegido.
    EditPicked,
    DeletePicked,
    /// Fila del panel de elementos, y sus botones.
    Element(usize),
    ElementEdit(usize),
    ElementDelete(usize),
    ElementsClose,
    Side(Side),
    Recent(usize),
    /// Abrir lo de la última vez.
    Reopen,
    Banner,
    /// Aviso de contenido peligroso, y su botón de cerrar.
    Danger,
    DangerClose,
    /// Botones de la franja de versión nueva.
    Update,
    UpdateNotes,
    UpdateClose,
    /// Documento abierto, y su botón de cerrar.
    Doc(usize),
    DocClose(usize),
    ModalOk,
    ModalCancel,
    /// Aspa de la esquina.
    ModalClose,
    ModalClear,
    ModalKeep,
    /// Campo de texto de un cuadro que ahora no se está escribiendo.
    Field(usize),
    /// Fila y opción de un cuadro.
    Choice(usize, usize),
    /// Firma guardada, y su botón de borrar.
    Saved(usize),
    Forget(usize),
    ToastOpen,
    ToastShow,
    ToastClose,
    ChatClose,
    ChatClear,
    ChatSend,
    ChatStop,
    ChatSummary,
    /// Abrir las preguntas guardadas, o hacer una de ellas.
    ChatQuestions,
    ChatSaved(usize),
    /// Copiar la respuesta de ese número.
    ChatCopy(usize),
    /// Mensaje que cita una página, y cuál.
    ChatPage(usize, usize),
    /// Descargar un modelo.
    ChatModel(usize),
    ChatImport,
}

/// Si dos rutas llevan al mismo archivo; Windows no distingue mayúsculas.
pub fn is_same_file(a: &Path, b: &Path) -> bool {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    // Consultar el disco solo hace falta si el nombre coincide.
    lower(a) == lower(b)
        || (name(a) == name(b) && matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b))
}

impl Item {
    /// Pertenece a un cuadro de diálogo.
    fn is_modal(self) -> bool {
        matches!(
            self,
            Self::ModalOk
                | Self::ModalCancel
                | Self::ModalClose
                | Self::ModalClear
                | Self::ModalKeep
                | Self::Choice(..)
                | Self::Field(_)
                | Self::Saved(_)
                | Self::Forget(_)
        )
    }
}

#[derive(Clone, Copy)]
struct Hot {
    rect: RECT,
    item: Item,
}

struct Bitmap {
    region: Region,
    pixels: Vec<u32>,
    /// El contenido cambió: sirve mientras llega el nuevo.
    is_stale: bool,
}

struct PageInfo {
    text: PageText,
    links: Vec<Link>,
    annots: Vec<AnnotInfo>,
}

type TextPos = (usize, usize);
type Point = (f32, f32);

#[derive(Default)]
struct Hits {
    pages: BTreeMap<usize, Vec<Vec<Rect>>>,
    current: Option<(usize, usize)>,
    total: usize,
    searching: bool,
    /// El documento cambió después: las posiciones pueden no coincidir.
    is_stale: bool,
}

enum State {
    Empty,
    Loading,
    Password { wrong: bool },
    Failed(String),
    Ready,
}

/// Arrastre en curso.
enum Drag {
    None,
    Text,
    Pan {
        from: (i32, i32),
        scroll: (f64, f64),
    },
    Stroke {
        page: usize,
        points: Vec<Point>,
    },
    Shape {
        page: usize,
        from: Point,
        to: Point,
    },
    Object {
        page: usize,
        target: Target,
        original: Rect,
        grip: Grip,
        from: Point,
        rect: Rect,
    },
    ScrollBar {
        offset: f64,
    },
    Signature,
    /// Borde derecho del texto que se escribe.
    Edge,
    /// Páginas que se llevan a otro sitio en el panel, y ante cuál quedarían.
    Pages {
        pages: Vec<usize>,
        from: i32,
        before: Option<usize>,
    },
}

/// Grupo de la cinta, ya colocado.
struct Group {
    name: &'static str,
    cells: &'static [Cell],
    /// Solo con iconos, por falta de sitio.
    is_small: bool,
    /// Ancho de esos iconos.
    icon: i32,
    rect: RECT,
}

/// Lado de cada muestra de color o de grosor.
fn swatch(is_small: bool) -> i32 {
    if is_small { 20 } else { 24 }
}

/// Anchos del espacio inicial, la fuente, el tamaño, la negrita y la cursiva.
fn letter(is_small: bool) -> [i32; 5] {
    if is_small { [LETTER_GAP, 96, 42, 24, 24] } else { [LETTER_GAP, 132, 48, 28, 28] }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    Body,
    /// Esquina: derecha, abajo.
    Corner(bool, bool),
    /// Punto de una medida.
    Point(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Prompt {
    Note {
        page: usize,
        at: Point,
    },
    EditNote {
        page: usize,
        annot: usize,
    },
    Watermark,
    /// Muestra un texto obtenido del documento, para corregirlo y copiarlo.
    Result,
}

enum Modal {
    Text { purpose: Prompt, title: &'static str },
    Signature { strokes: Vec<Vec<Point>>, keep: bool, saved: Vec<(Saved, Preview)> },
    Form(Box<Form>),
}

/// Imagen reducida de una firma guardada; las dibujadas se trazan directamente.
type Preview = Option<(Vec<u32>, i32, i32)>;

/// Texto que se escribe directamente sobre la página.
struct Inline {
    page: usize,
    /// Esquina superior izquierda.
    at: Point,
    size: f32,
    kind: InlineKind,
    font: HFONT,
}

enum InlineKind {
    New {
        arrow_to: Option<Point>,
    },
    /// Texto ya insertado que se vuelve a editar, y la zona que ocupa.
    Again {
        annot: usize,
        original: Box<Typed>,
        cover: Rect,
    },
    /// Línea que ya estaba en el documento.
    Line(Box<LineEdit>),
}

/// Línea del documento que se está cambiando.
struct LineEdit {
    line: LineInfo,
    /// El párrafo entero, si es lo que se cambia.
    paragraph: Option<Unit>,
    /// Versión del documento a la que pertenece.
    version: u64,
    /// Letra con que se abrió, y la que estaba elegida para escribir.
    look: Pen,
    before: Pen,
}

/// Letra con que se escribe.
#[derive(Debug, Clone, PartialEq)]
struct Pen {
    font: String,
    bold: bool,
    italic: bool,
    size: f32,
    color: Rgb,
    flow: Flow,
}

struct Toast {
    text: String,
    path: PathBuf,
}

struct Fonts {
    text: HFONT,
    small: HFONT,
    bold: HFONT,
    title: HFONT,
    icons: HFONT,
    /// Flecha de una lista desplegable.
    mini: HFONT,
    ribbon: HFONT,
    mark: HFONT,
    /// Título de un cuadro o de un panel.
    heading: HFONT,
    /// Explicaciones.
    note: HFONT,
}

impl Fonts {
    fn new(px: impl Fn(i32) -> i32) -> Self {
        Self {
            text: gfx::font("Segoe UI", px(14), 400),
            small: gfx::font("Segoe UI", px(12), 400),
            bold: gfx::font("Segoe UI Semibold", px(14), 600),
            title: gfx::font("Segoe UI Semibold", px(26), 600),
            icons: gfx::icon_font(px(16)),
            mini: gfx::icon_font(px(9)),
            ribbon: gfx::icon_font(px(21)),
            mark: gfx::font("Segoe UI Semibold", px(20), 600),
            heading: gfx::font("Segoe UI Semibold", px(18), 600),
            note: gfx::font("Segoe UI", px(13), 400),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        let first = [self.text, self.small, self.bold, self.title, self.icons, self.ribbon, self.mark];
        for f in first.into_iter().chain([self.heading, self.note, self.mini]) {
            // SAFETY: fuente propia que ya no está seleccionada en ningún contexto.
            unsafe { DeleteObject(f) };
        }
    }
}

#[derive(Clone, Copy)]
pub struct Controls {
    pub page: HWND,
    pub search: HWND,
    pub password: HWND,
    /// Texto sobre la página y cuadros de diálogo.
    pub input: HWND,
    /// Pregunta para el asistente.
    pub ask: HWND,
}

pub struct App {
    hwnd: HWND,
    pub controls: Controls,
    fonts: Fonts,
    pub worker: Worker,
    pub theme: Theme,
    settings: Rc<RefCell<Settings>>,
    dpi: i32,
    /// Es la pestaña que se ve: solo ella puede tocar los campos de texto, compartidos por todas.
    is_shown: bool,
    /// Nombres de los documentos abiertos y cuál es este.
    docs: Vec<String>,
    doc_at: usize,
    /// Búsqueda escrita, mientras la pestaña no se ve.
    query: String,
    /// Elemento de la ventana con el foco del teclado.
    focused: Option<Item>,
    /// Se abrió con contraseña.
    has_password: bool,
    /// Lo que permite quien protegió el documento.
    rights: Rights,
    orphan: Option<Orphan>,
    /// Zonas marcadas para censurar, todavía sin aplicar.
    censor: Vec<(usize, Rect)>,
    is_redacting: bool,
    is_saving: bool,
    state: State,
    tried_password: bool,
    path: Option<PathBuf>,
    status: Status,
    locked: bool,
    signatures: Vec<Signature>,
    /// Lo mismo, tal como está en el archivo.
    raw_signatures: Vec<RawSignature>,
    /// Ya se avisó de que las copias de un documento firmado pierden la firma.
    warned_copy: bool,
    outline: Outline,
    /// Lo que se buscará en cuanto se abra el documento.
    pending_search: Option<String>,
    /// Selección que se traducirá cuando terminen de bajar los idiomas.
    pending_translation: (Option<String>, TranslatedAs),
    /// Página que se leerá al terminar la descarga; ninguna si es todo el documento.
    pending_reading: Option<usize>,
    /// Marcador elegido en el panel.
    outline_at: Option<usize>,
    tab: Tab,
    tool: Tool,
    color: Rgb,
    highlight: Rgb,
    width: f32,
    dash: Dash,
    /// De 0 a 100.
    opacity: u8,
    fill: Option<Rgb>,
    ends: Ends,
    /// Formato de los párrafos que se escriben.
    flow: Flow,
    /// Partes de la barra que el campo de escritura deja a la vista.
    uncovered: std::cell::Cell<[Zone; 3]>,
    /// Letra de las medidas, en puntos.
    label_size: f32,
    is_above: bool,
    /// Desplegable abierto en la barra de lo elegido.
    dropped: Option<bar::Drop>,
    /// Herramienta con la que se dibujó lo elegido: vuelve al aceptarlo.
    again: Option<Tool>,
    /// Letra con la que se escribe sobre la página.
    font: String,
    text_size: f32,
    bold: bool,
    italic: bool,
    tint: Tint,
    layout: Layout,
    fit: Fit,
    scroll: (f64, f64),
    bitmaps: HashMap<usize, Bitmap>,
    pages: HashMap<usize, PageInfo>,
    requested: HashSet<usize>,
    selection: Option<(TextPos, TextPos)>,
    drag: Drag,
    hits: Hits,
    hots: Vec<Hot>,
    hover: Option<Item>,
    /// Contenido de la nota bajo el ratón y su posición.
    hover_note: Option<(String, (i32, i32))>,
    zoom_label: RECT,
    hits_label: RECT,
    count_label: RECT,
    search_box: RECT,
    side: Side,
    side_scroll: i32,
    thumbs: HashMap<usize, (Region, Vec<u32>)>,
    marked: BTreeSet<usize>,
    mark_anchor: usize,
    picked: Option<(usize, Target, Rect)>,
    /// Datos de lo elegido, si es algo insertado. Se consultan con `picked_info`.
    picked_data: Option<AnnotInfo>,
    /// Lo elegido es un texto del propio documento.
    is_text_picked: bool,
    /// Falta saber qué quedó elegido tras un cambio: hasta entonces su número puede ser de otro.
    is_awaiting: bool,
    /// Lo insertado en cada página, para el panel.
    elements: BTreeMap<usize, Vec<AnnotInfo>>,
    /// Ya se pidió lo insertado en todo el documento.
    lists_elements: bool,
    elements_scroll: i32,
    stamp: Option<Stamp>,
    /// Sello que se colocará con un clic, y si va en todas las páginas.
    seal: Option<(Draft, bool)>,
    threats: Vec<Threat>,
    /// Lo que se quitó: vuelve si se deshace.
    disarmed: Vec<Threat>,
    is_disarming: bool,
    chat: Chat,
    narration: Option<Narration>,
    /// Lecturas en voz alta empezadas, para no confundir el aviso de una con otra.
    narrated: u32,
    /// Área que se está midiendo: página, esquinas marcadas y dónde está el ratón.
    outline_drawn: Option<(usize, Vec<Point>, Point)>,
    modal: Option<Modal>,
    inline: Option<Inline>,
    /// Página con un campo de formulario que recibe el teclado.
    form: Option<usize>,
    notice: Option<(String, bool)>,
    progress: Option<String>,
    toast: Option<Toast>,
    /// Lo que se hará cuando termine de guardarse.
    after_save: Option<Action>,
    full_screen: bool,
    slides: Option<Slides>,
    auto_scroll: bool,
    shown_page: usize,
}

/// Vista a la que se vuelve al terminar una presentación.
struct Slides {
    fit: Fit,
    columns: usize,
    was_full_screen: bool,
    /// Giro acumulado de la rueda: los paneles táctiles la mueven por fracciones.
    wheel: f64,
}

impl App {
    pub fn new(hwnd: HWND, controls: Controls, worker: Worker, dpi: u32, settings: Rc<RefCell<Settings>>) -> Self {
        let letter = settings.borrow().letter.clone();
        let mut app = Self {
            hwnd,
            controls,
            fonts: Fonts::new(|v| v),
            worker,
            theme: if settings.borrow().is_dark { DARK } else { LIGHT },
            settings,
            dpi: 96,
            is_shown: false,
            docs: Vec::new(),
            doc_at: 0,
            query: String::new(),
            focused: None,
            has_password: false,
            rights: Rights::ALL,
            orphan: None,
            censor: Vec::new(),
            is_redacting: false,
            is_saving: false,
            state: State::Empty,
            tried_password: false,
            path: None,
            status: Status::default(),
            locked: false,
            signatures: Vec::new(),
            raw_signatures: Vec::new(),
            warned_copy: false,
            outline: Vec::new(),
            pending_search: None,
            pending_translation: (None, TranslatedAs::default()),
            pending_reading: None,
            outline_at: None,
            tab: Tab::Home,
            tool: Tool::Select,
            color: COLORS[4],
            highlight: COLORS[0],
            width: WIDTHS[1],
            dash: Dash::Solid,
            opacity: 100,
            fill: None,
            ends: Ends::Arrows,
            flow: Flow::default(),
            uncovered: Default::default(),
            label_size: crate::pdfium::MEASURE_SIZE,
            is_above: false,
            dropped: None,
            again: None,
            font: letter.font,
            text_size: letter.tenths as f32 / 10.0,
            bold: letter.bold,
            italic: letter.italic,
            tint: Tint::None,
            layout: Layout::default(),
            fit: Fit::Width,
            scroll: (0.0, 0.0),
            bitmaps: HashMap::new(),
            pages: HashMap::new(),
            requested: HashSet::new(),
            selection: None,
            drag: Drag::None,
            hits: Hits::default(),
            hots: Vec::new(),
            hover: None,
            hover_note: None,
            zoom_label: RECT::default(),
            hits_label: RECT::default(),
            count_label: RECT::default(),
            search_box: RECT::default(),
            side: Side::Thumbs,
            side_scroll: 0,
            thumbs: HashMap::new(),
            marked: BTreeSet::new(),
            mark_anchor: 0,
            picked: None,
            picked_data: None,
            is_text_picked: false,
            is_awaiting: false,
            elements: BTreeMap::new(),
            lists_elements: false,
            elements_scroll: 0,
            stamp: None,
            seal: None,
            threats: Vec::new(),
            disarmed: Vec::new(),
            is_disarming: false,
            chat: Chat::default(),
            narration: None,
            narrated: 0,
            outline_drawn: None,
            modal: None,
            inline: None,
            form: None,
            notice: None,
            progress: None,
            toast: None,
            after_save: None,
            full_screen: false,
            slides: None,
            auto_scroll: false,
            shown_page: usize::MAX,
        };
        app.set_dpi(dpi);
        app
    }

    /// Lo que necesita otra pestaña de la misma ventana.
    pub fn shared(&self) -> (Controls, Rc<RefCell<Settings>>) {
        (self.controls, Rc::clone(&self.settings))
    }

    /// Escribe en un campo compartido, solo si esta pestaña es la que se ve.
    fn put(&self, control: HWND, text: &str) {
        if self.is_shown {
            set_text(control, text);
        }
    }

    /// Deja de verse: suelta lo que se puede volver a dibujar.
    pub fn park(&mut self) {
        self.close_modal(false);
        self.close_inline();
        self.remember_page();
        self.set_auto_scroll(false);
        self.stop_narration();
        self.outline_drawn = None;
        self.query = get_text(self.controls.search);
        self.bitmaps.clear();
        self.thumbs.clear();
        self.pages.clear();
        self.requested.clear();
        self.selection = None;
        self.drag = Drag::None;
        self.hover = None;
        self.hover_note = None;
        self.focused = None;
        self.is_shown = false;
    }

    pub fn resume(&mut self, dpi: u32, full_screen: bool) {
        self.is_shown = true;
        self.full_screen = full_screen;
        self.theme = if self.settings.borrow().is_dark { DARK } else { LIGHT };
        self.shown_page = usize::MAX;
        self.set_dpi(dpi);
        self.put(self.controls.search, &self.query);
        self.put(self.controls.password, "");
        self.refresh_model();
        self.resize();
        match self.state {
            State::Password { .. } => self.focus(self.controls.password),
            _ => self.focus_document(),
        }
        if let Some((text, is_warning)) = self.notice.take() {
            self.set_notice(&text, is_warning);
        }
    }

    /// Actualiza la franja de documentos abiertos.
    pub fn set_docs(&mut self, docs: Vec<String>, at: usize) {
        if self.docs != docs || self.doc_at != at {
            let resizes = (self.docs.len() > 1) != (docs.len() > 1);
            (self.docs, self.doc_at) = (docs, at);
            if resizes {
                self.resize()
            } else {
                self.place()
            }
            self.redraw();
        }
    }

    /// Nombre corto para la franja, con un asterisco si tiene cambios.
    pub fn doc_name(&self) -> String {
        let name = self.file_name();
        let name = if name.is_empty() { crate::i18n::tr("Inicio").into_owned() } else { name };
        format!("{}{name}", if self.is_dirty() { "*" } else { "" })
    }

    /// No tiene ningún documento: se puede abrir otro aquí.
    pub fn is_free(&self) -> bool {
        matches!(self.state, State::Empty | State::Failed(_))
    }

    pub fn is_opening_or_open(&self, path: &Path) -> bool {
        !self.is_free() && self.path.as_deref().is_some_and(|p| is_same_file(p, path))
    }

    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    pub fn set_dpi(&mut self, dpi: u32) {
        self.dpi = dpi.max(96) as i32;
        let dpi = self.dpi;
        self.fonts = Fonts::new(|v| v * dpi / 96);
        if self.is_shown {
            let c = &self.controls;
            for edit in [c.page, c.search, c.password, c.input, c.ask] {
                set_font(edit, self.fonts.text);
            }
        }
        self.thumbs.clear();
    }

    pub fn redraw(&self) {
        self.uncover_bar();
        if self.is_shown {
            // SAFETY: ventana propia.
            unsafe { InvalidateRect(self.hwnd, ptr::null(), 0) };
        }
    }

    /// Vuelve a dibujar solo una zona: un trazo debe seguir al ratón sin retraso.
    fn redraw_zone(&self, r: RECT) {
        if self.is_shown {
            // SAFETY: ventana propia y recuadro local.
            unsafe { InvalidateRect(self.hwnd, &r, 0) };
        }
    }

    fn client(&self) -> (i32, i32) {
        let mut r = RECT::default();
        // SAFETY: ventana propia y estructura local.
        unsafe { GetClientRect(self.hwnd, &mut r) };
        (r.right, r.bottom)
    }

    fn has_side(&self) -> bool {
        self.is_ready() && self.settings.borrow().shows_side && !self.full_screen
    }

    /// Zona donde se ven las páginas.
    fn area(&self) -> RECT {
        let (w, h) = self.client();
        if self.full_screen {
            return rect(0, 0, w, h);
        }
        let banner = self.banners() + self.docs_height();
        let left = if self.has_side() { self.px(SIDE_W) } else { 0 };
        let top = self.px(TITLE_H + RIBBON_H + banner);
        let right = if self.has_chat() { w - self.px(chat::CHAT_W) } else { w };
        let right = if self.has_elements() { right - self.px(elements::ELEMENTS_W) } else { right };
        RECT { left, top, right: right.max(left + 1), bottom: (h - self.px(STATUS_H)).max(top + 1) }
    }

    /// Alto de las franjas de aviso, sin escalar: versión nueva, firma digital y contenido peligroso.
    fn banners(&self) -> i32 {
        let document = if self.is_ready() { i32::from(self.locked) + i32::from(!self.threats.is_empty()) } else { 0 };
        self.update_height() + document * BANNER_H
    }

    fn update_height(&self) -> i32 {
        if update::shown().is_some() { UPDATE_H } else { 0 }
    }

    fn update_rect(&self) -> RECT {
        rect(0, self.px(TITLE_H + RIBBON_H + self.docs_height()), self.client().0, self.px(UPDATE_H))
    }

    /// Alto de la franja de documentos, sin escalar: solo aparece si hay más de uno.
    fn docs_height(&self) -> i32 {
        if self.docs.len() > 1 { DOCS_H } else { 0 }
    }

    fn view(&self) -> (f64, f64) {
        let a = self.area();
        (f64::from(a.right - a.left), f64::from(a.bottom - a.top))
    }

    fn is_ready(&self) -> bool {
        matches!(self.state, State::Ready)
    }

    pub fn page_count(&self) -> usize {
        if self.is_ready() { self.layout.len() } else { 0 }
    }

    pub fn current_page(&self) -> usize {
        self.layout.current(self.scroll.1)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn file_name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Título de la ventana; el asterisco indica cambios sin guardar.
    pub fn title(&self) -> String {
        match self.file_name() {
            name if name.is_empty() => "RustPDF".into(),
            name => format!("{}{name} - RustPDF", if self.status.dirty { "*" } else { "" }),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.is_ready() && (self.status.dirty || self.worker.has_pending())
    }

    pub fn set_full_screen(&mut self, on: bool) {
        self.full_screen = on;
        self.resize();
    }

    pub fn is_full_screen(&self) -> bool {
        self.full_screen
    }

    // ---- Presentación ----

    pub fn is_presenting(&self) -> bool {
        self.slides.is_some()
    }

    /// Muestra una página por pantalla. La ventana ya debe ocupar todo el monitor.
    pub fn start_slides(&mut self, was_full_screen: bool) {
        if !self.is_ready() || self.is_presenting() {
            return;
        }
        let page = self.current_page();
        self.set_auto_scroll(false);
        self.selection = None;
        self.picked = None;
        self.focused = None;
        self.hover_note = None;
        self.toast = None;
        self.slides = Some(Slides { fit: self.fit, columns: self.layout.columns(), was_full_screen, wheel: 0.0 });
        self.layout.set_columns(1);
        self.layout.set_slides(true);
        self.arrange(Some(Anchor { page, fx: 0.0, fy: 0.0 }), (0.0, 0.0));
        self.place();
        self.focus_document();
        self.wake_pointer();
        self.tell("Flechas o clic para pasar de página · Esc para salir");
    }

    /// Vuelve a la vista anterior, en la página que se estaba mostrando. Dice si ya había pantalla completa antes.
    pub fn stop_slides(&mut self) -> bool {
        let Some(before) = self.slides.take() else { return self.full_screen };
        let page = self.current_page();
        self.layout.set_slides(false);
        self.layout.set_columns(before.columns);
        self.fit = before.fit;
        self.notice = None;
        // SAFETY: ventana propia.
        unsafe { KillTimer(self.hwnd, TIMER_POINTER) };
        self.arrange(Some(Anchor { page, fx: 0.0, fy: 0.0 }), (0.0, self.margin()));
        self.place();
        before.was_full_screen
    }

    fn step_slide(&mut self, forward: bool) {
        // La ayuda del principio no debe tapar lo que se expone.
        self.notice = None;
        let page = self.current_page();
        self.go_to(if forward { page + 1 } else { page.saturating_sub(1) });
    }

    /// Muestra el puntero y lo esconde si pasa un rato quieto.
    fn wake_pointer(&self) {
        const IDLE_MS: u32 = 2000;
        // SAFETY: ventana propia; el temporizador llega como mensaje.
        unsafe { SetTimer(self.hwnd, TIMER_POINTER, IDLE_MS, None) };
    }

    // ---- Documento ----

    pub fn open(&mut self, source: Source) {
        self.remember_page();
        self.close_inline();
        self.path = Some(source.path.clone());
        self.has_password = source.password.is_some();
        self.rights = Rights::ALL;
        self.orphan = source.orphan.clone();
        self.censor.clear();
        self.is_redacting = false;
        self.is_saving = false;
        self.after_save = None;
        self.focused = None;
        self.query.clear();
        self.state = State::Loading;
        self.tried_password = false;
        self.status = Status::default();
        self.locked = false;
        self.signatures.clear();
        self.raw_signatures.clear();
        self.threats.clear();
        self.disarmed.clear();
        self.is_disarming = false;
        self.chat.clear();
        self.warned_copy = false;
        self.outline.clear();
        self.outline_at = None;
        let columns = self.layout.columns();
        self.layout = Layout::default();
        self.layout.set_columns(columns);
        self.bitmaps.clear();
        self.pages.clear();
        self.requested.clear();
        self.thumbs.clear();
        self.marked.clear();
        self.selection = None;
        self.drag = Drag::None;
        self.picked = None;
        self.is_awaiting = false;
        self.elements.clear();
        self.lists_elements = false;
        self.elements_scroll = 0;
        self.stamp = None;
        self.seal = None;
        self.modal = None;
        self.form = None;
        self.hits = Hits::default();
        self.notice = None;
        self.toast = None;
        self.side = Side::Thumbs;
        self.side_scroll = 0;
        self.scroll = (0.0, 0.0);
        self.shown_page = usize::MAX;
        self.set_auto_scroll(false);
        self.set_tool(Tool::Select);
        self.put(self.controls.search, "");
        self.put(self.controls.password, "");
        self.worker.open(source);
        self.resize();
    }

    /// Guarda en los ajustes la página en la que va la lectura.
    pub fn remember_page(&mut self) {
        if self.is_ready()
            && let Some(path) = &self.path
        {
            self.settings.borrow_mut().remember(path, self.layout.current(self.scroll.1));
            self.settings.borrow().save();
        }
    }

    /// Envía la contraseña escrita por el usuario.
    pub fn submit_password(&mut self) {
        self.open_with(get_text(self.controls.password));
    }

    /// Vuelve a abrir el documento con otra contraseña.
    fn open_with(&mut self, password: String) {
        if let Some(path) = self.path.clone()
            && !password.is_empty()
        {
            let orphan = self.orphan.clone();
            self.open(Source { path, password: Some(password), orphan });
            self.tried_password = true;
        }
    }

    /// Quien llama confirma antes lo que se esté escribiendo.
    pub fn save(&mut self, path: Option<PathBuf>, then: Option<Action>) {
        if let Some(path) = path.or_else(|| self.path.clone()) {
            self.after_save = then;
            self.is_saving = true;
            self.progress = Some("Guardando…".into());
            self.worker.change(Change::Save(path));
            self.redraw();
        }
    }

    /// Si se está guardando, deja `then` para cuando termine y devuelve `true`.
    pub fn after_saving(&mut self, then: &Action) -> bool {
        if self.is_saving {
            self.after_save = Some(then.clone());
        }
        self.is_saving
    }

    pub fn is_saving(&self) -> bool {
        self.is_saving
    }

    /// Zonas marcadas que siguen a la vista porque no se aplicó la censura.
    pub fn unapplied_marks(&self) -> usize {
        self.censor.len()
    }

    /// Procesa los resultados pendientes.
    pub fn drain_events(&mut self) -> Vec<Action> {
        let mut actions = Vec::new();
        while let Ok((doc, event)) = self.worker.events.try_recv() {
            match event {
                Event::Printing { done, total } => self.progress = Some(format!("Imprimiendo {done} de {total}…")),
                Event::Printed(result) => {
                    self.progress = None;
                    match result {
                        Ok(()) => self.tell("Enviado a la impresora"),
                        Err(e) => actions.push(Action::ShowError(e)),
                    }
                }
                Event::Working { what, total: 0, .. } => self.progress = Some(format!("{what}… · Esc cancela")),
                Event::Working { what, done, total } => {
                    self.progress = Some(format!("{what}: {done} de {total}… · Esc cancela"));
                }
                Event::Finished(result) => {
                    self.progress = None;
                    self.is_disarming &= result.is_ok();
                    match result {
                        Ok(Finished { message, path }) if path.as_os_str().is_empty() => self.tell(&message),
                        Ok(Finished { message, path }) => self.toast = Some(Toast { text: message, path }),
                        Err(e) => actions.push(Action::ShowError(e)),
                    }
                    self.place();
                }
                Event::Notice(text) => self.tell(&text),
                Event::Spoken(id, result) => self.on_spoken(id, result),
                Event::Translation(result) => {
                    self.progress = None;
                    let (selection, layout) = std::mem::take(&mut self.pending_translation);
                    match result {
                        Ok((from, to)) if selection.is_some() => {
                            self.worker.translate(selection.unwrap_or_default(), from, to);
                        }
                        Ok((from, to)) => actions.push(Action::Make(Make::Translated(from, to, layout))),
                        Err(e) => self.warn(&e),
                    }
                }
                Event::Translated(result) => {
                    self.progress = None;
                    match result {
                        Ok(text) => actions.extend(self.show_result("Traducción", text)),
                        Err(e) => self.warn(&e),
                    }
                }
                Event::Handwriting(text) => {
                    self.progress = None;
                    if text.is_empty() {
                        self.warn(orders::EMPTY);
                    } else {
                        actions.extend(self.show_result("Letra manuscrita", text));
                    }
                }
                Event::ReadingReady(result) => {
                    self.progress = None;
                    let page = self.pending_reading.take();
                    match result {
                        Ok(()) => actions.extend(self.read_handwriting(page)),
                        Err(e) => self.warn(&e),
                    }
                }
                Event::Model(result) => {
                    self.progress = None;
                    match result {
                        Ok(()) => self.tell("El asistente está listo"),
                        Err(e) => self.warn(&e),
                    }
                    self.refresh_model();
                }
                Event::Languages(result) => {
                    self.progress = None;
                    match result {
                        Ok(codes) => self.use_languages(codes),
                        Err(e) => self.warn(&e),
                    }
                }
                Event::Update(result, is_asked) => {
                    if is_asked {
                        self.progress = None;
                    }
                    match result {
                        Ok(true) => self.announce_update(is_asked),
                        Ok(false) if is_asked => self.tell("Ya tienes la última versión"),
                        Err(e) if is_asked => self.warn(&e),
                        // Sin Internet no hace falta molestar: se intentará la próxima vez.
                        Ok(false) | Err(_) => {}
                    }
                }
                Event::Snapshot(w, h, pixels) => actions.push(Action::CopyImage(w, h, pixels)),
                Event::Installer(result) => {
                    self.progress = None;
                    match result {
                        Ok(installer) => actions.push(Action::OfferInstall(installer)),
                        Err(e) => self.warn(&e),
                    }
                }
                Event::Found(results) => {
                    self.progress = None;
                    self.show_found(results);
                }
                _ if doc != self.worker.doc() => {}
                Event::Settled => {
                    self.worker.settle();
                    if std::mem::take(&mut self.is_redacting) {
                        self.progress = None;
                    }
                }
                event => self.on_event(event, &mut actions),
            }
        }
        self.redraw();
        actions
    }

    /// Al abrir el programa: pregunta por una versión nueva, salvo que se haya pedido no hacerlo.
    pub fn start_updates(&mut self) {
        if self.settings.borrow().checks_updates && update::is_allowed() {
            self.worker.check_update(false);
        }
    }

    fn ask_update(&mut self) {
        if update::is_allowed() {
            self.open_form(FormKind::Updates(update::found()));
        } else {
            self.warn("Las actualizaciones las gestiona quien administra este equipo");
        }
    }

    fn download_update(&mut self) {
        if self.worker.is_busy() {
            self.warn("Espera a que termine el trabajo en curso");
        } else if let Some(release) = update::found() {
            self.progress = Some("Conectando…".into());
            self.worker.download_update(release);
        }
    }

    /// Muestra la franja. El cuadro solo aparece una vez por versión, y nunca encima de otra cosa.
    fn announce_update(&mut self, is_asked: bool) {
        self.resize();
        let Some(release) = update::found() else { return };
        let is_free = self.is_shown && self.modal.is_none() && self.inline.is_none() && !self.is_presenting();
        if is_free && (is_asked || self.settings.borrow().announced != release.name()) {
            self.settings.borrow_mut().announced = release.name();
            self.settings.borrow().save();
            self.open_form(FormKind::Updates(Some(release)));
        }
    }

    fn on_event(&mut self, event: Event, actions: &mut Vec<Action>) {
        match event {
            Event::Opened { sizes, outline, locked, rights } => {
                self.worker.set_page_count(sizes.len());
                self.layout.set_sizes(sizes);
                self.outline = outline;
                self.locked = locked;
                self.rights = rights;
                self.state = State::Ready;
                let page =
                    self.path.as_ref().map_or(0, |p| self.settings.borrow().last_page(p)).min(self.layout.len() - 1);
                self.arrange(Some(Anchor { page, fx: 0.0, fy: 0.0 }), (0.0, self.margin()));
                self.remember_page();
                self.resize();
                self.focus_document();
                if self.orphan.is_some() {
                    self.tell("Documento recuperado. Guárdalo para conservar los cambios");
                } else if let Some(why) = self.restriction() {
                    self.tell(why);
                }
                if let Some(query) = self.pending_search.take() {
                    self.search_when_ready(query);
                }
            }
            Event::OpenFailed(PdfError::Password) => {
                self.state = State::Password { wrong: self.tried_password };
                self.resize();
                self.focus(self.controls.password);
            }
            Event::OpenFailed(e) => {
                crate::log::error("abrir", &e.to_string());
                self.state = State::Failed(e.to_string());
                self.resize();
            }
            Event::Signatures(found, raw) => (self.signatures, self.raw_signatures) = (found, raw),
            Event::Revocation(i, state) => {
                if let Some(s) = self.signatures.get_mut(i) {
                    s.revocation = state;
                }
            }
            Event::Answer(text) => self.on_answer(&text),
            Event::Answered(result) => self.on_answered(result),
            Event::Threats(found, was_asked) => {
                if was_asked {
                    self.progress = None;
                }
                let resizes = self.threats.is_empty() != found.is_empty();
                self.threats = found;
                if resizes {
                    self.resize();
                }
                if was_asked && self.threats.is_empty() {
                    self.tell("No se encontró contenido peligroso");
                } else if was_asked && self.modal.is_none() {
                    self.open_form(FormKind::Threats { found: self.threats.clone(), can_remove: !self.locked });
                }
            }
            Event::Personal(found) => self.on_personal(found),
            Event::Outline(outline) => {
                self.outline = outline;
                self.outline_at = self.outline_at.filter(|&i| i < self.outline.len());
            }
            Event::Comments(found) => {
                self.progress = None;
                if found.is_empty() {
                    self.tell("Este documento no tiene comentarios");
                } else if self.modal.is_none() {
                    self.open_form(FormKind::Comments(found));
                }
            }
            Event::Numbering(report) => {
                self.progress = None;
                if report.findings.is_empty() {
                    self.tell(&format!(
                        "La numeración está completa y en orden: {} de {} páginas llevan número",
                        report.numbered, report.total
                    ));
                } else if self.modal.is_none() {
                    self.open_form(FormKind::Numbering(report));
                }
            }
            Event::Replaced(seen, done) => {
                self.progress = None;
                match seen - done {
                    0 => self.tell(&format!("Cambios hechos: {done}")),
                    left => self.warn(&format!(
                        "Cambios hechos: {done}. No se pudieron hacer {left}, porque están partidos entre líneas"
                    )),
                }
            }
            Event::Details(ask, details) => {
                self.progress = None;
                self.open_details(ask, details);
            }
            Event::Estimates(result) => self.show_estimates(result),
            Event::Rendered { .. } | Event::Thumb { .. } | Event::Text { .. } if !self.is_shown => {}
            Event::Rendered { region, mut pixels } => {
                tint_pixels(&mut pixels, self.tint);
                self.bitmaps.insert(region.page, Bitmap { region, pixels, is_stale: false });
                if self.inline.as_ref().is_some_and(|i| i.page == region.page) {
                    self.place_input();
                }
                self.trim();
            }
            Event::Thumb { region, pixels } => {
                self.thumbs.insert(region.page, (region, pixels));
                if self.thumbs.len() > MAX_THUMBS {
                    let near = self.visible_thumbs();
                    self.thumbs.retain(|p, _| near.contains(p));
                }
            }
            Event::Text { page, text, links, annots } => {
                self.pages.insert(page, PageInfo { text, links, annots });
                self.narrate();
            }
            Event::Hits { search, page, hits } if search == self.worker.search_id() => {
                self.hits.total += hits.len();
                self.hits.pages.insert(page, hits);
                if self.hits.current.is_none() {
                    self.show_hit((page, 0));
                }
            }
            Event::SearchDone { search } if search == self.worker.search_id() => self.hits.searching = false,
            Event::Changed { page, sizes, status } => self.on_changed(page, sizes, status),
            Event::ChangeFailed(e) => {
                crate::log::error("cambio", &e);
                self.is_redacting = false;
                self.progress = None;
                self.warn(&e);
                self.picked = None;
                self.is_awaiting = false;
                self.stale(None);
                self.request();
            }
            Event::Saved(Ok((path, status))) => {
                self.is_saving = false;
                self.progress = None;
                self.status = status;
                self.path = Some(path);
                self.remember_page();
                self.tell("Guardado");
                actions.extend(self.after_save.take());
            }
            Event::Saved(Err(e)) => {
                self.is_saving = false;
                self.progress = None;
                self.after_save = None;
                actions.push(Action::ShowError(e));
            }
            Event::Picked { page, found, info, is_text } => {
                self.on_picked(page, found, info);
                self.is_text_picked = is_text;
            }
            Event::Elements { page, annots } => self.on_elements(page, annots),
            Event::Grabbed { page, annot, image } => {
                let info = self.picked_info().filter(|i| i.index == annot);
                if let Some(rect) = info.map(|i| i.rect).filter(|_| self.is_shown && self.modal.is_none()) {
                    self.open_image(image, elements::Goal::Replace { page, annot, rect });
                }
            }
            Event::Line(line, unit, version) if self.is_shown => self.edit_line(line, unit, version),
            Event::FormFocus(false) => self.form = None,
            _ => {}
        }
    }

    fn on_changed(&mut self, page: Option<usize>, sizes: Vec<(f32, f32)>, status: Status) {
        self.status = status;
        if sizes != self.layout.sizes() {
            let anchor = self.layout.anchor_at(self.scroll.0, self.scroll.1);
            let count = sizes.len();
            self.worker.set_page_count(count);
            self.layout.set_sizes(sizes);
            self.bitmaps.clear();
            self.pages.clear();
            self.marked.retain(|p| *p < count);
            let anchor = anchor.map(|a| Anchor { page: a.page.min(count.saturating_sub(1)), ..a });
            self.arrange(anchor, (0.0, 0.0));
        }
        if page.is_none() {
            self.picked = None;
            if std::mem::take(&mut self.is_disarming) {
                self.disarmed = std::mem::take(&mut self.threats);
                self.resize();
            }
            // Las páginas pudieron cambiar de sitio: una marca vieja taparía otra cosa.
            if !self.censor.is_empty() {
                self.censor.clear();
                if !self.is_redacting {
                    self.warn("Se quitaron las marcas de censura porque el documento cambió");
                }
            }
            if self.is_redacting {
                self.tell("Censura aplicada. Usa «Guardar como» si quieres conservar también el original");
            }
        }
        // En una página girada, movida o borrada, lo encontrado antes ya no señala nada.
        self.hits.is_stale = true;
        if page.is_none() {
            self.hits.pages.clear();
            (self.hits.current, self.hits.total) = (None, 0);
        }
        self.selection = None;
        self.stale(page);
        self.request();
        self.renew_elements(page);
        self.place();
    }

    /// Marca como anticuado lo dibujado y lo leído de una página, o de todas.
    fn stale(&mut self, page: Option<usize>) {
        let affected = |p: usize| page.is_none_or(|only| only == p);
        for (_, b) in self.bitmaps.iter_mut().filter(|(p, _)| affected(**p)) {
            b.is_stale = true;
        }
        self.requested.retain(|p| !affected(*p));
        self.thumbs.retain(|p, _| !affected(*p));
    }

    /// Libera lo que quedó lejos de la vista.
    fn trim(&mut self) {
        let near = self.near_pages();
        self.bitmaps.retain(|p, _| near.contains(p));
        if self.selection.is_none() && self.pages.len() > 32 {
            self.pages.retain(|p, _| near.contains(p));
            self.requested.retain(|p| near.contains(p));
        }
    }

    fn visible_pages(&self) -> Range<usize> {
        self.layout.visible(self.scroll.1, self.scroll.1 + self.view().1)
    }

    fn near_pages(&self) -> Range<usize> {
        let v = self.visible_pages();
        v.start.saturating_sub(1)..(v.end + 1).min(self.layout.len())
    }

    // ---- Avisos ----

    pub fn tell(&mut self, text: &str) {
        self.set_notice(text, false);
    }

    pub fn warn(&mut self, text: &str) {
        self.set_notice(text, true);
    }

    fn set_notice(&mut self, text: &str, is_warning: bool) {
        const SHOWN_MS: u32 = 6000;
        self.notice = Some((text.to_owned(), is_warning));
        if self.is_shown {
            // SAFETY: ventana propia; el temporizador llega como mensaje.
            unsafe { SetTimer(self.hwnd, TIMER_NOTICE, SHOWN_MS, None) };
        }
        self.redraw();
    }

    pub fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_NOTICE => {
                self.notice = None;
                // SAFETY: ventana propia.
                unsafe { KillTimer(self.hwnd, id) };
                self.redraw();
            }
            TIMER_SCROLL => {
                let before = self.scroll.1;
                self.scroll_by(0.0, f64::from(self.dpi) / 96.0);
                if self.scroll.1 <= before {
                    self.set_auto_scroll(false);
                }
            }
            TIMER_POINTER => {
                // SAFETY: ventana propia; sin cursor hasta que el ratón se mueva.
                unsafe {
                    KillTimer(self.hwnd, id);
                    if self.is_presenting() && self.modal.is_none() && GetForegroundWindow() == self.hwnd {
                        SetCursor(ptr::null_mut());
                    }
                }
            }
            _ => {}
        }
    }

    fn set_auto_scroll(&mut self, on: bool) {
        const STEP_MS: u32 = 30;
        self.auto_scroll = on;
        // SAFETY: ventana propia.
        unsafe {
            if on {
                SetTimer(self.hwnd, TIMER_SCROLL, STEP_MS, None);
            } else {
                KillTimer(self.hwnd, TIMER_SCROLL);
            }
        }
    }

    // ---- Vista ----

    pub fn resize(&mut self) {
        let anchor = self.layout.anchor_at(self.scroll.0, self.scroll.1);
        self.arrange(anchor, (0.0, 0.0));
        self.place();
        self.redraw();
        self.request_elements();
    }

    /// Recoloca las páginas y deja `anchor` en el punto `at` de la vista.
    fn arrange(&mut self, anchor: Option<Anchor>, at: (f64, f64)) {
        let current = anchor.map_or(0, |a| a.page);
        self.layout.arrange(self.view(), f64::from(self.dpi), self.fit, current);
        if let Some((x, y)) = anchor.and_then(|a| self.layout.position(a)) {
            self.scroll = (x - at.0, y - at.1);
        }
        if let Some(top) = self.layout.slide_top(current) {
            self.scroll = (0.0, top);
        }
        self.after_scroll();
    }

    fn set_fit(&mut self, fit: Fit) {
        let page = self.current_page();
        self.fit = fit;
        self.arrange(Some(Anchor { page, fx: 0.0, fy: 0.0 }), (0.0, self.margin()));
    }

    fn margin(&self) -> f64 {
        f64::from(self.px(10))
    }

    /// Cambia el zoom manteniendo fijo un punto de la vista.
    fn zoom_by(&mut self, factor: f64, at: (f64, f64)) {
        let anchor = self.layout.anchor_at(self.scroll.0 + at.0, self.scroll.1 + at.1);
        self.fit = Fit::Free((self.layout.zoom() * factor).clamp(crate::layout::MIN_ZOOM, crate::layout::MAX_ZOOM));
        self.arrange(anchor, at);
    }

    pub fn scroll_by(&mut self, dx: f64, dy: f64) {
        self.scroll_to(self.scroll.0 + dx, self.scroll.1 + dy);
    }

    fn scroll_to(&mut self, x: f64, y: f64) {
        self.scroll = (x, y);
        self.after_scroll();
    }

    pub fn scroll_page(&mut self, screens: f64) {
        self.scroll_by(0.0, screens * self.view().1 * 0.9);
    }

    pub fn scroll_ends(&mut self, to_end: bool) {
        self.scroll_to(self.scroll.0, if to_end { f64::MAX } else { 0.0 });
    }

    pub fn line(&self) -> f64 {
        f64::from(self.px(48))
    }

    fn go_to(&mut self, page: usize) {
        if let Some(top) = self.layout.slide_top(page) {
            self.scroll_to(0.0, top);
        } else if let Some(r) = self.layout.rect(page.min(self.layout.len().saturating_sub(1))) {
            self.scroll_to(self.scroll.0, r.y - self.margin());
        }
    }

    fn after_scroll(&mut self) {
        self.scroll = self.layout.clamp(self.scroll);
        let page = self.current_page();
        if self.is_ready() && page != self.shown_page {
            self.shown_page = page;
            self.put(self.controls.page, &(page + 1).to_string());
            self.reveal_thumb(page);
        }
        self.place_input();
        self.request();
        self.redraw();
    }

    /// Pide al hilo de trabajo lo que falta para la vista actual.
    fn request(&mut self) {
        if !self.is_ready() || !self.is_shown {
            return;
        }
        let visible = self.visible_pages();
        let around = self.near_pages().filter(|p| !visible.contains(p));
        let regions = visible.clone().chain(around).filter_map(|p| self.missing_region(p)).collect();
        self.worker.render(regions);
        for page in visible {
            if self.requested.insert(page) {
                self.worker.text(page);
            }
        }
        self.request_thumbs();
    }

    fn missing_region(&self, page: usize) -> Option<Region> {
        let r = self.layout.rect(page)?;
        let (w, h) = (r.w as i32, r.h as i32);
        let whole = Region { page, full: (w, h), x: 0, y: 0, w, h, rotation: self.layout.rotation() };
        let have = self.bitmaps.get(&page).filter(|b| !b.is_stale).map(|b| b.region);
        // Una presentación nunca pasa del tamaño de la pantalla, y así la página siguiente ya está lista.
        if self.is_presenting() || i64::from(w) * i64::from(h) <= MAX_FULL_PAGE_PIXELS {
            return (have != Some(whole)).then_some(whole);
        }
        let (vw, vh) = self.view();
        let part = |margin: f64| {
            let x0 = (self.scroll.0 - r.x - vw * margin).clamp(0.0, r.w) as i32;
            let y0 = (self.scroll.1 - r.y - vh * margin).clamp(0.0, r.h) as i32;
            let x1 = (self.scroll.0 - r.x + vw * (1.0 + margin)).clamp(0.0, r.w) as i32;
            let y1 = (self.scroll.1 - r.y + vh * (1.0 + margin)).clamp(0.0, r.h) as i32;
            Region { x: x0, y: y0, w: x1 - x0, h: y1 - y0, ..whole }
        };
        let need = part(0.0);
        if need.w <= 0 || need.h <= 0 {
            return None;
        }
        let covered = have.is_some_and(|b| {
            b.full == need.full
                && b.rotation == need.rotation
                && b.x <= need.x
                && b.y <= need.y
                && b.x + b.w >= need.x + need.w
                && b.y + b.h >= need.y + need.h
        });
        (!covered).then(|| part(0.4))
    }

    // ---- Panel lateral ----

    fn side_area(&self) -> RECT {
        let a = self.area();
        RECT { left: 0, top: a.top + self.px(38), right: a.left, bottom: a.bottom }
    }

    /// Tamaño en píxeles de una miniatura.
    fn thumb_size(&self, page: usize) -> (i32, i32) {
        let (w, h) = self.layout.sizes().get(page).copied().unwrap_or((1.0, 1.0));
        let scale = self.px(THUMB_W) as f32 / w.max(h * 0.75).max(1.0);
        (((w * scale) as i32).max(1), ((h * scale) as i32).max(1))
    }

    /// Posición vertical de cada miniatura dentro de la lista.
    fn thumb_tops(&self) -> Vec<i32> {
        let mut y = self.px(10);
        let mut tops: Vec<i32> = (0..self.layout.len())
            .map(|p| {
                let top = y;
                y += self.thumb_size(p).1 + self.px(30);
                top
            })
            .collect();
        tops.push(y);
        tops
    }

    fn visible_thumbs(&self) -> Range<usize> {
        let a = self.side_area();
        let tops = self.thumb_tops();
        let first = tops.partition_point(|&t| t <= self.side_scroll).saturating_sub(1);
        let last = tops.partition_point(|&t| t < self.side_scroll + a.bottom - a.top);
        first..last.min(self.layout.len()).max(first)
    }

    fn request_thumbs(&self) {
        if !self.has_side() || !self.is_shown || self.side != Side::Thumbs {
            return;
        }
        let missing = self
            .visible_thumbs()
            .filter(|p| !self.thumbs.contains_key(p))
            .map(|page| {
                let (w, h) = self.thumb_size(page);
                Region { page, full: (w, h), x: 0, y: 0, w, h, rotation: 0 }
            })
            .collect();
        self.worker.thumbs(missing);
    }

    fn side_height(&self) -> i32 {
        match self.side {
            Side::Thumbs => self.thumb_tops().last().copied().unwrap_or(0),
            Side::Outline => self.outline.len() as i32 * self.px(28) + self.px(12),
            Side::Signatures => self.signatures.len() as i32 * self.px(CARD_H + 8) + self.px(12),
        }
    }

    fn scroll_side(&mut self, y: i32) {
        let a = self.side_area();
        self.side_scroll = y.clamp(0, (self.side_height() - (a.bottom - a.top)).max(0));
        self.request_thumbs();
        self.redraw();
    }

    /// Mantiene a la vista la miniatura de la página actual.
    fn reveal_thumb(&mut self, page: usize) {
        if !self.has_side() || self.side != Side::Thumbs {
            return;
        }
        let (a, tops) = (self.side_area(), self.thumb_tops());
        let (Some(&top), Some(&next)) = (tops.get(page), tops.get(page + 1)) else { return };
        if top < self.side_scroll {
            self.scroll_side(top - self.px(10));
        } else if next > self.side_scroll + a.bottom - a.top {
            self.scroll_side(next - (a.bottom - a.top));
        }
    }

    /// Páginas marcadas en el panel o, si no hay, la actual.
    pub fn chosen_pages(&self) -> Vec<usize> {
        if self.marked.is_empty() { vec![self.current_page()] } else { self.marked.iter().copied().collect() }
    }

    // ---- Texto sobre la página ----

    /// Escala de puntos a píxeles.
    fn scale(&self) -> f64 {
        self.layout.zoom() * f64::from(self.dpi) / 72.0
    }

    fn start_inline(&mut self, page: usize, at: Point, size: f32, kind: InlineKind, text: &str) {
        self.close_inline();
        let font = self.inline_font(size);
        if matches!(kind, InlineKind::New { .. }) {
            self.flow.width = None;
        }
        self.inline = Some(Inline { page, at, size, kind, font });
        self.align_input();
        set_font(self.controls.input, font);
        self.put(self.controls.input, text);
        let end = text.encode_utf16().count() + text.matches('\n').count();
        self.clear_margins();
        // SAFETY: control hijo vivo y mensaje sin punteros: el cursor, al final.
        unsafe { SendMessageW(self.controls.input, EM_SETSEL, end, end as isize) };
        self.place_input();
        self.focus(self.controls.input);
        self.redraw();
    }

    /// Quita los márgenes del campo. Windows los repone cada vez que cambia la fuente.
    fn clear_margins(&self) {
        // SAFETY: control hijo vivo y mensaje sin punteros.
        unsafe { SendMessageW(self.controls.input, EM_SETMARGINS, (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize, 0) };
    }

    fn close_inline(&mut self) {
        if let Some(inline) = self.inline.take() {
            if self.is_shown {
                set_font(self.controls.input, self.fonts.text);
            }
            // SAFETY: fuente propia que el control ya no usa.
            unsafe { DeleteObject(inline.font) };
            if let InlineKind::Line(edit) = inline.kind {
                // La letra del documento no debe quedar elegida para lo próximo que se escriba.
                self.set_pen(edit.before);
            }
            self.align_input();
            self.show(self.controls.input, None);
            self.set_backdrop(None);
            self.redraw();
        }
    }

    fn edit_line(&mut self, line: LineInfo, paragraph: Option<Unit>, version: u64) {
        let (page, at, size, text) = (line.page, (line.rect.x0, line.rect.y0), line.style.size, line.text.clone());
        let family = crate::fonts::family_name(&line.font);
        let look = Pen {
            font: crate::fonts::similar(&family).unwrap_or(family),
            bold: line.style.bold,
            italic: line.style.italic,
            size,
            color: line.style.color,
            flow: Flow::default(),
        };
        (self.picked, self.drag) = (None, Drag::None);
        // Si había otro texto abierto, primero repone su letra.
        self.close_inline();
        let before = self.pen();
        self.set_pen(look.clone());
        let edit = LineEdit { line, paragraph, version, look, before };
        self.start_inline(page, at, size, InlineKind::Line(Box::new(edit)), &text);
    }

    fn pen(&self) -> Pen {
        let (bold, italic, size, color) = (self.bold, self.italic, self.text_size, self.color);
        Pen { font: self.font.clone(), bold, italic, size, color, flow: self.flow }
    }

    fn set_pen(&mut self, pen: Pen) {
        (self.font, self.bold, self.italic) = (pen.font, pen.bold, pen.italic);
        (self.text_size, self.color, self.flow) = (pen.size, pen.color, pen.flow);
    }

    /// Lleva al documento la línea cambiada. Si su fuente no trae todas las letras y no está instalada, hay que
    /// preguntar qué se hace.
    fn commit_line(&mut self, edit: &LineEdit, text: String) -> Option<Action> {
        let (line, version, now) = (&edit.line, edit.version, self.pen());
        if text == line.text && now == edit.look {
            return None;
        }
        let style = crate::pdfium::TextStyle {
            bold: now.bold,
            italic: now.italic,
            size: now.size,
            color: now.color,
            ..line.style.clone()
        };
        if let Some(unit) = &edit.paragraph {
            let is_western = text.chars().all(|c| u32::from(c) < 0x100);
            let face = crate::fonts::face(&now.font, now.bold, now.italic, is_western);
            if face.is_err() {
                self.warn(&format!("No se pudo usar la fuente «{}»: se escribió con una parecida", now.font));
            }
            let size = self.layout.sizes().get(line.page).copied().unwrap_or((595.0, 842.0));
            let size = (f64::from(size.0), f64::from(size.1));
            let mut unit = unit.clone();
            unit.style = style;
            let new = Box::new(crate::relayout::rearranged(&unit, &text, size, face.ok().map(|f| f.data)));
            self.worker.change(Change::EditVersion(version, Edit::Rewrite { page: line.page, new }));
            return None;
        }
        let same_letter = (&now.font, now.bold, now.italic) == (&edit.look.font, edit.look.bold, edit.look.italic);
        let replace = |font| Edit::ReplaceLine {
            page: line.page,
            first: line.first,
            last: line.last,
            text: text.clone(),
            font,
            style: (now != edit.look).then(|| style.clone()),
        };
        if !same_letter {
            let is_western = text.chars().all(|c| u32::from(c) < 0x100);
            match crate::fonts::face(&now.font, now.bold, now.italic, is_western) {
                Ok(face) => self.worker.change(Change::EditVersion(version, replace(Some(face.data)))),
                Err(e) => self.warn(&e),
            }
            return None;
        }
        let missing = text.chars().any(|c| c != ' ' && !line.known.contains(&c));
        let family = crate::fonts::family_name(&line.font);
        let (bold, italic) = (line.style.bold, line.style.italic);
        let installed = missing.then(|| crate::fonts::installed(&family, bold, italic)).flatten();
        if missing && installed.is_none() && !family.is_empty() && !crate::fonts::is_standard(&family) {
            let font = FontRequest { family, bold, italic };
            return Some(Action::MissingFont { version, edit: Box::new(replace(None)), font });
        }
        self.worker.change(Change::EditVersion(version, replace(installed)));
        None
    }

    /// Pasa al documento lo que se estaba escribiendo.
    pub fn commit_inline(&mut self) -> Option<Action> {
        let text = get_text(self.controls.input).replace("\r\n", " ").replace('\n', " ");
        let mut action = None;
        if let Some(inline) = self.inline.take_if(|i| matches!(i.kind, InlineKind::Line(..))) {
            if let InlineKind::Line(edit) = &inline.kind {
                action = self.commit_line(edit, text);
            }
            self.inline = Some(inline);
        } else if self.inline.is_some() {
            self.commit_typed();
        } else {
            return None;
        }
        self.close_inline();
        self.focus_document();
        action
    }

    /// Ancho dividido entre alto de una página.
    fn aspect(&self, page: usize) -> f32 {
        self.layout.sizes().get(page).map_or(1.0, |(w, h)| w / h.max(1.0))
    }

    /// Coloca el campo de texto compartido: sobre la página o dentro del cuadro de diálogo.
    fn place_input(&self) {
        let r = match (&self.modal, &self.inline) {
            (Some(Modal::Text { .. }), _) => {
                let r = self.modal_field();
                Some(RECT {
                    left: r.left + self.px(10),
                    top: r.top + self.px(8),
                    right: r.right - self.px(10),
                    bottom: r.bottom - self.px(5),
                })
            }
            (Some(Modal::Form(f)), _) => self.form_input(f),
            (None, Some(i)) => self.inline_rect(i),
            _ => None,
        };
        // Fuera de la zona de páginas taparía la cinta o el panel.
        let r = r.filter(|r| self.modal.is_some() || (r.top >= self.area().top && r.top < r.bottom));
        self.show(self.controls.input, r);
        self.set_backdrop(r);
    }

    // ---- Cuadros de diálogo ----

    fn open_prompt(&mut self, purpose: Prompt, title: &'static str, text: &str) {
        self.close_inline();
        self.modal = Some(Modal::Text { purpose, title });
        self.put(self.controls.input, text);
        self.place();
        self.focus(self.controls.input);
    }

    /// Botón que acepta el cuadro abierto.
    fn accept_label(&self) -> &'static str {
        match &self.modal {
            Some(Modal::Signature { .. }) => "Usar firma",
            Some(Modal::Form(form)) => match form.kind {
                FormKind::Protect | FormKind::Compress { .. } => "Crear copia",
                FormKind::Attachments(ref names) if names.is_empty() => "Agregar",
                FormKind::Scan => "Escanear",
                FormKind::Batch(_) | FormKind::Dossier(_) | FormKind::Watch(_) => "Empezar",
                FormKind::Search(_) => "Buscar",
                FormKind::Replace => "Reemplazar todo",
                FormKind::Translate { .. } => "Traducir",
                FormKind::Handwriting { .. } => "Leer",
                FormKind::SignDigital { .. } => "Firmar",
                FormKind::AutoBookmarks | FormKind::Field { .. } | FormKind::Merge { .. } => "Crear",
                FormKind::Numbering(_) => "Ir a la página",
                FormKind::Functions(_) => "Usar",
                FormKind::Found(_) => "Abrir",
                FormKind::Seal => "Colocar",
                FormKind::Image(ref task) if matches!(task.goal, elements::Goal::Insert { .. }) => "Colocar",
                FormKind::Updates(Some(_)) => "Actualizar",
                FormKind::Updates(None) => "Buscar ahora",
                FormKind::About => "Ver el proyecto",
                FormKind::Threats { can_remove: true, .. } => "Quitarlo",
                FormKind::Threats { .. } => "Entendido",
                _ => "Aceptar",
            },
            Some(Modal::Text { purpose: Prompt::Result, .. }) => "Copiar",
            _ => "Aceptar",
        }
    }

    /// Botón que descarta el cuadro; no hace falta si solo informa.
    fn cancel_label(&self) -> Option<&'static str> {
        match &self.modal {
            Some(Modal::Form(form)) => match form.kind {
                FormKind::Threats { can_remove: true, .. } | FormKind::Updates(Some(_)) => Some("Ahora no"),
                FormKind::Threats { .. } => None,
                FormKind::Found(_)
                | FormKind::Comments(_)
                | FormKind::Numbering(_)
                | FormKind::Questions
                | FormKind::About
                | FormKind::Updates(None) => Some("Cerrar"),
                _ => Some("Cancelar"),
            },
            Some(Modal::Text { purpose: Prompt::Result, .. }) => Some("Cerrar"),
            _ => Some("Cancelar"),
        }
    }

    /// Enseña un texto que se puede corregir y copiar. Si ya hay un cuadro abierto, solo lo copia.
    fn show_result(&mut self, title: &'static str, text: String) -> Option<Action> {
        if self.modal.is_none() {
            self.open_prompt(Prompt::Result, title, &text);
            return None;
        }
        self.tell("Texto copiado");
        Some(Action::Copy(text.replace('\n', "\r\n")))
    }

    fn open_signature(&mut self) {
        let saved = stamps::folder().map(|f| stamps::load(&f)).unwrap_or_default();
        let saved = saved.into_iter().map(|s| {
            let preview = if let Stamp::Image(image) = &s.stamp { stamps::preview(image) } else { None };
            (s, preview)
        });
        self.modal = Some(Modal::Signature { strokes: Vec::new(), keep: false, saved: saved.collect() });
        self.focused = None;
        self.place();
        self.focus_document();
    }

    /// Guarda una firma para este usuario de Windows.
    pub fn keep_stamp(&mut self, stamp: &Stamp) {
        let result = stamps::folder().ok_or_else(|| "No se pudo guardar la firma.".to_owned());
        if let Err(e) = result.and_then(|f| stamps::save(&f, stamp)) {
            crate::log::error("firmas", &e);
            self.warn(&e);
        }
    }

    /// Añade a las marcas lo que parece un dato personal. La persona decide antes de censurar.
    fn on_personal(&mut self, found: Vec<(usize, Rect)>) {
        self.progress = None;
        if found.is_empty() {
            self.warn("No se encontraron DNI, celulares ni correos. Las páginas escaneadas sin texto no se revisan");
            return;
        }
        let count = self.add_marks(found);
        self.tell(&format!("{count} posibles datos marcados. Revisa todas las páginas antes de aplicar la censura"));
    }

    /// Marca zonas para censurar y devuelve cuántas eran nuevas.
    fn add_marks(&mut self, found: impl IntoIterator<Item = (usize, Rect)>) -> usize {
        let before = self.censor.len();
        for mark in found {
            if !self.censor.contains(&mark) {
                self.censor.push(mark);
            }
        }
        self.place();
        self.censor.len() - before
    }

    /// Aplica la censura ya confirmada.
    ///
    /// Con algo en marcha las marcas podrían aplicarse a otras páginas, y si cambió el documento ya
    /// se quitaron: anunciar que se censuró sería peor que no hacerlo.
    pub fn redact(&mut self) {
        if self.worker.is_busy() || self.worker.has_pending() {
            self.warn("No se censuró nada: espera a que termine el trabajo en curso y vuelve a aplicarla");
            return;
        }
        if self.censor.is_empty() {
            self.warn("No se censuró nada: el documento cambió. Marca de nuevo lo que quieras tapar");
            return;
        }
        self.is_redacting = true;
        self.progress = Some("Censurando…".into());
        self.worker.change(Change::Redact(self.censor.clone()));
        self.set_tool(Tool::Select);
        self.redraw();
    }

    pub fn close_modal(&mut self, accept: bool) -> Option<Action> {
        let pad = self.pad();
        let modal = self.modal.take()?;
        self.focused = None;
        let mut action = None;
        match modal {
            Modal::Text { purpose, .. } if accept => {
                let text = get_text(self.controls.input).trim().replace("\r\n", "\n");
                match purpose {
                    Prompt::Note { .. } | Prompt::Watermark if text.is_empty() => {}
                    Prompt::Note { page, at } => {
                        self.worker.edit(Edit::Note { page, at, text, color: self.highlight });
                    }
                    Prompt::Result => {
                        self.tell("Texto copiado");
                        action = Some(Action::Copy(text.replace('\n', "\r\n")));
                    }
                    Prompt::EditNote { page, annot } => self.worker.edit(Edit::SetNote { page, annot, text }),
                    Prompt::Watermark => {
                        self.worker.edit(Edit::Watermark { text, color: self.color, opacity: 60 });
                    }
                }
            }
            // La estimación ya no le interesa a nadie.
            Modal::Form(form) if !accept && matches!(form.kind, FormKind::Compress { .. }) => self.worker.cancel(),
            Modal::Form(form) if accept => {
                action = self.accept_form(form);
                if self.modal.is_some() {
                    self.redraw();
                    return None;
                }
            }
            Modal::Signature { strokes, keep, .. } if accept => {
                let aspect = (pad.right - pad.left) as f32 / (pad.bottom - pad.top) as f32;
                let strokes: Vec<_> = strokes.iter().map(|s| smooth(s)).collect();
                match normalize(&strokes, aspect) {
                    Some((strokes, aspect)) => {
                        let stamp = Stamp::Ink(strokes, aspect);
                        self.set_stamp(stamp.clone());
                        if keep {
                            self.keep_stamp(&stamp);
                        }
                    }
                    None => self.warn("La firma está vacía"),
                }
            }
            _ => {}
        }
        self.place();
        self.focus_document();
        self.redraw();
        action
    }

    /// Prepara una imagen o una firma para colocarla con un clic.
    pub fn set_stamp(&mut self, stamp: Stamp) {
        self.stamp = Some(stamp);
        self.set_tool(Tool::Place);
        self.tell("Haz clic en la página donde quieras colocarla");
    }

    fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        (self.again, self.dropped) = (None, None);
        self.outline_drawn = None;
        if tool != Tool::Place {
            self.stamp = None;
            self.seal = None;
        }
        if tool != Tool::EditObject {
            self.picked = None;
        }
    }

    // ---- Distribución ----

    /// Calcula las zonas sensibles y coloca los campos de texto.
    fn place(&mut self) {
        let (w, h) = self.client();
        let mut hots = Vec::new();
        let ready = self.is_ready();
        let mut fields = [None; 3];
        if !self.full_screen {
            self.place_title(&mut hots, w, &mut fields);
            self.place_ribbon(&mut hots, w);
            self.place_status(&mut hots, w, h, &mut fields);
            self.place_docs(&mut hots, w);
            if update::shown().is_some() {
                let strip = self.update_rect();
                let (h, gap) = (self.px(30), self.px(8));
                let top = strip.top + (strip.bottom - strip.top - h) / 2;
                let mut right = strip.right - gap;
                let notes = text_width(self.fonts.bold, "Ver novedades") + self.px(28);
                let update = text_width(self.fonts.bold, "Actualizar") + self.px(36);
                for (item, width) in [(Item::UpdateClose, h), (Item::Update, update), (Item::UpdateNotes, notes)] {
                    hots.push(Hot { rect: rect(right - width, top, width, h), item });
                    right -= width + gap;
                }
            }
            if self.locked && ready {
                let top = self.px(TITLE_H + RIBBON_H + self.docs_height() + self.update_height());
                hots.push(Hot { rect: rect(0, top, w, self.px(BANNER_H)), item: Item::Banner });
            }
            if ready && !self.threats.is_empty() {
                let below = self.docs_height() + self.update_height() + if self.locked { BANNER_H } else { 0 };
                let r = rect(0, self.px(TITLE_H + RIBBON_H + below), w, self.px(BANNER_H));
                hots.push(Hot { rect: r, item: Item::Danger });
                let size = self.px(26);
                let close = rect(r.right - size - self.px(8), r.top + self.px(4), size, size);
                hots.push(Hot { rect: close, item: Item::DangerClose });
            }
            if self.has_side() {
                let mut tabs = vec![(Side::Thumbs, "Páginas"), (Side::Outline, "Índice")];
                if self.locked {
                    tabs.push((Side::Signatures, "Firmas"));
                }
                // Cada pestaña recibe sitio según lo largo de su nombre.
                let widths: Vec<i32> = tabs.iter().map(|t| text_width(self.fonts.note, t.1) + self.px(10)).collect();
                let (all, room) = (widths.iter().sum::<i32>().max(1), self.px(SIDE_W - 16));
                let (mut x, top) = (self.px(8), self.area().top + self.px(6));
                for ((side, _), width) in tabs.into_iter().zip(widths) {
                    let width = width * room / all;
                    hots.push(Hot { rect: rect(x, top, width, self.px(28)), item: Item::Side(side) });
                    x += width;
                }
            }
            if self.has_elements() {
                self.place_elements(&mut hots);
            }
        }
        if matches!(self.state, State::Empty | State::Failed(_)) {
            self.place_start(&mut hots);
        }
        if let State::Password { .. } = self.state {
            fields[2] = Some(rect((w - self.px(260)) / 2, h / 2 + self.px(28), self.px(260), self.px(22)));
        }
        if self.toast.is_some() {
            let t = self.toast_rect();
            let (bw, bh, top) = (self.px(110), self.px(28), t.top + self.px(46));
            let right = t.right - self.px(14);
            hots.push(Hot { rect: rect(right - bw, top, bw, bh), item: Item::ToastOpen });
            hots.push(Hot {
                rect: rect(right - bw * 2 - self.px(52), top, bw + self.px(44), bh),
                item: Item::ToastShow,
            });
            let close = rect(t.right - self.px(34), t.top + self.px(8), self.px(26), self.px(26));
            hots.push(Hot { rect: close, item: Item::ToastClose });
        }
        let ask = self.place_chat(&mut hots);
        self.place_modal(&mut hots);
        self.hots = hots;
        self.show(self.controls.page, fields[0].filter(|_| self.modal.is_none()));
        self.show(self.controls.search, fields[1].filter(|_| self.modal.is_none()));
        self.show(self.controls.password, fields[2].filter(|_| self.modal.is_none()));
        self.show(self.controls.ask, ask.filter(|_| self.modal.is_none()));
        self.place_input();
    }

    /// Coloca un campo compartido, solo si esta pestaña es la que se ve.
    fn show(&self, control: HWND, r: Option<RECT>) {
        if self.is_shown {
            show(control, r);
        }
    }

    fn place_docs(&self, hots: &mut Vec<Hot>, w: i32) {
        if self.docs_height() == 0 {
            return;
        }
        let (left, gap, close) = (self.px(8), self.px(4), self.px(24));
        let width = ((w - left * 2) / self.docs.len() as i32 - gap).min(self.px(220));
        let (top, height) = (self.px(TITLE_H + RIBBON_H + 4), self.px(DOCS_H - 4));
        for i in 0..self.docs.len() {
            let r = rect(left + (width + gap) * i as i32, top, width, height);
            hots.push(Hot { rect: r, item: Item::Doc(i) });
            let x = rect(r.right - close - self.px(3), top + (height - close) / 2, close, close);
            hots.push(Hot { rect: x, item: Item::DocClose(i) });
        }
    }

    fn place_title(&mut self, hots: &mut Vec<Hot>, w: i32, fields: &mut [Option<RECT>; 3]) {
        let (size, top) = (self.px(32), self.px(7));
        let mut x = self.px(8);
        for b in &ribbon::QUICK {
            hots.push(Hot { rect: rect(x, top, size, size), item: Item::Small(b) });
            x += size + self.px(2);
        }
        let tabs = |pad: i32| ribbon::TABS.map(|(_, label)| gfx::text_width(self.fonts.bold, label) + self.px(pad));
        // Sitio que piden el buscador más corto y los botones de la derecha.
        let widths = tabs(24);
        let is_narrow = w - x - widths.iter().sum::<i32>() < self.px(398);
        let widths = if is_narrow { tabs(12) } else { widths };
        let room = w - x - self.px(if self.is_ready() { 320 } else { 128 });
        // Las que no caben enteras pasan a un menú; la abierta siempre se ve.
        let mut shown: Vec<(Tab, i32)> = ribbon::TABS.iter().zip(widths).map(|(t, width)| (t.0, width)).collect();
        let more = self.px(30);
        let sum = |shown: &[(Tab, i32)]| shown.iter().map(|t| t.1).sum::<i32>();
        let mut total = sum(&shown);
        if total > room {
            while sum(&shown) + more > room && shown.len() > 1 {
                let last = shown.iter().rposition(|t| t.0 != self.tab).unwrap_or(0);
                shown.remove(last);
            }
            total = sum(&shown) + more;
        }
        let mut right = w - self.px(8) - size;
        hots.push(Hot { rect: rect(right, top, size, size), item: Item::Small(&ribbon::THEME) });
        for b in [&ribbon::ABOUT, &ribbon::FUNCTIONS] {
            right -= size + self.px(2);
            hots.push(Hot { rect: rect(right, top, size, size), item: Item::Small(b) });
        }
        if !is_narrow {
            right -= size + self.px(2);
            hots.push(Hot { rect: rect(right, top, size, size), item: Item::Small(&ribbon::LANGUAGE) });
        }
        if self.is_ready() {
            // Si falta sitio, para saltar entre coincidencias quedan F3 y Mayús+F3.
            for b in ribbon::HITS.iter().rev().filter(|_| !is_narrow) {
                right -= self.px(26);
                hots.push(Hot { rect: rect(right, top + self.px(3), self.px(24), self.px(26)), item: Item::Small(b) });
            }
            right -= self.px(58);
            self.hits_label = rect(right, top, self.px(56), size);
            // Al estrechar la ventana se encoge primero el buscador y después las pestañas.
            let free = right - x - total - self.px(54);
            let field = free.clamp(self.px(60), self.px(170));
            right -= field + self.px(34);
            self.search_box = rect(right, top + self.px(2), field + self.px(32), self.px(28));
            fields[1] = Some(rect(right + self.px(28), top + self.px(7), field - self.px(4), self.px(19)));
        }
        // Las pestañas van centradas en la ventana, sin pisar lo que hay a los lados.
        let mut x = ((w - total) / 2).min(right - total - self.px(12)).max(x + self.px(8));
        let has_more = shown.len() < ribbon::TABS.len();
        for (tab, width) in shown {
            hots.push(Hot { rect: rect(x, top + self.px(1), width, self.px(30)), item: Item::Tab(tab) });
            x += width;
        }
        if has_more {
            hots.push(Hot { rect: rect(x, top + self.px(1), more, self.px(30)), item: Item::MoreTabs });
        }
    }

    /// Grupos de la pestaña abierta. Si no caben, pierden los rótulos de derecha a izquierda.
    fn ribbon_groups(&self, w: i32) -> Vec<Group> {
        /// Espacio entre un grupo y el siguiente.
        const GAP: i32 = 13;
        let label_w = |b: &Button| (gfx::text_width(self.fonts.small, b.label) + self.px(16)).max(self.px(56));
        let measure = |group: &Group, small: bool| {
            let cell = |c: &Cell| match c {
                Cell::Button(_) if small => self.px(group.icon),
                Cell::Button(b) => label_w(b),
                Cell::Group(_) => 0,
                Cell::Colors => self.px(swatch(small)) * COLORS.len() as i32,
                Cell::Widths => self.px(swatch(small)) * WIDTHS.len() as i32,
                Cell::Letter => letter(small).iter().map(|v| self.px(*v)).sum(),
            };
            let name = gfx::text_width(self.fonts.small, group.name) + self.px(4);
            group.cells.iter().map(cell).sum::<i32>().max(name)
        };
        let cells = ribbon::cells(self.tab);
        let starts: Vec<usize> = (0..cells.len()).filter(|i| matches!(cells[*i], Cell::Group(_))).collect();
        let mut groups: Vec<Group> = starts
            .iter()
            .enumerate()
            .map(|(i, &start)| {
                let end = starts.get(i + 1).copied().unwrap_or(cells.len());
                let Cell::Group(name) = cells[start] else { unreachable!("empieza en un grupo") };
                Group { name, cells: &cells[start + 1..end], is_small: false, icon: 42, rect: RECT::default() }
            })
            .collect();
        let gap = self.px(GAP);
        let room = w - self.px(16);
        let mut widths: Vec<i32> = groups.iter().map(|g| measure(g, false)).collect();
        let total = |widths: &[i32]| widths.iter().sum::<i32>() + gap * (widths.len() as i32 - 1);
        for i in (0..groups.len()).rev() {
            if total(&widths) <= room {
                break;
            }
            groups[i].is_small = true;
            widths[i] = measure(&groups[i], true);
        }
        // En la ventana mínima, además, se juntan los iconos.
        if total(&widths) > room {
            for (group, width) in groups.iter_mut().zip(&mut widths) {
                group.icon = 34;
                *width = measure(group, true);
            }
        }
        let mut x = self.px(8);
        for (group, width) in groups.iter_mut().zip(widths) {
            group.rect = rect(x, self.px(TITLE_H + 5), width, self.px(RIBBON_H - 9));
            x += width + gap;
        }
        groups
    }

    fn place_ribbon(&self, hots: &mut Vec<Hot>, w: i32) {
        let height = self.px(RIBBON_H - 10 - GROUP_H);
        for group in self.ribbon_groups(w) {
            let (mut x, top) = (group.rect.left, group.rect.top);
            let side = self.px(swatch(group.is_small));
            let middle = top + (height - side) / 2;
            for c in group.cells {
                match c {
                    Cell::Group(_) => {}
                    Cell::Button(b) => {
                        let label = (gfx::text_width(self.fonts.small, b.label) + self.px(16)).max(self.px(56));
                        let width = if group.is_small { self.px(group.icon) } else { label };
                        hots.push(Hot { rect: rect(x, top, width, height), item: Item::Ribbon(b) });
                        x += width;
                    }
                    Cell::Colors => {
                        for color in COLORS {
                            hots.push(Hot { rect: rect(x, middle, side, side), item: Item::Color(color) });
                            x += side;
                        }
                    }
                    Cell::Widths => {
                        for v in WIDTHS {
                            hots.push(Hot { rect: rect(x, middle, side, side), item: Item::Width(v) });
                            x += side;
                        }
                    }
                    Cell::Letter => {
                        let tall = self.px(28);
                        let y = top + (height - tall) / 2;
                        let items = [Item::Font, Item::Size, Item::Bold, Item::Italic];
                        x += self.px(LETTER_GAP);
                        for (item, width) in items.into_iter().zip(&letter(group.is_small)[1..]) {
                            hots.push(Hot { rect: rect(x, y, self.px(*width), tall), item });
                            x += self.px(*width);
                        }
                    }
                }
            }
        }
    }

    fn place_status(&mut self, hots: &mut Vec<Hot>, w: i32, h: i32, fields: &mut [Option<RECT>; 3]) {
        if !self.is_ready() {
            return;
        }
        let (size, top) = (self.px(26), h - self.px(STATUS_H - 3));
        let mut x = self.px(8);
        for b in &ribbon::STATUS_LEFT {
            hots.push(Hot { rect: rect(x, top, size, size), item: Item::Small(b) });
            x += size + self.px(2);
        }
        fields[0] = Some(rect(x + self.px(8), top + self.px(4), self.px(36), self.px(18)));
        self.count_label = rect(x + self.px(52), top, self.px(80), size);
        let mut right = w - self.px(8);
        for (i, b) in ribbon::STATUS_RIGHT.iter().enumerate().rev() {
            right -= size;
            hots.push(Hot { rect: rect(right, top, size, size), item: Item::Small(b) });
            // El porcentaje queda entre los dos botones de zoom.
            if i == ribbon::STATUS_RIGHT.len() - 1 {
                right -= self.px(52);
                self.zoom_label = rect(right, top, self.px(52), size);
            }
        }
    }

    /// Pantalla inicial: abrir, convertir y recientes.
    fn place_start(&self, hots: &mut Vec<Hot>) {
        let (a, hero) = (self.area(), self.hero());
        let label = gfx::text_width(self.fonts.bold, "Abrir PDF") + self.px(56);
        let open =
            rect(hero.right - label - self.px(28), (hero.top + hero.bottom - self.px(44)) / 2, label, self.px(44));
        hots.push(Hot { rect: open, item: Item::OpenBig });
        let mut y = hero.bottom + self.px(48);
        let cards: Vec<_> = ribbon::cards().collect();
        let (gap, width) = (self.px(10), hero.right - hero.left);
        let card_w = (width - gap * (cards.len() as i32 - 1)) / cards.len() as i32;
        for (i, b) in cards.into_iter().enumerate() {
            let r = rect(hero.left + (card_w + gap) * i as i32, y, card_w, self.px(92));
            hots.push(Hot { rect: r, item: Item::Card(b) });
        }
        y += self.px(92 + 48);
        if !self.settings.borrow().session.is_empty() {
            let width = gfx::text_width(self.fonts.text, "Reabrir lo último") + self.px(48);
            let r = rect(hero.right - width, y - self.px(38), width, self.px(30));
            hots.push(Hot { rect: r, item: Item::Reopen });
        }
        let recent = self.settings.borrow().recent.len();
        for i in 0..recent {
            let r = rect(hero.left, y, width, self.px(44));
            if r.bottom > a.bottom - self.px(8) {
                break;
            }
            hots.push(Hot { rect: r, item: Item::Recent(i) });
            y += self.px(46);
        }
    }

    /// Recuadro principal de la pantalla inicial.
    fn hero(&self) -> RECT {
        let a = self.area();
        let width = self.px(840).min(a.right - a.left - self.px(48));
        rect((a.left + a.right - width) / 2, a.top + self.px(24), width, self.px(116))
    }

    fn toast_rect(&self) -> RECT {
        let a = self.area();
        let (w, h) = (self.px(430), self.px(86));
        rect((a.left + a.right - w) / 2, a.bottom - h - self.px(18), w, h)
    }

    // ---- Foco ----

    pub fn focus_document(&self) {
        self.focus(self.hwnd);
    }

    /// Da el foco solo si la ventana ya está activa: `SetFocus` la traería al frente.
    fn focus(&self, target: HWND) {
        // SAFETY: ventana propia o control hijo vivo.
        unsafe {
            if self.is_shown && GetForegroundWindow() == self.hwnd {
                SetFocus(target);
            }
        }
    }

    // ---- Geometría ----

    /// Pasa un rectángulo del documento a coordenadas de la ventana.
    fn on_screen(&self, r: PxRect) -> PxRect {
        let a = self.area();
        PxRect { x: r.x - self.scroll.0 + f64::from(a.left), y: r.y - self.scroll.1 + f64::from(a.top), ..r }
    }

    /// Lleva un rectángulo 0..1 de una página a la ventana.
    fn rect_on_screen(&self, page: usize, r: Rect) -> Option<RECT> {
        let p = self.on_screen(self.layout.rect(page)?);
        Some(to_rect(within(r, p, self.layout.rotation())))
    }

    /// Barra de desplazamiento: carril y tirador.
    fn scroll_bar(&self) -> Option<(RECT, RECT)> {
        let (a, content, view) = (self.area(), self.layout.content().1, self.view().1);
        if !self.is_ready() || self.is_presenting() || content <= view {
            return None;
        }
        let track = RECT {
            left: a.right - self.px(12),
            top: a.top + self.px(3),
            right: a.right,
            bottom: a.bottom - self.px(3),
        };
        let length = f64::from(track.bottom - track.top);
        let thumb = (length * view / content).max(f64::from(self.px(36)));
        let top = f64::from(track.top) + (length - thumb) * self.scroll.1 / (content - view);
        Some((track, RECT { top: top as i32, bottom: (top + thumb) as i32, ..track }))
    }
}

/// Marca con la punta en `to`. Los puntos van en 0..1 de la página, cuya proporción es `aspect`.
fn arrow(from: Point, to: Point, aspect: f32) -> Vec<Vec<Point>> {
    const HEAD: f32 = 0.022;
    let (dx, dy) = ((to.0 - from.0) * aspect, to.1 - from.1);
    let length = dx.hypot(dy).max(1e-6);
    let (ux, uy) = (dx / length, dy / length);
    let head = HEAD.min(length * 0.5);
    let wing = |side: f32| {
        let (x, y) = (-ux * 0.87 + uy * 0.5 * side, -uy * 0.87 - ux * 0.5 * side);
        (to.0 + x * head / aspect, to.1 + y * head)
    };
    vec![vec![from, to], vec![wing(1.0), to, wing(-1.0)]]
}

/// Curva que pasa por todos los puntos de un trazo: une lo que el ratón da a saltos.
fn smooth(points: &[Point]) -> Vec<Point> {
    const STEPS: usize = 4;
    if points.len() < 3 {
        return points.to_vec();
    }
    let far = |a: Point, b: Point| (b.0 - a.0).hypot(b.1 - a.1).max(1e-6);
    // Dirección en cada punto, según lo lejos que estén sus vecinos: así un salto largo no se pasa de la curva.
    let slope = |i: usize| -> Point {
        let (p, q) = (points[i], points[(i + 1).min(points.len() - 1)]);
        let o = points[i.saturating_sub(1)];
        if i == 0 {
            return ((q.0 - p.0) / far(p, q), (q.1 - p.1) / far(p, q));
        }
        if i + 1 == points.len() {
            return ((p.0 - o.0) / far(o, p), (p.1 - o.1) / far(o, p));
        }
        let (a, b) = (far(o, p), far(p, q));
        let mix = |o: f32, p: f32, q: f32| ((p - o) / a * b + (q - p) / b * a) / (a + b);
        (mix(o.0, p.0, q.0), mix(o.1, p.1, q.1))
    };
    let mut out = vec![points[0]];
    for i in 0..points.len() - 1 {
        let (p, q, size) = (points[i], points[i + 1], far(points[i], points[i + 1]));
        let (m, n) = (slope(i), slope(i + 1));
        out.extend((1..=STEPS).map(|s| {
            let t = s as f32 / STEPS as f32;
            let (t2, t3) = (t * t, t * t * t);
            let one = |p: f32, m: f32, q: f32, n: f32| {
                (2.0 * t3 - 3.0 * t2 + 1.0) * p
                    + (t3 - 2.0 * t2 + t) * m * size
                    + (3.0 * t2 - 2.0 * t3) * q
                    + (t3 - t2) * n * size
            };
            (one(p.0, m.0, q.0, n.0), one(p.1, m.1, q.1, n.1))
        }));
    }
    out
}

/// Recorta los trazos a su contorno y los lleva a 0..1. Devuelve también su proporción.
fn normalize(strokes: &[Vec<Point>], aspect: f32) -> Option<(Vec<Vec<Point>>, f32)> {
    let points = || strokes.iter().filter(|s| s.len() > 1).flatten();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in points() {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    let (w, h) = (x1 - x0, y1 - y0);
    if points().next().is_none() || w.max(h) < 0.02 {
        return None;
    }
    // Un trazo recto no tiene alto o ancho propio.
    let (w, h) = (w.max(0.01), h.max(0.01));
    let strokes = strokes
        .iter()
        .filter(|s| s.len() > 1)
        .map(|s| s.iter().map(|p| ((p.0 - x0) / w, (p.1 - y0) / h)).collect())
        .collect();
    Some((strokes, w * aspect / h))
}

/// Colores para leer: cálidos o con fondo oscuro.
fn tint_pixels(pixels: &mut [u32], tint: Tint) {
    let map = |f: &dyn Fn(u32) -> [u32; 3]| -> [[u32; 256]; 3] {
        let mut table = [[0; 256]; 3];
        for v in 0..256u32 {
            let c = f(v);
            for (channel, value) in table.iter_mut().zip(c) {
                channel[v as usize] = value;
            }
        }
        table
    };
    // Azul, verde y rojo, en el orden de los píxeles.
    let table = match tint {
        Tint::None => return,
        Tint::Sepia => map(&|v| [v * 205 / 255, v * 232 / 255, v * 246 / 255]),
        Tint::Dark => map(&|v| [41 + (255 - v) * 193 / 255, 27 + (255 - v) * 193 / 255, 20 + (255 - v) * 193 / 255]),
    };
    for p in pixels {
        let [b, g, r, _] = p.to_le_bytes().map(usize::from);
        *p = table[0][b] | table[1][g] << 8 | table[2][r] << 16;
    }
}

/// Lleva un rectángulo 0..1 de la página a píxeles.
fn within(r: Rect, page: PxRect, turns: u8) -> PxRect {
    let r = r.rotated(turns);
    PxRect {
        x: page.x + f64::from(r.x0) * page.w,
        y: page.y + f64::from(r.y0) * page.h,
        w: f64::from(r.x1 - r.x0) * page.w,
        h: f64::from(r.y1 - r.y0) * page.h,
    }
}

fn to_rect(r: PxRect) -> RECT {
    RECT {
        left: r.x.round() as i32,
        top: r.y.round() as i32,
        right: (r.x + r.w).round() as i32,
        bottom: (r.y + r.h).round() as i32,
    }
}

fn set_font(hwnd: HWND, font: HFONT) {
    // SAFETY: control hijo vivo; quien llama mantiene viva la fuente mientras se usa.
    unsafe { SendMessageW(hwnd, WM_SETFONT, font as usize, 1) };
}

/// Muestra un control en una posición, o lo oculta.
fn show(hwnd: HWND, r: Option<RECT>) {
    // SAFETY: control hijo vivo; sus avisos no vuelven a tomar prestado el estado.
    unsafe {
        if let Some(r) = r {
            MoveWindow(hwnd, r.left, r.top, r.right - r.left, r.bottom - r.top, 1);
        }
        ShowWindow(hwnd, if r.is_some() { SW_SHOWNA } else { SW_HIDE });
    }
}

pub fn get_text(hwnd: HWND) -> String {
    // SAFETY: control hijo vivo; el búfer incluye el NUL final.
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

fn set_text(hwnd: HWND, text: &str) {
    let text = wide(&text.replace('\n', "\r\n"));
    // SAFETY: control hijo vivo y cadena terminada en NUL.
    unsafe { SetWindowTextW(hwnd, text.as_ptr()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_signatures() {
        let (s, aspect) = normalize(&[vec![(0.2, 0.4), (0.6, 0.5)], vec![(0.1, 0.1)]], 2.0).expect("hay trazo");
        assert_eq!(s.len(), 1);
        assert!((aspect - 8.0).abs() < 0.01 && (s[0][1].0 - 1.0).abs() < 1e-5 && (s[0][1].1 - 1.0).abs() < 1e-4);
        assert!(normalize(&[vec![(0.5, 0.5)]], 2.0).is_none());
    }

    #[test]
    fn arrows_point_at_the_target() {
        let a = arrow((0.1, 0.5), (0.5, 0.5), 0.7);
        assert_eq!(a[1][1], (0.5, 0.5));
        assert!(a[1][0].0 < 0.5 && a[1][2].0 < 0.5 && (a[1][0].1 - 0.5) * (a[1][2].1 - 0.5) < 0.0);
    }

    #[test]
    fn tints_keep_contrast() {
        for tint in [Tint::Sepia, Tint::Dark] {
            let mut p = [0xFF_FFFF, 0];
            tint_pixels(&mut p, tint);
            assert!((p[0] & 0xFF).abs_diff(p[1] & 0xFF) > 150, "{p:06X?}");
        }
    }
}
