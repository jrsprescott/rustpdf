//! Órdenes del programa y su distribución en la cinta.

use crate::pdfium::{Markup, Rgb};
use crate::theme::{Color, Hue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Hand,
    Select,
    Markup(Markup),
    Note,
    TextBox,
    Callout,
    Pen,
    Rectangle,
    Ellipse,
    Line,
    Arrow,
    Eraser,
    EditText,
    /// Cambiar un párrafo entero.
    Paragraph,
    EditObject,
    /// Dibujar o cambiar un enlace.
    Link,
    /// Dibujar o quitar un campo rellenable.
    Field,
    /// Medir una distancia.
    Distance,
    /// Medir un área marcando sus esquinas.
    Area,
    /// Marcar una zona para censurarla.
    Redact,
    /// Copiar una zona como imagen.
    Snapshot,
    /// Colocar la firma o la imagen elegida.
    Place,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    None,
    Sepia,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Word,
    Excel,
    PowerPoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Open,
    Save,
    SaveAs,
    Print,
    Undo,
    Redo,
    Theme,
    SidePanel,
    Tool(Tool),
    SignDraw,
    SignImage,
    InsertImage,
    Ocr,
    Scan,
    CleanScan,
    Dossier,
    AddBookmark,
    RenameBookmark,
    RemoveBookmark,
    Properties,
    Attachments,
    HiddenData,
    Resize,
    SplitLot,
    Sheets,
    Repair,
    FindInFolder,
    Watch,
    Archive,
    Audit,
    Batch,
    Compare,
    Folio,
    Protect,
    Unlock,
    /// Colocar un sello de oficina.
    Seal,
    /// Buscar contenido peligroso.
    Review,
    /// Mostrar u ocultar el asistente.
    Assistant,
    /// Idiomas del reconocimiento de texto.
    OcrLanguages,
    /// Idioma de la interfaz.
    Language,
    /// Encabezado y pie de página.
    Band,
    /// Buscar y reemplazar texto.
    Replace,
    /// Lista de comentarios.
    Comments,
    ReadAloud,
    /// Escala de las medidas.
    Scale,
    Translate,
    /// Leer lo escrito a mano.
    Handwriting,
    /// Datos de varios formularios a una hoja de Excel.
    FormData,
    /// Crear los campos de un formulario impreso.
    DetectFields,
    /// Un documento por cada fila de un libro de Excel.
    FillFromExcel,
    /// Firmar una copia con un certificado.
    SignDigital,
    /// Firmar varios archivos seguidos.
    SignMany,
    /// Panel con lo insertado en el documento.
    Elements,
    /// Versión, licencia y proyecto.
    About,
    /// Pasar el documento a otra ventana, al lado.
    TwoWindows,
    /// Abrir al empezar lo que quedó abierto.
    Reopens,
    /// Servicio que certifica la hora de las firmas.
    TimeStamp,
    /// Informe de validación de las firmas.
    Validate,
    /// Crear los marcadores a partir de los títulos.
    AutoBookmarks,
    /// Buscar páginas faltantes o desordenadas por su número.
    CheckNumbers,
    /// Buscar una función del programa.
    Functions,
    RedactHits,
    RedactPersonal,
    RedactClear,
    RedactApply,
    ShowLog,
    CloseTab,
    NextTab,
    PrevTab,
    Watermark,
    NumberPages,
    Flatten,
    InsertBlank,
    InsertPdf,
    DeletePages,
    ExtractPages,
    RotatePages,
    PageUp,
    PageDown,
    Split,
    Merge,
    ToOffice(Kind),
    ToImages,
    ToText,
    FromOffice(Kind),
    FromImages,
    Compress,
    PrevPage,
    NextPage,
    ZoomOut,
    ZoomIn,
    ActualSize,
    FitWidth,
    FitPage,
    RotateView,
    Columns(usize),
    Tint(Tint),
    AutoScroll,
    FullScreen,
    Slides,
    /// Buscar una versión nueva del programa.
    Updates,
    PrevHit,
    NextHit,
    Find,
    Copy,
    SelectPage,
    Delete,
    Escape,
}

impl Cmd {
    /// Se puede usar sin ningún documento abierto.
    pub fn works_empty(self) -> bool {
        matches!(
            self,
            Self::Open
                | Self::Merge
                | Self::FromOffice(_)
                | Self::FromImages
                | Self::Scan
                | Self::Dossier
                | Self::Sheets
                | Self::Repair
                | Self::FindInFolder
                | Self::Watch
                | Self::Batch
                | Self::SignMany
                | Self::TimeStamp
                | Self::FormData
                | Self::Functions
                | Self::OcrLanguages
                | Self::Language
                | Self::Updates
                | Self::Reopens
                | Self::About
                | Self::ShowLog
                | Self::CloseTab
                | Self::NextTab
                | Self::PrevTab
                | Self::Theme
                | Self::SidePanel
                | Self::FullScreen
                | Self::Escape
        )
    }

    /// Color de su familia.
    pub fn hue(self) -> Hue {
        match self {
            Self::Tool(Tool::Note | Tool::Callout) | Self::Comments => Hue::Amber,
            Self::Tool(Tool::Pen | Tool::Line | Tool::Arrow | Tool::Rectangle | Tool::Ellipse) => Hue::Violet,
            Self::Tool(Tool::Distance | Tool::Area) | Self::Scale => Hue::Teal,
            Self::Tool(Tool::Redact | Tool::Eraser) => Hue::Red,
            Self::Tool(Tool::TextBox | Tool::EditText | Tool::Paragraph) | Self::Replace => Hue::Blue,
            Self::Tool(Tool::Link | Tool::EditObject) | Self::Elements => Hue::Indigo,
            Self::Tool(Tool::Field) | Self::DetectFields => Hue::Teal,
            Self::Tool(Tool::Snapshot) | Self::InsertImage | Self::FromImages | Self::ToImages => Hue::Green,
            Self::Tool(_) | Self::SidePanel | Self::Theme | Self::ShowLog | Self::Properties => Hue::Slate,
            Self::Open | Self::InsertPdf | Self::FindInFolder | Self::Batch | Self::Watch | Self::Dossier => Hue::Amber,
            Self::Save | Self::SaveAs | Self::ToText | Self::About | Self::Find | Self::Functions => Hue::Blue,
            Self::Print | Self::Compress | Self::Repair | Self::Flatten | Self::Resize => Hue::Slate,
            Self::Undo | Self::Redo | Self::RotatePages | Self::RotateView | Self::Merge | Self::Split => Hue::Indigo,
            Self::SignDraw | Self::SignImage | Self::SignDigital | Self::SignMany | Self::Validate => Hue::Blue,
            Self::Seal | Self::Watermark | Self::Attachments => Hue::Rose,
            Self::TimeStamp | Self::PageUp | Self::PageDown | Self::Band | Self::NumberPages | Self::Folio => Hue::Teal,
            Self::Protect
            | Self::CheckNumbers
            | Self::Archive
            | Self::InsertBlank
            | Self::FormData
            | Self::FillFromExcel => Hue::Green,
            Self::Unlock => Hue::Amber,
            Self::DeletePages | Self::RemoveBookmark | Self::RedactClear | Self::RedactApply => Hue::Red,
            Self::RedactHits | Self::RedactPersonal | Self::HiddenData | Self::Review => Hue::Red,
            Self::Ocr | Self::Scan | Self::CleanScan | Self::SplitLot | Self::Sheets => Hue::Cyan,
            Self::OcrLanguages | Self::Language | Self::Translate | Self::Compare => Hue::Cyan,
            Self::Assistant | Self::Handwriting | Self::ReadAloud | Self::Slides => Hue::Violet,
            Self::AddBookmark | Self::RenameBookmark | Self::AutoBookmarks => Hue::Amber,
            Self::Audit | Self::Updates => Hue::Green,
            Self::Tint(Tint::None) => Hue::Amber,
            Self::Tint(Tint::Sepia) => Hue::Rose,
            Self::Tint(Tint::Dark) => Hue::Indigo,
            _ => Hue::Blue,
        }
    }

    /// Cambia el documento, así que no está disponible en los que tienen firma digital.
    pub fn modifies(self) -> bool {
        match self {
            Self::Tool(t) => !matches!(t, Tool::Hand | Tool::Select | Tool::Snapshot),
            Self::Undo
            | Self::Redo
            | Self::SignDraw
            | Self::SignImage
            | Self::InsertImage
            | Self::Ocr
            | Self::CleanScan
            | Self::AddBookmark
            | Self::RenameBookmark
            | Self::RemoveBookmark
            | Self::AutoBookmarks
            | Self::HiddenData
            | Self::Folio
            | Self::Seal
            | Self::Band
            | Self::Replace
            | Self::DetectFields
            | Self::RedactHits
            | Self::RedactPersonal
            | Self::RedactClear
            | Self::RedactApply
            | Self::Watermark
            | Self::NumberPages
            | Self::Flatten
            | Self::InsertBlank
            | Self::InsertPdf
            | Self::DeletePages
            | Self::RotatePages
            | Self::PageUp
            | Self::PageDown
            | Self::Delete => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Glyph(&'static str),
    /// Letra sobre un cuadro de color, para los formatos de Office.
    Badge(&'static str, Color),
    /// Letra con la marca dibujada en el color elegido.
    Mark(Markup),
    Line,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Button {
    pub cmd: Cmd,
    pub icon: Icon,
    pub label: &'static str,
    pub hint: &'static str,
}

#[derive(Debug)]
pub enum Cell {
    Button(Button),
    /// Empieza un grupo, con el nombre que se muestra debajo.
    Group(&'static str),
    Colors,
    Widths,
    /// Fuente, tamaño, negrita y cursiva de lo que se escribe.
    Letter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Home,
    Comment,
    Edit,
    Pages,
    Convert,
    Sign,
    Protect,
    Scans,
    Dossier,
    Tools,
    View,
}

/// Cada pestaña responde a una pregunta: qué se quiere hacer. Una función está en una sola;
/// «Inicio» repite las más usadas.
pub const TABS: [(Tab, &str); 11] = [
    (Tab::Home, "Inicio"),
    (Tab::Edit, "Editar"),
    (Tab::Comment, "Comentar"),
    (Tab::Pages, "Páginas"),
    (Tab::Convert, "Convertir"),
    (Tab::Sign, "Firmar"),
    (Tab::Protect, "Proteger"),
    (Tab::Scans, "Escaneos"),
    (Tab::Dossier, "Expediente"),
    (Tab::Tools, "Herramientas"),
    (Tab::View, "Vista"),
];

pub const COLORS: [Rgb; 7] = [
    Rgb(255, 210, 0),
    Rgb(74, 200, 90),
    Rgb(56, 160, 255),
    Rgb(255, 120, 170),
    Rgb(220, 38, 38),
    Rgb(20, 60, 170),
    Rgb(20, 20, 20),
];
/// Grosores de trazo en puntos.
pub const WIDTHS: [f32; 3] = [1.0, 2.0, 4.0];

const WORD: Color = 0x2B_579A;
const EXCEL: Color = 0x1E_7145;
const POWER_POINT: Color = 0xC4_3E1C;

const fn button(cmd: Cmd, icon: &'static str, label: &'static str, hint: &'static str) -> Button {
    Button { cmd, icon: Icon::Glyph(icon), label, hint }
}

const fn glyph(cmd: Cmd, icon: &'static str, label: &'static str, hint: &'static str) -> Cell {
    Cell::Button(button(cmd, icon, label, hint))
}

const fn cell(cmd: Cmd, icon: Icon, label: &'static str, hint: &'static str) -> Cell {
    Cell::Button(Button { cmd, icon, label, hint })
}

const fn tool(tool: Tool, icon: &'static str, label: &'static str, hint: &'static str) -> Cell {
    glyph(Cmd::Tool(tool), icon, label, hint)
}

const fn mark(m: Markup, label: &'static str, hint: &'static str) -> Cell {
    cell(Cmd::Tool(Tool::Markup(m)), Icon::Mark(m), label, hint)
}

/// Accesos fijos a la izquierda de las pestañas.
pub static QUICK: [Button; 5] = [
    button(Cmd::SidePanel, "\u{E8A0}", "", "Mostrar u ocultar el panel lateral"),
    button(Cmd::Open, "\u{E8E5}", "", "Abrir (Ctrl+O)"),
    button(Cmd::Save, "\u{E74E}", "", "Guardar (Ctrl+S)"),
    button(Cmd::Undo, "\u{E7A7}", "", "Deshacer (Ctrl+Z)"),
    button(Cmd::Redo, "\u{E7A6}", "", "Rehacer (Ctrl+Y)"),
];
pub static THEME: Button = button(Cmd::Theme, "\u{E793}", "", "Cambiar entre tema claro y oscuro");
pub static ABOUT: Button = button(Cmd::About, "\u{E946}", "", "Acerca de RustPDF: versión y licencia");
pub static FUNCTIONS: Button = button(Cmd::Functions, "\u{EA80}", "", "Buscar una función del programa (Ctrl+K)");
pub static LANGUAGE: Button = button(Cmd::Language, "\u{E774}", "", "Idioma del programa · Language");
pub static HITS: [Button; 2] = [
    button(Cmd::PrevHit, "\u{E70E}", "", "Coincidencia anterior (Mayús+F3)"),
    button(Cmd::NextHit, "\u{E70D}", "", "Coincidencia siguiente (F3)"),
];
pub static STATUS_LEFT: [Button; 2] = [
    button(Cmd::PrevPage, "\u{E70E}", "", "Página anterior (Ctrl+RePág)"),
    button(Cmd::NextPage, "\u{E70D}", "", "Página siguiente (Ctrl+AvPág)"),
];
pub static STATUS_RIGHT: [Button; 4] = [
    button(Cmd::FitWidth, "\u{E8AB}", "", "Ajustar al ancho (Ctrl+2)"),
    button(Cmd::FitPage, "\u{E9A6}", "", "Página completa (Ctrl+0)"),
    button(Cmd::ZoomOut, "\u{E738}", "", "Alejar (Ctrl+-)"),
    button(Cmd::ZoomIn, "\u{E710}", "", "Acercar (Ctrl++)"),
];

static HOME: [Cell; 19] = [
    Cell::Group("Cursor"),
    tool(Tool::Hand, "\u{E815}", "Mano", "Arrastrar para desplazarse"),
    tool(Tool::Select, "\u{E8D3}", "Seleccionar", "Seleccionar y copiar texto"),
    Cell::Group("Archivo"),
    glyph(Cmd::Open, "\u{E8E5}", "Abrir", "Abrir un PDF (Ctrl+O)"),
    glyph(Cmd::Save, "\u{E74E}", "Guardar", "Guardar los cambios (Ctrl+S)"),
    glyph(Cmd::SaveAs, "\u{E792}", "Guardar como", "Guardar con otro nombre (Ctrl+Mayús+S)"),
    glyph(Cmd::Print, "\u{E749}", "Imprimir", "Imprimir (Ctrl+P)"),
    Cell::Group("Lo más usado"),
    tool(Tool::TextBox, "\u{E8D2}", "Agregar texto", "Escribir en la página"),
    glyph(Cmd::SignDraw, "\u{EE56}", "Dibujar firma", "Dibujar la firma y colocarla en la página"),
    glyph(Cmd::Seal, "\u{E73A}", "Sello", "Poner un sello con fecha, número y responsable"),
    glyph(Cmd::Ocr, "\u{E8C1}", "Reconocer texto", "Permite buscar y copiar en documentos escaneados"),
    glyph(Cmd::Merge, "\u{EA3C}", "Unir PDF", "Unir varios archivos en un PDF"),
    glyph(Cmd::Split, "\u{E8C6}", "Separar PDF", "Crear un PDF por página o por rangos, como 1-3 y 4-8"),
    glyph(Cmd::DeletePages, "\u{E74D}", "Quitar hojas", "Eliminar las páginas marcadas en el panel"),
    glyph(Cmd::Compress, "\u{E73F}", "Comprimir", "Crear una copia que ocupe menos"),
    cell(Cmd::ToOffice(Kind::Word), Icon::Badge("W", WORD), "PDF a Word", "Convertir este PDF a Word"),
    glyph(Cmd::Assistant, "\u{E99A}", "Asistente", "Resumir el documento y hacerle preguntas, sin enviarlo a Internet"),
];

static EDIT: [Cell; 18] = [
    Cell::Group("Texto del documento"),
    tool(Tool::EditText, "\u{E8AC}", "Editar texto", "Cambiar una línea del documento"),
    tool(
        Tool::Paragraph,
        "\u{E8E4}",
        "Editar párrafo",
        "Cambiar un párrafo entero: el texto se vuelve a repartir en sus renglones",
    ),
    glyph(Cmd::Replace, "\u{E8EE}", "Reemplazar", "Cambiar un texto en todo el documento (Ctrl+H)"),
    Cell::Group("Insertar"),
    tool(Tool::TextBox, "\u{E8D2}", "Agregar texto", "Escribir en la página"),
    glyph(Cmd::InsertImage, "\u{E8B9}", "Imagen", "Insertar una imagen"),
    tool(Tool::Link, "\u{E71B}", "Enlace", "Arrastra para crear un enlace; haz clic en uno para cambiarlo"),
    Cell::Group("Formulario"),
    tool(Tool::Field, "\u{F0E3}", "Campo", "Arrastra para crear un campo rellenable; haz clic en uno para quitarlo"),
    glyph(
        Cmd::DetectFields,
        "\u{E773}",
        "Detectar campos",
        "Crear los campos de un formulario impreso a partir de sus líneas y casillas",
    ),
    Cell::Group("Lo insertado"),
    tool(
        Tool::EditObject,
        "\u{E7C2}",
        "Mover o editar",
        "Mover, cambiar de tamaño o borrar (Supr). Doble clic para editar",
    ),
    glyph(Cmd::Elements, "\u{E8FD}", "Elementos", "Mostrar u ocultar el panel con lo insertado en el documento"),
    glyph(Cmd::Flatten, "\u{E81E}", "Fijar cambios", "Integrar comentarios y formularios en la página"),
    Cell::Group("Color y letra"),
    Cell::Colors,
    Cell::Letter,
];

static COMMENT: [Cell; 25] = [
    Cell::Group("Cursor"),
    tool(Tool::Select, "\u{E8D3}", "Seleccionar", "Seleccionar y copiar texto"),
    Cell::Group("Marcar texto"),
    mark(Markup::Highlight, "Resaltar", "Resaltar el texto seleccionado"),
    mark(Markup::Underline, "Subrayar", "Subrayar el texto seleccionado"),
    mark(Markup::StrikeOut, "Tachar", "Tachar el texto seleccionado"),
    mark(Markup::Squiggly, "Ondulado", "Subrayado ondulado"),
    Cell::Group("Notas"),
    tool(Tool::Note, "\u{E70B}", "Nota", "Añadir una nota"),
    tool(Tool::Callout, "\u{E90A}", "Llamada", "Arrastra desde lo que quieres señalar hasta el texto"),
    glyph(Cmd::Comments, "\u{E8F2}", "Comentarios", "Ver juntos todos los comentarios y guardar la lista"),
    Cell::Group("Dibujar"),
    tool(Tool::Pen, "\u{EDC6}", "Lápiz", "Dibujar a mano"),
    cell(Cmd::Tool(Tool::Line), Icon::Line, "Línea", "Dibujar una línea"),
    tool(Tool::Arrow, "\u{E72A}", "Flecha", "Dibujar una flecha"),
    tool(Tool::Rectangle, "\u{E739}", "Rectángulo", "Dibujar un rectángulo"),
    tool(Tool::Ellipse, "\u{EA3A}", "Elipse", "Dibujar una elipse"),
    tool(Tool::Eraser, "\u{E75C}", "Borrador", "Borrar un comentario con un clic"),
    Cell::Group("Medir"),
    tool(Tool::Distance, "\u{ED5E}", "Distancia", "Medir de un punto a otro"),
    tool(Tool::Area, "\u{EF20}", "Área", "Medir un área: marca sus esquinas y termina con doble clic"),
    glyph(Cmd::Scale, "\u{E799}", "Escala", "Elegir la escala y la unidad de las medidas"),
    Cell::Group("Color y grosor"),
    Cell::Colors,
    Cell::Widths,
];

static PAGES: [Cell; 17] = [
    Cell::Group("Insertar"),
    glyph(Cmd::InsertBlank, "\u{E8A5}", "En blanco", "Insertar una página en blanco después de la actual"),
    glyph(Cmd::InsertPdf, "\u{E8B5}", "Insertar PDF", "Insertar las páginas de otro PDF o imagen"),
    Cell::Group("Páginas marcadas"),
    glyph(Cmd::DeletePages, "\u{E74D}", "Quitar hojas", "Eliminar las páginas marcadas en el panel"),
    glyph(Cmd::ExtractPages, "\u{EDE1}", "Extraer hojas", "Guardar las páginas marcadas en otro PDF"),
    glyph(Cmd::RotatePages, "\u{E7AD}", "Girar", "Girar las páginas marcadas"),
    glyph(Cmd::PageUp, "\u{E74A}", "Subir", "Mover la página hacia el principio. También se arrastra en el panel"),
    glyph(Cmd::PageDown, "\u{E74B}", "Bajar", "Mover la página hacia el final. También se arrastra en el panel"),
    Cell::Group("Unir y separar"),
    glyph(Cmd::Merge, "\u{EA3C}", "Unir PDF", "Unir varios archivos en un PDF"),
    glyph(Cmd::Split, "\u{E8C6}", "Separar PDF", "Crear un PDF por página o por rangos, como 1-3 y 4-8"),
    Cell::Group("Todas las páginas"),
    glyph(Cmd::Band, "\u{E8A1}", "Encabezado", "Poner encabezado y pie en todas las páginas"),
    glyph(Cmd::Watermark, "\u{EB42}", "Marca de agua", "Añadir un texto a todas las páginas"),
    glyph(Cmd::NumberPages, "\u{E8EC}", "Numerar", "Numerar las páginas: tipo de número, forma y posición"),
    glyph(Cmd::Resize, "\u{E7A8}", "Ajustar", "Pasar a A4, recortar márgenes o varias por hoja"),
];

static CONVERT: [Cell; 13] = [
    Cell::Group("Convertir este PDF"),
    cell(Cmd::ToOffice(Kind::Word), Icon::Badge("W", WORD), "PDF a Word", "Convertir este PDF a Word"),
    cell(Cmd::ToOffice(Kind::Excel), Icon::Badge("X", EXCEL), "PDF a Excel", "Convertir este PDF a Excel"),
    cell(
        Cmd::ToOffice(Kind::PowerPoint),
        Icon::Badge("P", POWER_POINT),
        "PDF a PPT",
        "Convertir este PDF a PowerPoint",
    ),
    glyph(Cmd::ToImages, "\u{E8B9}", "PDF a JPG", "Crear una imagen por página"),
    tool(Tool::Snapshot, "\u{E7A8}", "Copiar zona", "Arrastra sobre una parte de la página para copiarla como imagen"),
    glyph(Cmd::ToText, "\u{E8A5}", "PDF a texto", "Guardar solo el texto"),
    glyph(Cmd::Archive, "\u{E7B8}", "PDF/A", "Crear una copia para archivo a largo plazo"),
    Cell::Group("Crear un PDF"),
    cell(Cmd::FromOffice(Kind::Word), Icon::Badge("W", WORD), "Word a PDF", "Convertir documentos de Word a PDF"),
    cell(Cmd::FromOffice(Kind::Excel), Icon::Badge("X", EXCEL), "Excel a PDF", "Convertir libros de Excel a PDF"),
    cell(
        Cmd::FromOffice(Kind::PowerPoint),
        Icon::Badge("P", POWER_POINT),
        "PPT a PDF",
        "Convertir presentaciones a PDF",
    ),
    glyph(Cmd::FromImages, "\u{E8B9}", "JPG a PDF", "Unir imágenes en un PDF"),
];

static SIGN: [Cell; 10] = [
    Cell::Group("Firma a mano y sello"),
    glyph(Cmd::SignDraw, "\u{EE56}", "Dibujar firma", "Dibujar la firma y colocarla en la página"),
    glyph(Cmd::SignImage, "\u{E8B9}", "Firma con imagen", "Colocar una firma guardada como imagen"),
    glyph(Cmd::Seal, "\u{E73A}", "Sello", "Poner un sello con fecha, número y responsable"),
    Cell::Group("Firma con certificado"),
    glyph(Cmd::SignDigital, "\u{EB95}", "Firma digital", "Firmar una copia con tu certificado o DNI electrónico"),
    glyph(Cmd::SignMany, "\u{E762}", "Firmar varios", "Firmar de una vez varios PDF con el mismo certificado"),
    glyph(Cmd::TimeStamp, "\u{E823}", "Hora certificada", "Elegir el servicio que certifica la hora de tus firmas"),
    Cell::Group("Comprobar"),
    glyph(Cmd::Validate, "\u{E9D5}", "Validar firmas", "Comprobar las firmas del documento y guardar un informe"),
];

static PROTECT: [Cell; 12] = [
    Cell::Group("Contraseña"),
    glyph(Cmd::Protect, "\u{E72E}", "Poner contraseña", "Crear una copia que pida contraseña"),
    glyph(Cmd::Unlock, "\u{E785}", "Quitar contraseña", "Crear una copia sin contraseña"),
    Cell::Group("Censurar"),
    tool(Tool::Redact, "\u{E7E6}", "Marcar zona", "Arrastra sobre lo que quieras borrar para siempre"),
    glyph(Cmd::RedactHits, "\u{E721}", "Marcar búsqueda", "Marcar todas las coincidencias del buscador"),
    glyph(Cmd::RedactPersonal, "\u{E77B}", "Datos personales", "Marcar posibles DNI, celulares y correos"),
    glyph(Cmd::RedactClear, "\u{E711}", "Quitar marcas", "Quitar las marcas sin censurar nada"),
    glyph(Cmd::RedactApply, "\u{E73E}", "Aplicar censura", "Borrar de verdad lo marcado"),
    Cell::Group("Privacidad y seguridad"),
    glyph(Cmd::HiddenData, "\u{ED1A}", "Datos ocultos", "Quitar autor, comentarios, adjuntos y programas"),
    glyph(Cmd::Review, "\u{EA18}", "Revisar seguridad", "Buscar programas, enlaces engañosos y otros peligros"),
];

static SCANS: [Cell; 11] = [
    Cell::Group("Digitalizar"),
    glyph(Cmd::Scan, "\u{E8FE}", "Escanear", "Digitalizar hojas a un PDF"),
    glyph(Cmd::CleanScan, "\u{E771}", "Limpiar", "Quitar hojas en blanco, enderezar e intercalar caras"),
    Cell::Group("Reconocer"),
    glyph(Cmd::Ocr, "\u{E8C1}", "Reconocer texto", "Permite buscar y copiar en documentos escaneados"),
    glyph(Cmd::Handwriting, "\u{EE56}", "Letra manuscrita", "Pasar a texto lo escrito a mano, sin enviarlo a Internet"),
    glyph(Cmd::OcrLanguages, "\u{F2B7}", "Idiomas a leer", "Elegir o descargar los idiomas que se reconocen"),
    Cell::Group("Lotes"),
    glyph(Cmd::SplitLot, "\u{E8C6}", "Separar por QR", "Repartir un lote escaneado en archivos"),
    glyph(Cmd::Sheets, "\u{ED14}", "Hojas QR", "Crear hojas separadoras para imprimir"),
    glyph(Cmd::Watch, "\u{E890}", "Vigilar carpeta", "Procesar lo que llegue a una carpeta; otra pulsación lo detiene"),
];

static DOSSIER: [Cell; 9] = [
    Cell::Group("Armar y foliar"),
    glyph(Cmd::Dossier, "\u{E8F1}", "Armar expediente", "Unir archivos con carátula, índice y folios"),
    glyph(Cmd::Folio, "\u{E9D5}", "Foliar", "Poner folios con el formato de la entidad"),
    glyph(Cmd::CheckNumbers, "\u{E9D9}", "Revisar folios", "Buscar páginas faltantes, repetidas o fuera de su sitio"),
    Cell::Group("Índice"),
    glyph(Cmd::AutoBookmarks, "\u{E8FD}", "Crear índice", "Crear una página de índice y los marcadores"),
    glyph(Cmd::AddBookmark, "\u{E8A4}", "Marcador", "Añadir un marcador a la página actual"),
    glyph(Cmd::RenameBookmark, "\u{E8AC}", "Renombrar marcador", "Cambiar el nombre del marcador elegido en el índice"),
    glyph(Cmd::RemoveBookmark, "\u{E74D}", "Quitar marcador", "Quitar el marcador elegido en el índice"),
];

static TOOLS: [Cell; 21] = [
    Cell::Group("Este documento"),
    glyph(Cmd::Compress, "\u{E73F}", "Comprimir", "Crear una copia que ocupe menos"),
    glyph(Cmd::Compare, "\u{E8AB}", "Comparar", "Marcar lo que cambió respecto a una versión anterior"),
    glyph(Cmd::Translate, "\u{F2B7}", "Traducir", "Traducir la selección o todo el documento, sin enviarlo a Internet"),
    glyph(Cmd::Assistant, "\u{E99A}", "Asistente", "Resumir el documento y hacerle preguntas, sin enviarlo a Internet"),
    Cell::Group("Información"),
    glyph(Cmd::Properties, "\u{E946}", "Propiedades", "Ver y cambiar título, autor y asunto"),
    glyph(Cmd::Attachments, "\u{E723}", "Adjuntos", "Ver, guardar, quitar o agregar archivos adjuntos"),
    glyph(Cmd::Audit, "\u{E776}", "Accesibilidad", "Informe de lo que impide leerlo con un lector de pantalla"),
    Cell::Group("Otros archivos"),
    glyph(
        Cmd::FindInFolder,
        "\u{E721}",
        "Buscar en carpeta",
        "Buscar un texto en los PDF de una carpeta (Ctrl+Mayús+F)",
    ),
    glyph(Cmd::Batch, "\u{E8B7}", "Por lotes", "Aplicar una tarea a todos los archivos de una carpeta"),
    glyph(
        Cmd::FormData,
        "\u{E9F9}",
        "Formularios a Excel",
        "Reunir en una hoja de Excel lo escrito en varios formularios PDF",
    ),
    glyph(
        Cmd::FillFromExcel,
        "\u{E8A9}",
        "Rellenar desde Excel",
        "Crear un documento por cada fila de un Excel, con este como plantilla",
    ),
    glyph(Cmd::Repair, "\u{E90F}", "Reparar PDF", "Intentar recuperar un archivo dañado"),
    Cell::Group("Programa"),
    glyph(Cmd::Language, "\u{E774}", "Idioma", "Elegir el idioma del programa"),
    glyph(Cmd::Reopens, "\u{E81C}", "Reabrir al iniciar", "Abrir al empezar los documentos que quedaron abiertos"),
    glyph(Cmd::Updates, "\u{E895}", "Actualizar", "Buscar una versión nueva de RustPDF"),
    glyph(Cmd::ShowLog, "\u{E7BA}", "Registro", "Ver los errores anotados en este equipo"),
    glyph(Cmd::About, "\u{E946}", "Acerca de", "Versión, licencia y página del proyecto"),
];

static VIEW: [Cell; 18] = [
    Cell::Group("Tamaño"),
    glyph(Cmd::FitWidth, "\u{E8AB}", "Ancho", "Ajustar al ancho (Ctrl+2)"),
    glyph(Cmd::FitPage, "\u{E9A6}", "Página", "Página completa (Ctrl+0)"),
    glyph(Cmd::ActualSize, "\u{E8A3}", "Tamaño real", "Ver al 100 % (Ctrl+1)"),
    glyph(Cmd::RotateView, "\u{E7AD}", "Girar vista", "Girar la vista sin cambiar el archivo (Ctrl+R)"),
    Cell::Group("Disposición"),
    glyph(Cmd::Columns(1), "\u{E7C3}", "Una página", "Una página por fila"),
    glyph(Cmd::Columns(2), "\u{E89A}", "Dos páginas", "Dos páginas por fila"),
    glyph(Cmd::TwoWindows, "\u{E78B}", "Dos ventanas", "Pasar este documento a otra ventana, al lado de esta"),
    Cell::Group("Color de la página"),
    glyph(Cmd::Tint(Tint::None), "\u{E706}", "Normal", "Colores originales"),
    glyph(Cmd::Tint(Tint::Sepia), "\u{E793}", "Sepia", "Fondo cálido para leer"),
    glyph(Cmd::Tint(Tint::Dark), "\u{E708}", "Nocturno", "Páginas oscuras"),
    Cell::Group("Lectura"),
    glyph(
        Cmd::ReadAloud,
        "\u{E767}",
        "Leer en voz alta",
        "Leer la selección o desde esta página; otra pulsación lo detiene",
    ),
    glyph(Cmd::AutoScroll, "\u{EC8F}", "Desplazar solo", "Desplazamiento automático"),
    glyph(Cmd::Slides, "\u{E786}", "Presentar", "Presentar a pantalla completa, página por página (F5)"),
    glyph(Cmd::FullScreen, "\u{E740}", "Modo lectura", "Pantalla completa (F11)"),
];

pub fn cells(tab: Tab) -> &'static [Cell] {
    match tab {
        Tab::Home => &HOME,
        Tab::Comment => &COMMENT,
        Tab::Edit => &EDIT,
        Tab::Pages => &PAGES,
        Tab::Convert => &CONVERT,
        Tab::Sign => &SIGN,
        Tab::Scans => &SCANS,
        Tab::Dossier => &DOSSIER,
        Tab::Protect => &PROTECT,
        Tab::Tools => &TOOLS,
        Tab::View => &VIEW,
    }
}

/// Botón de una orden y la pestaña donde está. «Inicio» solo cuenta para lo que no está en otra.
pub fn all() -> impl Iterator<Item = (Tab, &'static Button)> {
    let tabs = TABS.iter().skip(1).chain(TABS.first());
    tabs.flat_map(|(tab, _)| {
        cells(*tab).iter().filter_map(|c| if let Cell::Button(b) = c { Some((*tab, b)) } else { None })
    })
}

/// Botones de la pantalla inicial.
pub fn cards() -> impl Iterator<Item = &'static Button> {
    const START: [Cmd; 7] = [
        Cmd::FromOffice(Kind::Word),
        Cmd::FromOffice(Kind::Excel),
        Cmd::FromOffice(Kind::PowerPoint),
        Cmd::FromImages,
        Cmd::Scan,
        Cmd::Batch,
        Cmd::Merge,
    ];
    START.iter().filter_map(|cmd| all().find(|(_, b)| b.cmd == *cmd).map(|(_, b)| b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_documents_only_allow_reading_and_exporting() {
        let allowed: Vec<Cmd> = TABS
            .iter()
            .flat_map(|(t, _)| cells(*t))
            .filter_map(|c| if let Cell::Button(b) = c { Some(b.cmd) } else { None })
            .filter(|c| !c.modifies())
            .collect();
        for cmd in [Cmd::Print, Cmd::ExtractPages, Cmd::ToOffice(Kind::Word), Cmd::SaveAs, Cmd::Tool(Tool::Hand)] {
            assert!(allowed.contains(&cmd), "{cmd:?}");
        }
        for cmd in
            [Cmd::Watermark, Cmd::Tool(Tool::Pen), Cmd::DeletePages, Cmd::Ocr, Cmd::Tool(Tool::Redact), Cmd::Folio]
        {
            assert!(!allowed.contains(&cmd), "{cmd:?}");
        }
    }

    #[test]
    fn start_screen_offers_conversions() {
        assert_eq!(cards().count(), 7);
        assert!(cards().all(|b| b.cmd.works_empty()));
    }

    /// Lo mismo en dos pestañas, o con dos nombres, confunde.
    #[test]
    fn every_function_has_one_place_and_one_name() {
        let buttons: Vec<_> = all().collect();
        for (tab, button) in &buttons {
            if button.cmd == Cmd::Tool(Tool::Select) {
                continue;
            }
            let places = buttons.iter().filter(|(t, b)| b.cmd == button.cmd && *t != Tab::Home).count();
            assert!(places <= 1, "«{}» está en {places} pestañas", button.label);
            let same = buttons.iter().filter(|(_, b)| b.cmd == button.cmd).all(|(_, b)| *b == *button);
            assert!(same, "«{}» tiene otro nombre en otra pestaña", button.label);
            let twins = buttons.iter().filter(|(t, b)| t == tab && b.label == button.label).count();
            assert_eq!(twins, 1, "«{}» se repite en su pestaña", button.label);
        }
        for (tab, name) in TABS {
            assert!(matches!(cells(tab).first(), Some(Cell::Group(_))), "«{name}» empieza con un grupo");
        }
    }
}
