//! Formularios rellenables: crear y quitar campos, deducirlos de un formulario impreso y rellenarlos.

use std::collections::HashSet;

use lopdf::{Dictionary, Document as Pdf, Object, ObjectId, Stream, dictionary};

use crate::batch::{Held, Tools, load};
use crate::objects::{self, dict_entry, entry, follow, numbers};
use crate::pdfium::{Document, Family, PdfError, Rgb, TextStyle};
use crate::relayout::{Widths, wrapped};
use crate::text::{PageText, Rect, words};

const MULTILINE: i64 = 1 << 12;
const RADIO: i64 = 1 << 15;
const PUSH: i64 = 1 << 16;
const COMBO: i64 = 1 << 17;
/// Estado de una casilla marcada en los campos que se crean aquí.
const ON: &str = "Si";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Text {
        is_multiline: bool,
    },
    Check,
    /// Lista desplegable con estas opciones.
    List(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewField {
    pub page: usize,
    /// Zona de la página, de 0 a 1.
    pub area: Rect,
    /// Lo que pide. Si otro campo ya se llama así, se le añade un número.
    pub name: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Add(NewField),
    Remove {
        page: usize,
        at: (f32, f32),
    },
    /// Crear los campos que se deducen de las líneas y casillas impresas.
    Detect,
}

// Las zonas vienen del ratón: nunca son «no es un número».
impl Eq for NewField {}
impl Eq for Change {}

/// Aplica el cambio y dice qué se hizo.
///
/// # Errors
///
/// Si el documento está dañado, ahí no hay ningún campo o no se dedujo ninguno.
pub fn change(tools: &Tools<'_>, data: Vec<u8>, change: Change) -> Result<(Vec<u8>, String), String> {
    let (fields, is_guess) = match change {
        Change::Add(field) => (vec![field], false),
        Change::Remove { page, at } => {
            return remove(&data, page, at).map(|d| (d, "Campo quitado. Con Ctrl+Z vuelve".into()));
        }
        Change::Detect => (detect(tools, &data)?, true),
    };
    let mut pdf = objects::load(&data)?;
    let count = add(&mut pdf, &fields)?;
    let message = match (count, is_guess) {
        (0, true) => return Err("No se encontraron líneas ni casillas donde crear campos nuevos.".into()),
        (0, false) => return Err("Ahí ya hay un campo.".into()),
        (_, false) => "Campo creado. Elige la mano para rellenarlo".to_owned(),
        (n, true) => format!("Campos creados: {n}. Revísalos: un clic sobre uno con «Campo» lo quita"),
    };
    Ok((objects::save(&mut pdf)?, message))
}

// ---- Crear ----

/// Diccionario del formulario, que se crea si falta.
fn form_id(pdf: &mut Pdf) -> Result<ObjectId, String> {
    let error = |e: lopdf::Error| e.to_string();
    let root = pdf.trailer.get(b"Root").and_then(Object::as_reference).map_err(error)?;
    let found = pdf.get_dictionary(root).map_err(error)?.get(b"AcroForm").ok().cloned();
    let id = match found {
        Some(Object::Reference(id)) if pdf.get_dictionary(id).is_ok() => return Ok(id),
        Some(Object::Dictionary(form)) => pdf.add_object(form),
        _ => pdf.add_object(dictionary! { "Fields" => Vec::<Object>::new() }),
    };
    pdf.get_dictionary_mut(root).map_err(error)?.set("AcroForm", id);
    Ok(id)
}

fn helvetica(pdf: &mut Pdf) -> ObjectId {
    pdf.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    })
}

/// Añade los campos que no pisan a otro. Devuelve cuántos.
fn add(pdf: &mut Pdf, fields: &[NewField]) -> Result<usize, String> {
    let error = |e: lopdf::Error| e.to_string();
    let pages = objects::pages(pdf);
    let form = form_id(pdf)?;
    let font = helvetica(pdf);
    let own = pdf.get_dictionary(form).map_err(error)?;
    let mut list = entry(pdf, own, b"Fields").and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
    let mut resources = dict_entry(pdf, own, b"DR").cloned().unwrap_or_default();
    let mut fonts = dict_entry(pdf, &resources, b"Font").cloned().unwrap_or_default();
    if !fonts.has(b"Helv") {
        fonts.set("Helv", font);
    }
    resources.set("Font", fonts);
    let mut names: HashSet<String> = list
        .iter()
        .filter_map(|o| follow(pdf, o)?.as_dict().ok())
        .filter_map(|d| lopdf::decode_text_string(entry(pdf, d, b"T")?).ok())
        .collect();
    let mut count = 0;
    for field in fields {
        let page = *pages.get(field.page).ok_or("La página no existe.")?;
        let r = field.area;
        let area = [r.x0, r.y0, r.x1, r.y1].map(f64::from);
        let rect = objects::from_view(pdf, page, area).ok_or("Una página no tiene tamaño.")?;
        let dict = pdf.get_dictionary(page).map_err(error)?;
        let mut annots = entry(pdf, dict, b"Annots").and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
        let is_taken = |o: &Object| {
            let there = widget(pdf, o).map(|d| area_of(pdf, d));
            there.flatten().is_some_and(|b| overlap(rect, b))
        };
        if annots.iter().any(is_taken) {
            continue;
        }
        let name = free_name(&field.name, &mut names);
        let turns = objects::turns(pdf, page);
        let widget = build(pdf, field, &name, (page, rect, turns), font);
        let id = pdf.add_object(widget);
        annots.push(id.into());
        list.push(id.into());
        pdf.get_dictionary_mut(page).map_err(error)?.set("Annots", annots);
        count += 1;
    }
    let form = pdf.get_dictionary_mut(form).map_err(error)?;
    form.set("Fields", list);
    form.set("DR", resources);
    if !form.has(b"DA") {
        form.set("DA", Object::string_literal("/Helv 0 Tf 0 g"));
    }
    Ok(count)
}

/// El punto separa los grupos de campos: no puede ir en el nombre.
fn free_name(wanted: &str, taken: &mut HashSet<String>) -> String {
    let base = wanted.replace('.', " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let base = if base.is_empty() { "Campo".to_owned() } else { base };
    let names = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") });
    let name = names.into_iter().find(|n| !taken.contains(n)).expect("siempre queda un número libre");
    taken.insert(name.clone());
    name
}

fn build(
    pdf: &mut Pdf,
    field: &NewField,
    name: &str,
    (page, rect, turns): (ObjectId, [f64; 4], i64),
    font: ObjectId,
) -> Dictionary {
    let (w, h) = (rect[2] - rect[0], rect[3] - rect[1]);
    let mut widget = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "P" => page, "F" => 4,
        "Rect" => rect.map(Object::Real).to_vec(),
        "T" => lopdf::text_string(name),
        "TU" => lopdf::text_string(&field.name),
        "MK" => dictionary! {
            "R" => turns * 90,
            "BC" => vec![Object::Real(0.45), Object::Real(0.55), Object::Real(0.7)],
        },
        "BS" => dictionary! { "W" => Object::Real(0.5), "S" => "S" },
    };
    let inner = if turns % 2 == 1 { h } else { w };
    let tall = if turns % 2 == 1 { w } else { h };
    let is_multiline = matches!(field.kind, Kind::Text { is_multiline: true });
    let size = if is_multiline { 10.0 } else { (tall * 0.65).clamp(5.0, 11.0) };
    widget.set("DA", Object::string_literal(format!("/Helv {size:.1} Tf 0 g")));
    let empty = Look { size: (inner, tall), turns, frame: true };
    match &field.kind {
        Kind::Check => {
            let (on, off) =
                (pdf.add_object(empty.drawing(&cross(inner, tall), None)), pdf.add_object(empty.drawing("", None)));
            let states = dictionary! { ON => on, "Off" => off };
            widget.set("FT", "Btn");
            widget.set("V", "Off");
            widget.set("AS", "Off");
            widget.set("AP", dictionary! { "N" => states });
            if let Ok(mk) = widget.get_mut(b"MK").and_then(Object::as_dict_mut) {
                mk.set("CA", Object::string_literal("8"));
            }
            return widget;
        }
        Kind::Text { .. } => {
            widget.set("FT", "Tx");
            if is_multiline {
                widget.set("Ff", MULTILINE);
            }
        }
        Kind::List(options) => {
            widget.set("FT", "Ch");
            widget.set("Ff", COMBO);
            widget.set("Opt", options.iter().map(|o| lopdf::text_string(o)).collect::<Vec<_>>());
        }
    }
    let look = pdf.add_object(empty.drawing("", Some(font)));
    widget.set("AP", dictionary! { "N" => look });
    widget
}

fn cross(w: f64, h: f64) -> String {
    let (x, y) = (w * 0.22, h * 0.22);
    let thick = w.min(h) * 0.12;
    format!(
        "q {thick:.2} w 0 G {x:.2} {y:.2} m {:.2} {:.2} l {x:.2} {:.2} m {:.2} {y:.2} l S Q\n",
        w - x,
        h - y,
        h - y,
        w - x
    )
}

/// Cómo se dibuja un campo.
struct Look {
    /// Ancho y alto tal como se lee, aunque la página esté girada.
    size: (f64, f64),
    turns: i64,
    frame: bool,
}

impl Look {
    fn drawing(&self, content: &str, font: Option<ObjectId>) -> Stream {
        let (w, h) = self.size;
        let mut all = String::new();
        if self.frame {
            all.push_str(&format!("q 0.5 w 0.45 0.55 0.7 RG 0.25 0.25 {:.2} {:.2} re S Q\n", w - 0.5, h - 0.5));
        }
        all.push_str(content);
        let matrix: [f64; 6] = match self.turns {
            1 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
            2 => [-1.0, 0.0, 0.0, -1.0, w, h],
            3 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
            _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        let mut resources = Dictionary::new();
        if let Some(font) = font {
            resources.set("Font", dictionary! { "Helv" => font });
        }
        let real = |v: &[f64]| v.iter().map(|&v| Object::Real(v)).collect::<Vec<_>>();
        let dict = dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "BBox" => real(&[0.0, 0.0, w, h]),
            "Matrix" => real(&matrix), "Resources" => resources,
        };
        // Cada letra es un octeto de Windows occidental.
        Stream::new(dict, all.chars().map(|c| c as u8).collect())
    }
}

// ---- Quitar ----

fn widget<'d>(pdf: &'d Pdf, annot: &'d Object) -> Option<&'d Dictionary> {
    let dict = follow(pdf, annot)?.as_dict().ok()?;
    dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Widget").then_some(dict)
}

fn area_of(pdf: &Pdf, dict: &Dictionary) -> Option<[f64; 4]> {
    let [a, b, c, d] = <[f64; 4]>::try_from(numbers(pdf, entry(pdf, dict, b"Rect")?)).ok()?;
    Some([a.min(c), b.min(d), a.max(c), b.max(d)])
}

fn overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

fn remove(data: &[u8], page: usize, (x, y): (f32, f32)) -> Result<Vec<u8>, String> {
    let error = |e: lopdf::Error| e.to_string();
    let mut pdf = objects::load(data)?;
    let page = *objects::pages(&pdf).get(page).ok_or("La página no existe.")?;
    let (x, y) = (f64::from(x), f64::from(y));
    let [x, y, ..] = objects::from_view(&pdf, page, [x, y, x, y]).ok_or("Una página no tiene tamaño.")?;
    let dict = pdf.get_dictionary(page).map_err(error)?;
    let mut annots = entry(&pdf, dict, b"Annots").and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
    let is_here = |o: &Object| {
        let there = widget(&pdf, o).and_then(|d| area_of(&pdf, d));
        there.is_some_and(|r| r[0] <= x && x <= r[2] && r[1] <= y && y <= r[3])
    };
    let at = annots.iter().rposition(is_here).ok_or("Ahí no hay ningún campo. Arrastra para crear uno.")?;
    let gone = annots.remove(at);
    pdf.get_dictionary_mut(page).map_err(error)?.set("Annots", annots);
    if let Ok(id) = gone.as_reference() {
        unlist(&mut pdf, id);
    }
    objects::save(&mut pdf)
}

/// Quita un campo de su grupo o de la lista. Un grupo que se queda vacío también se va.
fn unlist(pdf: &mut Pdf, id: ObjectId) {
    let mut next = Some(id);
    // Cada vuelta sube un nivel: un documento dañado no puede hacer que no acabe.
    for _ in 0..64 {
        let Some(id) = next.take() else { return };
        let parent = pdf.get_dictionary(id).and_then(|d| d.get(b"Parent")).and_then(Object::as_reference).ok();
        let (holder, key): (_, &[u8]) = match parent {
            Some(parent) => (parent, b"Kids"),
            None => match form_id(pdf) {
                Ok(form) => (form, b"Fields"),
                Err(_) => return,
            },
        };
        let Ok(dict) = pdf.get_dictionary(holder) else { return };
        let mut list = entry(pdf, dict, key).and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
        list.retain(|o| o.as_reference().ok() != Some(id));
        if list.is_empty() && parent.is_some() {
            next = parent;
        }
        if let Ok(dict) = pdf.get_dictionary_mut(holder) {
            dict.set(key, list);
        }
    }
}

// ---- Deducir ----

/// Campos que pide un formulario impreso: líneas de guiones o puntos, casillas y líneas dibujadas tras un texto.
fn detect(tools: &Tools<'_>, data: &[u8]) -> Result<Vec<NewField>, String> {
    /// Más campos que esto no es un formulario.
    const MAX: usize = 2000;
    let error = |e: PdfError| e.to_string();
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data.to_vec(), None).map_err(error))?;
    let count = doc.with(|d| d.page_count());
    let mut out = Vec::new();
    for page in 0..count {
        tools.check()?;
        (tools.report)("Buscando dónde se rellena", page, count);
        let (text, shapes, size) = doc
            .with(|d: &mut Document| {
                let size = d.page_size(page).ok_or(PdfError::Page(page))?;
                Ok::<_, PdfError>((d.text(page)?, d.path_areas(page)?, size))
            })
            .map_err(error)?;
        out.extend(blanks(page, &text, &shapes, size));
        if out.len() > MAX {
            return Err("El documento tiene demasiadas líneas para ser un formulario.".into());
        }
    }
    Ok(out)
}

fn letter(text: &PageText, i: usize) -> char {
    text.chars.get(i).and_then(|c| char::from_u32(c.unit)).unwrap_or(' ')
}

fn same_row(a: &Rect, b: &Rect) -> bool {
    let middle = (a.y0 + a.y1) / 2.0;
    // El más bajo de los dos: con el más alto entrarían las filas vecinas.
    let reach = (b.y1 - b.y0).min(a.y1 - a.y0).max(0.006);
    (middle - (b.y0 + b.y1) / 2.0).abs() < reach
}

/// Lo escrito en la misma fila a un lado de una zona, sin pasar de un hueco ancho ni de otra línea para rellenar.
fn beside(text: &PageText, area: &Rect, is_after: bool) -> String {
    const GAP: f32 = 0.05;
    const LONGEST: usize = 60;
    let is_mark = |c: char| matches!(c, '_' | '☐' | '□' | '❑' | '❏' | '[' | ']');
    let gap = |r: &Rect, edge: &Rect| if is_after { r.x0 - edge.x1 } else { edge.x0 - r.x1 };
    let near = (0..text.chars.len())
        .filter(|&i| !text.chars[i].rect.is_empty() && !letter(text, i).is_whitespace() && !is_mark(letter(text, i)))
        .map(|i| (i, gap(&text.chars[i].rect, area)))
        .filter(|&(i, gap)| (-0.004..GAP).contains(&gap) && same_row(&text.chars[i].rect, area))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let Some((mut i, _)) = near else { return String::new() };
    // Desde la letra más cercana se sigue el orden del texto, que ya trae los espacios.
    let mut found = Vec::new();
    let mut last = text.chars[i].rect;
    loop {
        let (r, c) = (text.chars[i].rect, letter(text, i));
        let is_apart = !r.is_empty() && !c.is_whitespace() && (gap(&r, &last) > GAP || !same_row(&r, area));
        if is_mark(c) || matches!(c, '\r' | '\n') || is_apart || found.len() >= LONGEST {
            break;
        }
        found.push(c);
        if !r.is_empty() {
            last = r;
        }
        let next = if is_after { i.checked_add(1).filter(|&n| n < text.chars.len()) } else { i.checked_sub(1) };
        let Some(next) = next else { break };
        i = next;
    }
    if !is_after {
        found.reverse();
    }
    let found: String = found.into_iter().collect();
    let found = found.split_whitespace().collect::<Vec<_>>().join(" ");
    found.trim_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '.' | ',' | ';' | '(' | ')')).to_owned()
}

fn blanks(page: usize, text: &PageText, shapes: &[Rect], (w, h): (f64, f64)) -> Vec<NewField> {
    let (pt_x, pt_y) = (1.0 / w as f32, 1.0 / h as f32);
    let mut out: Vec<NewField> = Vec::new();
    let mut push = |area: Rect, kind: Kind| {
        let is_check = kind == Kind::Check;
        // El texto de una casilla suele ir detrás; el de una línea, delante.
        let name = Some(beside(text, &area, is_check)).filter(|n| !n.is_empty());
        let name = name.unwrap_or_else(|| beside(text, &area, !is_check));
        let clash = |f: &NewField| {
            f.area.x0 < area.x1 && area.x0 < f.area.x1 && f.area.y0 < area.y1 - pt_y && area.y0 < f.area.y1 - pt_y
        };
        if !out.iter().any(clash) {
            out.push(NewField { page, area, name, kind });
        }
    };
    let over = |x0: f32, x1: f32, base: f32| Rect { x0, y0: (base - 14.0 * pt_y).max(0.0), x1, y1: base };
    let mut i = 0;
    while i < text.chars.len() {
        let c = letter(text, i);
        let area = text.chars[i].rect;
        if matches!(c, '☐' | '□' | '❑' | '❏') && !area.is_empty() {
            push(area, Kind::Check);
        }
        if matches!(c, '[' | '(') {
            // «[ ]» y «(   )»: solo espacios dentro.
            let end = (i + 1..text.chars.len()).take(12).find(|&j| !letter(text, j).is_whitespace());
            let end = end.filter(|&j| j > i + 1 && letter(text, j) == if c == '[' { ']' } else { ')' });
            if let Some(b) = end.map(|j| text.chars[j].rect).filter(|b| same_row(b, &area) && b.x0 > area.x1) {
                push(Rect { x0: area.x1, y0: area.y0, x1: b.x0, y1: area.y1 }, Kind::Check);
            }
        }
        let is_line = |c: char| matches!(c, '_' | '.' | '…' | '·');
        if !is_line(c) || area.is_empty() {
            i += 1;
            continue;
        }
        let (mut end, mut all, mut marks) = (i, area, 0);
        for j in i..text.chars.len() {
            let (r, d) = (text.chars[j].rect, letter(text, j));
            if d == ' ' && r.x1 - r.x0 < 0.02 {
                continue;
            }
            if d != c || !same_row(&r, &area) || r.x0 - all.x1 > 0.02 {
                break;
            }
            (end, all) = (j, all.union(r));
            marks += if d == '…' { 3 } else { 1 };
        }
        let is_long = marks >= if c == '_' { 4 } else { 10 } && all.x1 - all.x0 > 18.0 * pt_x;
        // Los puntos de un índice llevan a un número de página.
        let is_index = c != '_' && {
            let after = beside(text, &all, true);
            !after.is_empty() && after.chars().all(|c| c.is_ascii_digit())
        };
        if is_long && !is_index {
            push(over(all.x0, all.x1, all.y1), Kind::Text { is_multiline: false });
        }
        i = end + 1;
    }
    let is_thin = |r: &&Rect| (r.y1 - r.y0) < 2.5 * pt_y;
    let holds_text = |zone: &Rect| {
        let inside =
            |c: &crate::text::TextChar| zone.contains((c.rect.x0 + c.rect.x1) / 2.0, (c.rect.y0 + c.rect.y1) / 2.0);
        text.chars.iter().any(|c| !c.rect.is_empty() && inside(c))
    };
    for r in shapes.iter().filter(is_thin).filter(|r| r.x1 - r.x0 > 40.0 * pt_x) {
        // Con una línea vertical que la toca es una tabla.
        let crosses = |v: &Rect| {
            v.y1 - v.y0 > 5.0 * pt_y
                && v.x0 < r.x1 + pt_x
                && v.x1 > r.x0 - pt_x
                && v.y0 < r.y1 + pt_y
                && v.y1 > r.y0 - pt_y
        };
        let zone = over(r.x0, r.x1, r.y1);
        let is_free = !shapes.iter().any(crosses) && !holds_text(&zone);
        if is_free && !beside(text, &zone, false).is_empty() {
            push(zone, Kind::Text { is_multiline: false });
        }
    }
    for r in shapes {
        let (rw, rh) = ((r.x1 - r.x0) / pt_x, (r.y1 - r.y0) / pt_y);
        let is_box = (6.0..=22.0).contains(&rw) && (6.0..=22.0).contains(&rh) && (0.75..1.34).contains(&(rw / rh));
        let has_name = || !beside(text, r, true).is_empty() || !beside(text, r, false).is_empty();
        if is_box && !holds_text(r) && has_name() {
            push(*r, Kind::Check);
        }
    }
    out
}

// ---- Rellenar ----

/// Campo de un documento que admite un dato.
#[derive(Debug, Clone)]
struct Blank {
    id: ObjectId,
    name: String,
    label: String,
    kind: Vec<u8>,
    flags: i64,
    font_size: f64,
    options: Vec<(String, String)>,
    /// Los sitios donde se dibuja.
    widgets: Vec<ObjectId>,
}

/// Igual aunque cambien tildes, mayúsculas o signos.
pub fn plain(name: &str) -> String {
    words(name).join(" ")
}

/// Nombres por los que se puede llamar a cada campo.
///
/// # Errors
///
/// Si el documento está dañado.
pub fn names(data: &[u8]) -> Result<Vec<String>, String> {
    let pdf = objects::load(data)?;
    Ok(collect(&pdf).into_iter().flat_map(|b| [b.name, b.label]).filter(|n| !n.is_empty()).collect())
}

fn collect(pdf: &Pdf) -> Vec<Blank> {
    let form = pdf.catalog().ok().and_then(|c| dict_entry(pdf, c, b"AcroForm"));
    let list = form.and_then(|f| entry(pdf, f, b"Fields")).and_then(|o| o.as_array().ok());
    let start = Blank {
        id: (0, 0),
        name: String::new(),
        label: String::new(),
        kind: Vec::new(),
        flags: 0,
        font_size: form.and_then(|f| size_in(pdf, f)).unwrap_or(0.0),
        options: Vec::new(),
        widgets: Vec::new(),
    };
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    for field in list.into_iter().flatten() {
        visit(pdf, field, &start, &mut seen, &mut out);
    }
    out
}

/// Tamaño de letra escrito en el aspecto de un campo: `/Helv 10 Tf 0 g`.
fn size_in(pdf: &Pdf, dict: &Dictionary) -> Option<f64> {
    let look = entry(pdf, dict, b"DA")?.as_str().ok()?;
    let look = String::from_utf8_lossy(look).into_owned();
    let parts: Vec<&str> = look.split_whitespace().collect();
    parts.iter().position(|p| *p == "Tf")?.checked_sub(1).and_then(|i| parts[i].parse().ok())
}

fn visit(pdf: &Pdf, object: &Object, parent: &Blank, seen: &mut HashSet<ObjectId>, out: &mut Vec<Blank>) {
    let Ok(id) = object.as_reference() else { return };
    let Ok(dict) = pdf.get_dictionary(id) else { return };
    if !seen.insert(id) {
        return;
    }
    let text = |key: &[u8]| {
        entry(pdf, dict, key).and_then(|o| lopdf::decode_text_string(o).ok()).unwrap_or_default().trim().to_owned()
    };
    let mut own = Blank { id, label: text(b"TU"), widgets: Vec::new(), ..parent.clone() };
    let part = text(b"T");
    if !part.is_empty() {
        own.name = if parent.name.is_empty() { part } else { format!("{}.{part}", parent.name) };
    }
    if let Some(kind) = entry(pdf, dict, b"FT").and_then(|o| o.as_name().ok()) {
        own.kind = kind.to_vec();
    }
    if let Some(flags) = entry(pdf, dict, b"Ff").and_then(|o| o.as_i64().ok()) {
        own.flags = flags;
    }
    own.font_size = size_in(pdf, dict).unwrap_or(own.font_size);
    if let Some(list) = entry(pdf, dict, b"Opt").and_then(|o| o.as_array().ok()) {
        let read = |o: &Object| follow(pdf, o).and_then(|o| lopdf::decode_text_string(o).ok()).unwrap_or_default();
        own.options = list
            .iter()
            .map(|o| match follow(pdf, o).and_then(|o| o.as_array().ok()).map(Vec::as_slice) {
                Some([key, name, ..]) => (read(key), read(name)),
                _ => (read(o), read(o)),
            })
            .collect();
    }
    let kids = entry(pdf, dict, b"Kids").and_then(|o| o.as_array().ok()).map(Vec::as_slice).unwrap_or_default();
    let is_named = |o: &Object| follow(pdf, o).and_then(|o| o.as_dict().ok()).is_some_and(|d| d.has(b"T"));
    if kids.iter().any(is_named) {
        kids.iter().for_each(|k| visit(pdf, k, &own, seen, out));
        return;
    }
    own.widgets = if kids.is_empty() { vec![id] } else { kids.iter().filter_map(|k| k.as_reference().ok()).collect() };
    if !own.name.is_empty() && own.flags & PUSH == 0 && matches!(&own.kind[..], b"Tx" | b"Btn" | b"Ch") {
        out.push(own);
    }
}

/// Pone cada dato en el campo que se llama igual. Devuelve el documento y cuántos campos se rellenaron.
///
/// # Errors
///
/// Si el documento está dañado o un dato no se puede escribir en su campo.
pub fn fill(data: &[u8], values: &[(String, String)]) -> Result<(Vec<u8>, usize), String> {
    let mut pdf = objects::load(data)?;
    let values: Vec<(String, &str)> = values.iter().map(|(n, v)| (plain(n), v.trim())).collect();
    let font = helvetica(&mut pdf);
    let mut count = 0;
    for blank in collect(&pdf) {
        let (name, label) = (plain(&blank.name), plain(&blank.label));
        let fits = |v: &&(String, &str)| !v.0.is_empty() && (v.0 == name || v.0 == label);
        let Some((_, value)) = values.iter().find(fits) else { continue };
        put(&mut pdf, &blank, value, font)?;
        count += 1;
    }
    Ok((objects::save(&mut pdf)?, count))
}

fn put(pdf: &mut Pdf, blank: &Blank, value: &str, font: ObjectId) -> Result<(), String> {
    let error = |e: lopdf::Error| e.to_string();
    if blank.kind == b"Btn" {
        return check(pdf, blank, value);
    }
    let mut shown = value.to_owned();
    let mut stored = value.to_owned();
    if blank.kind == b"Ch" {
        let wanted = plain(value);
        let found = blank.options.iter().find(|(key, name)| plain(name) == wanted || plain(key) == wanted);
        match found {
            Some((key, name)) => (stored, shown) = (key.clone(), name.clone()),
            None if value.is_empty() => {}
            None => return Err(format!("«{value}» no está entre las opciones de «{}»", blank.name)),
        }
    }
    if let Some(c) = shown.chars().find(|c| !c.is_whitespace() && western(*c).is_none()) {
        return Err(format!("El campo «{}» no admite la letra «{c}»", blank.name));
    }
    let field = pdf.get_dictionary_mut(blank.id).map_err(error)?;
    field.set("V", lopdf::text_string(&stored));
    // El índice de la opción anterior y el texto con formato mandarían sobre el dato nuevo.
    field.remove(b"I");
    field.remove(b"RV");
    for &id in &blank.widgets {
        let Ok(dict) = pdf.get_dictionary(id) else { continue };
        let Some(area) = area_of(pdf, dict) else { continue };
        let mk = dict_entry(pdf, dict, b"MK");
        let turns =
            mk.and_then(|m| entry(pdf, m, b"R")).and_then(|o| o.as_i64().ok()).unwrap_or(0).rem_euclid(360) / 90;
        let frame = mk.is_some_and(|m| m.has(b"BC"));
        let align = entry(pdf, dict, b"Q").and_then(|o| o.as_i64().ok()).unwrap_or(0);
        let (w, h) = (area[2] - area[0], area[3] - area[1]);
        let look = Look { size: if turns % 2 == 1 { (h, w) } else { (w, h) }, turns, frame };
        let content = writing(&shown, look.size, blank.font_size, blank.flags & MULTILINE != 0, align);
        let drawing = pdf.add_object(look.drawing(&content, Some(font)));
        pdf.get_dictionary_mut(id).map_err(error)?.set("AP", dictionary! { "N" => drawing });
    }
    Ok(())
}

/// Marca una casilla, o la opción de un grupo que se llama como el dato.
fn check(pdf: &mut Pdf, blank: &Blank, value: &str) -> Result<(), String> {
    let error = |e: lopdf::Error| e.to_string();
    let states = |pdf: &Pdf, id: ObjectId| -> Option<Vec<u8>> {
        let looks = dict_entry(pdf, pdf.get_dictionary(id).ok()?, b"AP")?;
        dict_entry(pdf, looks, b"N")?.iter().map(|(k, _)| k.clone()).find(|k| k != b"Off")
    };
    let all: Vec<(ObjectId, Option<Vec<u8>>)> = blank.widgets.iter().map(|&id| (id, states(pdf, id))).collect();
    let wanted = plain(value);
    let is_radio = blank.flags & RADIO != 0;
    let mut state = b"Off".to_vec();
    if is_radio && !wanted.is_empty() {
        let names = |i: usize, key: &[u8]| {
            let option = blank.options.get(i).map(|o| plain(&o.1));
            plain(&String::from_utf8_lossy(key)) == wanted || option.is_some_and(|o| o == wanted)
        };
        let found = all.iter().enumerate().find_map(|(i, (_, key))| key.clone().filter(|k| names(i, k)));
        state = found.ok_or_else(|| format!("«{value}» no está entre las opciones de «{}»", blank.name))?;
    } else if !is_radio {
        let own = all.iter().find_map(|a| a.1.clone()).unwrap_or_else(|| b"Yes".to_vec());
        let is_own = plain(&String::from_utf8_lossy(&own)) == wanted;
        if is_own || matches!(wanted.as_str(), "si" | "x" | "1" | "true" | "verdadero" | "yes" | "sim" | "oui" | "ja") {
            state = own;
        } else if !matches!(wanted.as_str(), "" | "no" | "0" | "false" | "falso" | "off" | "nao" | "non" | "nein") {
            return Err(format!("La casilla «{}» admite «sí» o «no», no «{value}»", blank.name));
        }
    }
    pdf.get_dictionary_mut(blank.id).map_err(error)?.set("V", Object::Name(state.clone()));
    for (id, key) in all {
        let shown = if key.as_ref() == Some(&state) { state.clone() } else { b"Off".to_vec() };
        if let Ok(dict) = pdf.get_dictionary_mut(id) {
            dict.set("AS", Object::Name(shown));
        }
    }
    Ok(())
}

/// Octeto de una letra en Windows occidental.
fn western(c: char) -> Option<u8> {
    const HIGH: &str = "€\0‚ƒ„…†‡ˆ‰Š‹Œ\0Ž\0\0‘’“”•–—˜™š›œ\0žŸ";
    let code = u32::from(c);
    match code {
        0x20..=0x7E | 0xA0..=0xFF => u8::try_from(code).ok(),
        _ if c == '\0' => None,
        _ => HIGH.chars().position(|h| h == c).and_then(|i| u8::try_from(0x80 + i).ok()),
    }
}

/// Instrucciones para escribir un dato dentro de su campo. Si no cabe, se reduce la letra.
fn writing(text: &str, (w, h): (f64, f64), size: f64, is_multiline: bool, align: i64) -> String {
    const SMALLEST: f64 = 4.0;
    const MARGIN: f64 = 2.0;
    let mut widths = Widths::default();
    let room = (w - 2.0 * MARGIN).max(1.0);
    let mut size = if size > 0.0 { size } else { (h * 0.65).clamp(SMALLEST, 12.0) };
    let (style, lines) = loop {
        let style =
            TextStyle { family: Family::Sans, bold: false, italic: false, size: size as f32, color: Rgb(0, 0, 0) };
        let lines: Vec<String> = if is_multiline {
            text.lines().flat_map(|l| wrapped(l, room, &style, &mut widths)).collect()
        } else {
            vec![text.split_whitespace().collect::<Vec<_>>().join(" ")]
        };
        let widest = lines.iter().map(|l| widths.measure(&style, l)).fold(0.0, f64::max);
        let is_fine = widest <= room && (!is_multiline || lines.len() as f64 * size * 1.15 <= h);
        if is_fine || size <= SMALLEST {
            break (style, lines);
        }
        size = (size * 0.93).max(SMALLEST);
    };
    let first = if is_multiline { h - MARGIN - size * 0.8 } else { (h - size) / 2.0 + size * 0.22 };
    let mut out = format!("/Tx BMC q 1 1 {:.2} {:.2} re W n BT /Helv {size:.2} Tf 0 g\n", w - 2.0, h - 2.0);
    for (n, line) in lines.iter().enumerate() {
        let slack = (room - widths.measure(&style, line)).max(0.0);
        let x = MARGIN + slack * align.clamp(0, 2) as f64 / 2.0;
        let code: String = line.chars().filter_map(western).map(|b| format!("{b:02X}")).collect();
        out.push_str(&format!("1 0 0 1 {x:.2} {:.2} Tm <{code}> Tj\n", first - n as f64 * size * 1.15));
    }
    out.push_str("ET Q EMC\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium::{Edit, Library, Purpose, TEST_LOCK, test_dll};
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    fn with_tools<R>(work: impl FnOnce(&Tools<'_>, &Library) -> R) -> R {
        let _guard = TEST_LOCK.lock();
        let (dll, cancel) = (test_dll(), AtomicBool::new(false));
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let library = load(&tools).expect("PDFium carga");
        work(&tools, &library)
    }

    fn printed(library: &Library, lines: &[(f32, f32, &str)]) -> Vec<u8> {
        let doc = library.create().expect("se crea");
        doc.new_page(0, (595.0, 842.0)).expect("se crea");
        for &(x, y, text) in lines {
            doc.print_line(0, (x, y), 11.0, text).expect("se escribe");
        }
        doc.to_bytes().expect("se guarda")
    }

    fn area(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect { x0, y0, x1, y1 }
    }

    #[test]
    fn creates_fills_and_removes() {
        with_tools(|tools, library| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            let mut data = std::fs::read(root.join("tests/fixtures/basico.pdf")).expect("se lee");
            let new = [
                (1, area(0.2, 0.3, 0.6, 0.35), "Apellidos y nombres", Kind::Text { is_multiline: false }),
                (1, area(0.2, 0.4, 0.23, 0.44), "Asegurado", Kind::Check),
                (0, area(0.5, 0.05, 0.8, 0.08), "Sede", Kind::List(vec!["Trujillo".into(), "Chepén".into()])),
            ];
            for (page, area, name, kind) in new {
                let field = NewField { page, area, name: name.into(), kind };
                data = change(tools, data, Change::Add(field)).expect("se crea").0;
            }
            let again = NewField { page: 1, area: area(0.3, 0.3, 0.7, 0.35), name: "x".into(), kind: Kind::Check };
            assert!(change(tools, data.clone(), Change::Add(again)).is_err(), "no se pisa otro campo");
            let doc = library.open_bytes(data.clone(), None).expect("se abre");
            assert!(doc.form_click(1, (0.4, 0.325)).expect("se consulta"), "el lector lo reconoce como campo");
            drop(doc);

            let value = |a: &str, b: &str| (a.to_owned(), b.to_owned());
            let values = [
                value("APELLIDOS Y NOMBRES", "Núñez Ávila, José"),
                value("asegurado", "Sí"),
                value("Sede", "chepen"),
                value("Nombre", "Ana"),
                value("Otra", "nada"),
            ];
            let (filled, count) = fill(&data, &values).expect("se rellena");
            assert_eq!(count, 4);
            let doc = library.open_bytes(filled, None).expect("se abre");
            let dark = |d: &Document| {
                let r = d.region_at(1, 72.0).expect("existe");
                let (w, h) = (r.w as usize, r.h as usize);
                let pixels = d.render(r, Purpose::Print).expect("se dibuja");
                let zone = |x0: f32, y0: f32, x1: f32, y1: f32| {
                    let inside = |i: &usize| {
                        let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                        x > x0 && x < x1 && y > y0 && y < y1
                    };
                    (0..pixels.len()).filter(inside).filter(|&i| pixels[i] & 0xFF < 100).count()
                };
                (zone(0.205, 0.31, 0.4, 0.345), zone(0.205, 0.41, 0.225, 0.435))
            };
            let seen = dark(&doc);
            assert!(seen.0 > 20 && seen.1 > 3, "el dato y la marca se ven: {seen:?}");
            doc.apply(&Edit::Flatten).expect("se fija");
            let doc = library.open_bytes(doc.to_bytes().expect("se guarda"), None).expect("se abre");
            // En la página girada también debe leerse derecho.
            let text = doc.text(1).expect("texto");
            let hit = text.find("Núñez Ávila, José")[0];
            let r = text.rects(hit.0, hit.1)[0];
            assert!(r.x1 - r.x0 > (r.y1 - r.y0) * 3.0 && area(0.2, 0.3, 0.6, 0.35).contains(r.x0, r.y0), "{r:?}");
            assert!(!doc.text(0).expect("texto").find("Chepén").is_empty());

            assert!(fill(&data, &[value("Sede", "Lima")]).is_err());
            assert!(fill(&data, &[value("Asegurado", "quizá")]).is_err());
            let names = |d: &[u8]| names(d).expect("se leen").len();
            let (less, _) =
                change(tools, data.clone(), Change::Remove { page: 1, at: (0.4, 0.325) }).expect("se quita");
            assert_eq!(names(&less) + 2, names(&data));
            assert!(change(tools, less, Change::Remove { page: 1, at: (0.4, 0.325) }).is_err());
        });
    }

    #[test]
    fn finds_what_a_printed_form_asks() {
        with_tools(|tools, library| {
            let data = printed(
                library,
                &[
                    (0.1, 0.1, "Apellidos: ____________________ DNI: __________"),
                    (0.1, 0.15, "Dirección ........................................"),
                    (0.1, 0.2, "[  ] Primera vez"),
                    (0.1, 0.25, "Capítulo 1 .............................. 12"),
                    (0.1, 0.3, "Esto es una frase normal (sin nada que rellenar)..."),
                ],
            );
            let found = detect(tools, &data).expect("se revisa");
            let seen: Vec<(&str, bool)> = found.iter().map(|f| (f.name.as_str(), f.kind == Kind::Check)).collect();
            assert_eq!(seen, [("Apellidos", false), ("DNI", false), ("Dirección", false), ("Primera vez", true)]);
            let (made, message) = change(tools, data, Change::Detect).expect("se crean");
            assert!(message.starts_with("Campos creados: 4"), "{message}");
            assert!(change(tools, made, Change::Detect).is_err(), "no los repite");
            let none = printed(library, &[(0.1, 0.1, "Un texto cualquiera.")]);
            assert!(change(tools, none, Change::Detect).is_err());
        });
    }

    #[test]
    fn letters_of_western_windows() {
        assert_eq!(
            [western('A'), western('ñ'), western('€'), western('–')],
            [Some(65), Some(0xF1), Some(0x80), Some(0x96)]
        );
        assert_eq!([western('ж'), western('\0')], [None, None]);
    }
}
