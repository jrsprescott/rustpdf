//! Encargos sobre una copia del documento abierto. Se hacen en su propio hilo, sin bloquear el visor.
//!
//! El resultado es un archivo nuevo o una versión cambiada del documento, que se puede deshacer.

use std::path::{Path, PathBuf};

use crate::archive;
use crate::assistant::{self, Question};
use crate::audit;
use crate::batch::{Tools, load};
use crate::cleanup::{self, Clean};
use crate::comments::{self, Comment};
use crate::compress::{self, LEVELS, Level};
use crate::convert::{Finished, megabytes, write_file};
use crate::crypt::{self, Lock};
use crate::details::{self, Details, Hidden, Properties};
use crate::dossier::{self, Bookmark};
use crate::fields;
use crate::headings;
use crate::i18n::tr;
use crate::links;
use crate::lots::{self, Marker};
use crate::merge::{self, Merge};
use crate::numbering::{self, Report};
use crate::pdfium::{RawSignature, background_turn};
use crate::relayout;
use crate::resize::{self, Resize};
use crate::sign::{self, Signing};
use crate::signature;
use crate::threats::{self, Threat};
use crate::translate;

/// Respuesta cuando no hay letra que leer.
pub const EMPTY: &str = "No hay nada escrito en esas páginas.";

/// Archivo nuevo que se crea a partir del documento.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Make {
    Compressed(Level),
    /// Dos o cuatro páginas en cada hoja.
    PerSheet(usize),
    /// Copia PDF/A para archivo.
    Archive,
    /// Informe de accesibilidad; lleva el nombre del documento.
    Audit(String),
    /// Informe de validación de las firmas; lleva el nombre del documento.
    Validation(String, Vec<RawSignature>),
    /// Lista de comentarios como hoja de cálculo.
    Comments,
    /// El documento en otro idioma: del primero al segundo.
    Translated(&'static str, &'static str, TranslatedAs),
    /// Texto de lo escrito a mano.
    Handwriting,
    /// Copia con firma digital.
    Signed(Box<Signing>),
}

/// Cómo se entrega una traducción.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TranslatedAs {
    /// PDF con el mismo diseño.
    #[default]
    SameLook,
    /// PDF con cada página seguida de su traducción.
    Both,
    Word,
}

/// Cuadro que necesita conocer los datos del documento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Properties,
    Attachments,
    Hidden,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    Details(Ask),
    SetProperties(Properties),
    Hide(Vec<Hidden>),
    Attach(PathBuf),
    Detach(usize),
    Extract {
        at: usize,
        path: PathBuf,
    },
    Bookmark(Bookmark),
    /// Crear los marcadores a partir de los títulos, con ese número de niveles.
    Headings(usize),
    /// Revisar la numeración de las páginas.
    Numbering,
    Link(links::Change),
    /// Crear, quitar o deducir campos rellenables.
    Field(fields::Change),
    /// Reunir los comentarios.
    Comments,
    Resize(Resize),
    SplitLot {
        marker: Marker,
        template: String,
        source: String,
        folder: PathBuf,
    },
    /// Cuánto ocuparía el documento con cada nivel de compresión.
    Estimate,
    Make(Make, PathBuf),
    /// Un documento por cada fila de un libro de Excel, con este como plantilla.
    Merge(Box<Merge>),
    Clean(Clean),
    /// Buscar contenido que pueda hacer daño.
    Review,
    /// Quitar lo que encuentra [`Self::Review`].
    Disarm,
    /// Leer lo escrito a mano en una página.
    Read(usize),
    /// Pregunta para el asistente. La respuesta llega por partes, así que la atiende quien lanza el encargo.
    Consult(Question),
}

/// Copia del documento, ya sin contraseña.
pub struct Copy {
    pub data: Vec<u8>,
    /// La protección que hay que volver a poner en los archivos nuevos.
    pub lock: Option<Lock>,
    /// Tiene firma digital.
    pub is_signed: bool,
    /// Tamaño del archivo en el disco.
    pub size: u64,
}

#[derive(Debug)]
pub enum Outcome {
    Finished(Finished),
    /// Contenido nuevo para el documento abierto, sin contraseña, y qué se hizo.
    Replace(Vec<u8>, String),
    Estimates([u64; LEVELS.len()]),
    Details(Ask, Details),
    Threats(Vec<Threat>),
    Comments(Vec<Comment>),
    Numbering(Report),
    /// Lo que está escrito a mano en una página.
    Text(String),
}

/// Vuelve a cifrar un archivo nuevo si el original estaba protegido.
pub fn sealed(data: Vec<u8>, lock: Option<&Lock>) -> Result<Vec<u8>, String> {
    match lock {
        Some(lock) => crypt::protect(&data, lock),
        None => Ok(data),
    }
}

/// Cumple el encargo.
///
/// # Errors
///
/// Si se cancela o el documento no lo permite.
pub fn run(tools: &Tools<'_>, copy: Copy, order: Order) -> Result<Outcome, String> {
    match order {
        Order::Estimate => compress::estimate(&copy.data, &|_, _| tools.is_active()).map(Outcome::Estimates),
        Order::Details(ask) => details::read(&copy.data).map(|d| Outcome::Details(ask, d)),
        Order::SetProperties(new) => details::set_properties(&copy.data, &new).map(replaced("Propiedades cambiadas")),
        Order::Hide(what) => details::clean(&copy.data, &what).map(replaced("Datos ocultos quitados")),
        Order::Attach(path) => details::attach(&copy.data, &path).map(replaced("Archivo adjuntado")),
        Order::Detach(at) => details::detach(&copy.data, at).map(replaced("Adjunto quitado")),
        Order::Extract { at, path } => details::extract(&copy.data, at, &path).map(|()| {
            // Sin botón para abrirlo: un adjunto puede ser cualquier cosa.
            Outcome::Finished(Finished { message: "Adjunto guardado".into(), path: PathBuf::new() })
        }),
        Order::Bookmark(change) => {
            dossier::change(&copy.data, &change).map(|(data, message)| Outcome::Replace(data, message))
        }
        Order::Headings(levels) => {
            headings::mark(tools, copy.data, levels).map(|(data, message)| Outcome::Replace(data, message))
        }
        Order::Numbering => numbering::check(tools, copy.data).map(Outcome::Numbering),
        Order::Link(change) => {
            let message = match (&change.target, change.replaces) {
                (None, _) => "Enlace quitado",
                (_, true) => "Enlace cambiado",
                _ => "Enlace creado",
            };
            links::change(&copy.data, &change).map(replaced(message))
        }
        Order::Field(change) => fields::change(tools, copy.data, change).map(|(d, m)| Outcome::Replace(d, m)),
        Order::Comments => {
            (tools.report)("Reuniendo los comentarios", 0, 0);
            comments::list(tools, copy.data).map(Outcome::Comments)
        }
        Order::Resize(how) => resize::resize(tools, copy.data, how),
        Order::SplitLot { marker, template, source, folder } => {
            let how = (marker, template.as_str(), source.as_str());
            lots::split(tools, copy.data, copy.lock.as_ref(), how, &folder).map(Outcome::Finished)
        }
        Order::Clean(clean) => cleanup::clean(tools, copy.data, clean),
        Order::Review => {
            (tools.report)("Revisando la seguridad", 0, 0);
            threats::scan(&copy.data).map(Outcome::Threats)
        }
        Order::Disarm => threats::remove(&copy.data).map(replaced("Contenido peligroso quitado")),
        Order::Read(page) => assistant::read_handwriting(tools, copy.data, Some(page))
            .map(|found| Outcome::Text(found.into_iter().map(|p| p.1).collect())),
        Order::Consult(_) => Err("El encargo no empezó.".into()),
        Order::Merge(_) if copy.is_signed => {
            Err("Un documento con firma digital no sirve de plantilla: al rellenarlo dejaría de ser válida.".into())
        }
        Order::Merge(merge) => merge::run(tools, &copy.data, copy.lock.as_ref(), &merge).map(Outcome::Finished),
        Order::Make(kind, output) => make(tools, copy, &kind, &output).map(Outcome::Finished),
    }
}

fn replaced(message: &'static str) -> impl FnOnce(Vec<u8>) -> Outcome {
    move |data| Outcome::Replace(data, message.to_owned())
}

fn make(tools: &Tools<'_>, copy: Copy, kind: &Make, output: &Path) -> Result<Finished, String> {
    let Copy { data, lock, is_signed, size } = copy;
    let (data, message) = match kind {
        Make::Compressed(level) => {
            let data = compress_with_report(tools, data, *level)?;
            let after = data.len() as u64;
            let message = if after < size {
                format!("De {} a {} ({} % menos)", megabytes(size), megabytes(after), saved(size, after))
            } else {
                "El archivo ya estaba optimizado; se guardó una copia".to_owned()
            };
            (data, message)
        }
        Make::Archive if is_signed => return Err(archive::SIGNED.into()),
        Make::Archive if lock.is_some() => {
            return Err("PDF/A no admite contraseña. Crea antes una copia con «Quitar contraseña».".into());
        }
        Make::Archive => (archive::convert(tools, data)?, "Copia PDF/A-2b guardada".to_owned()),
        Make::Audit(name) => {
            let items = audit::check(tools, data)?;
            write_file(output, audit::page(name, &items).as_bytes())?;
            let message = "Informe de accesibilidad guardado".to_owned();
            return Ok(Finished { message, path: output.to_owned() });
        }
        Make::Validation(name, raw) => {
            (tools.report)("Validando las firmas", 0, 0);
            write_file(output, signature::report(name, raw, &data).as_bytes())?;
            let message = "Informe de validación guardado".to_owned();
            return Ok(Finished { message, path: output.to_owned() });
        }
        Make::Comments => {
            let found = comments::list(tools, data)?;
            write_file(output, comments::csv(&found).as_bytes())?;
            let message = format!("Comentarios guardados: {}", found.len());
            return Ok(Finished { message, path: output.to_owned() });
        }
        Make::Translated(from, to, layout) => {
            const DONE: &str = "Traducción creada. Revísala antes de usarla";
            if *layout == TranslatedAs::Word {
                write_file(output, &translate::document(tools, data, from, to)?)?;
                return Ok(Finished { message: DONE.to_owned(), path: output.to_owned() });
            }
            let (data, has_rest) =
                relayout::document(tools, data, (from, to), *layout == TranslatedAs::Both, is_signed)?;
            let rest = "Traducción creada, con algún texto girado o agrupado sin traducir. Revísala antes de usarla";
            (data, if has_rest { rest } else { DONE }.to_owned())
        }
        Make::Handwriting => {
            let found = assistant::read_handwriting(tools, data, None)?;
            if found.is_empty() {
                // Sin archivo que abrir: no se creó ninguno.
                return Ok(Finished { message: EMPTY.to_owned(), path: PathBuf::new() });
            }
            // Con esta marca, los programas antiguos de Windows reconocen las tildes.
            let mut text = String::from("\u{FEFF}");
            for (page, content) in &found {
                let title = format!("Página {page}");
                text.push_str(&format!("{}\r\n\r\n{}\r\n\r\n", tr(&title), content.replace('\n', "\r\n")));
            }
            write_file(output, text.as_bytes())?;
            let message = "Transcripción guardada. Revísala antes de usarla".to_owned();
            return Ok(Finished { message, path: output.to_owned() });
        }
        Make::Signed(_) if lock.is_some() => {
            return Err(
                "Quita antes la contraseña con «Quitar contraseña»: cifrar el archivo rompería la firma.".into()
            );
        }
        Make::Signed(how) => {
            (tools.report)("Firmando", 0, 0);
            write_file(output, &sign::sign(&data, how).map_err(|e| e.to_string())?)?;
            let message =
                if is_signed { "Firma añadida; las anteriores se conservan" } else { "Copia firmada digitalmente" };
            return Ok(Finished { message: message.into(), path: output.to_owned() });
        }
        Make::PerSheet(count) => {
            let library = load(tools)?;
            let _turn = background_turn();
            let error = |e: crate::pdfium::PdfError| e.to_string();
            let doc = library.open_bytes(data, None).map_err(error)?;
            let sheets = doc.per_sheet(&library, *count).map_err(error)?;
            (sheets.to_bytes().map_err(error)?, format!("{} hojas creadas", sheets.page_count()))
        }
    };
    write_file(output, &sealed(data, lock.as_ref())?)?;
    Ok(Finished { message, path: output.to_owned() })
}

/// Comprime informando del avance.
pub fn compress_with_report(tools: &Tools<'_>, data: Vec<u8>, level: Level) -> Result<Vec<u8>, String> {
    compress::compress(data, level, &|done, total| {
        (tools.report)("Comprimiendo", done, total);
        tools.is_active()
    })
}

/// Porcentaje que se ahorra al pasar de `before` a `after`.
pub fn saved(before: u64, after: u64) -> u64 {
    100 - (after.min(before) * 100).div_ceil(before.max(1)).min(100)
}
