//! Escritura de Word, Excel y PowerPoint, y conversión de Office a PDF con el Office instalado.

use std::fmt::Write as _;
use std::io::{Cursor, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use rust_xlsxwriter::{Format, Workbook};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::fonts::family_name;
use crate::pdfium::{Image, Rgb, TextSpan};
use crate::tables::{self, Block};
use crate::text::Rect;

/// Unidades de Office por punto tipográfico.
const EMU: f64 = 12_700.0;
/// Extensiones que se convierten con Office.
pub const OFFICE_EXTENSIONS: [&str; 10] = ["doc", "docx", "rtf", "odt", "xls", "xlsx", "csv", "ppt", "pptx", "pps"];

/// Comprime las imágenes de una página para exportarla.
pub fn encode_images(images: Vec<(Rect, Image)>) -> Vec<(Rect, Vec<u8>, &'static str)> {
    images.into_iter().filter_map(|(r, i)| encode(&i).map(|(data, kind)| (r, data, kind))).collect()
}

/// Contenido de una página para exportar.
pub struct PageContent {
    /// Tamaño en puntos.
    pub size: (f64, f64),
    pub spans: Vec<TextSpan>,
    /// Imágenes ya comprimidas, con su extensión: sin comprimir, un escaneo largo agota la memoria.
    pub images: Vec<(Rect, Vec<u8>, &'static str)>,
}

/// Página de una presentación: fondo sin texto y los textos aparte.
pub struct Slide {
    pub size: (f64, f64),
    pub background: Vec<u8>,
    pub spans: Vec<TextSpan>,
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // XML no admite los demás caracteres de control.
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

fn hex(c: Rgb) -> String {
    format!("{:02X}{:02X}{:02X}", c.0, c.1, c.2)
}

fn font_name(font: &str) -> String {
    let name = family_name(font);
    if name.is_empty() || name == "Helvetica" { "Arial".into() } else { escape(&name) }
}

struct Package(ZipWriter<Cursor<Vec<u8>>>);

impl Package {
    fn new() -> Self {
        Self(ZipWriter::new(Cursor::new(Vec::new())))
    }

    fn add(&mut self, name: &str, data: &[u8]) -> Result<(), String> {
        self.0.start_file(name, SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        self.0.write_all(data).map_err(|e| e.to_string())
    }

    fn xml(&mut self, name: &str, body: &str) -> Result<(), String> {
        self.add(name, format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{body}"#).as_bytes())
    }

    fn finish(self) -> Result<Vec<u8>, String> {
        self.0.finish().map(Cursor::into_inner).map_err(|e| e.to_string())
    }
}

/// Codifica una imagen; conserva el PNG solo si hay transparencia.
pub fn encode(image: &Image) -> Option<(Vec<u8>, &'static str)> {
    let (data, w, h) = match image {
        Image::Jpeg { data, .. } => return Some((data.clone(), "jpeg")),
        Image::Pixels { data, width, height } => (data, *width, *height),
    };
    let mut out = Cursor::new(Vec::new());
    if data.as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
        let rgba: Vec<u8> = data.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        let image = image::RgbaImage::from_raw(w, h, rgba)?;
        image.write_to(&mut out, image::ImageFormat::Png).ok()?;
        return Some((out.into_inner(), "png"));
    }
    let rgb: Vec<u8> = data.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
    let image = image::RgbImage::from_raw(w, h, rgb)?;
    image.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)).ok()?;
    Some((out.into_inner(), "jpeg"))
}

fn run(span: &TextSpan) -> String {
    let s = &span.style;
    format!(
        r#"<w:r><w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:cs="{f}"/>{b}{i}<w:color w:val="{c}"/><w:sz w:val="{z}"/></w:rPr><w:t xml:space="preserve">{t}</w:t></w:r>"#,
        f = font_name(&span.font),
        b = if s.bold { "<w:b/>" } else { "" },
        i = if s.italic { "<w:i/>" } else { "" },
        c = hex(s.color),
        z = (s.size * 2.0).round().clamp(2.0, 400.0) as u32,
        t = escape(&span.text).replace('\t', r#"</w:t><w:tab/><w:t xml:space="preserve">"#),
    )
}

/// Documento de Word con párrafos, tablas e imágenes editables.
///
/// `change` puede cambiar los párrafos y tablas de cada página, por ejemplo para traducirlos.
pub fn docx(
    pages: &[PageContent],
    change: &mut dyn FnMut(Vec<Block>) -> Result<Vec<Block>, String>,
) -> Result<Vec<u8>, String> {
    /// Unidades de Word por punto.
    const TWIPS: f64 = 20.0;
    /// Margen superior e inferior: pequeño, para que cada página del PDF quepa en una de Word.
    const EDGE: f64 = 28.0;
    let mut package = Package::new();
    let (mut body, mut relations, mut pictures) = (String::new(), String::new(), 0);
    for (n, page) in pages.iter().enumerate() {
        let (w, h) = page.size;
        let all = page.spans.iter().map(|s| s.rect).reduce(Rect::union).unwrap_or(Rect {
            x0: 0.1,
            y0: 0.0,
            x1: 0.9,
            y1: 1.0,
        });
        let left = f64::from(all.x0).clamp(0.02, 0.4) * w;
        let right = (1.0 - f64::from(all.x1)).clamp(0.02, 0.4) * w;
        let usable = w - left - right;
        enum Item<'a> {
            Text(Block),
            Picture(Rect, &'a [u8], &'static str),
        }
        let mut items: Vec<(f32, Item<'_>)> =
            change(tables::blocks(page.spans.clone()))?.into_iter().map(|b| (b.top(), Item::Text(b))).collect();
        items.extend(page.images.iter().map(|(r, data, kind)| (r.y0, Item::Picture(*r, data, kind))));
        items.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut y = EDGE;
        for (_, item) in &items {
            match item {
                Item::Text(Block::Paragraph { spans, rect, lines, centers, tabs }) => {
                    let (x0, x1) = (f64::from(rect.x0) * w, f64::from(rect.x1) * w);
                    let size = spans.iter().map(|s| f64::from(s.style.size)).fold(1.0, f64::max);
                    let (first, last) = (f64::from(centers.0) * h, f64::from(centers.1) * h);
                    // Interlineado exacto del original, para que cada página ocupe lo mismo.
                    let pitch = if *lines > 1 { (last - first) / (*lines - 1) as f64 } else { size * 1.2 };
                    let before = (first - pitch / 2.0 - y).max(0.0);
                    y = y.max(first - pitch / 2.0) + pitch * *lines as f64;
                    let centered = ((x0 - left) - (w - right - x1)).abs() < 6.0 && tabs.is_empty() && x0 - left > 20.0;
                    let layout = if centered {
                        r#"<w:jc w:val="center"/>"#.to_owned()
                    } else {
                        format!(r#"<w:ind w:left="{}"/>"#, ((x0 - left).max(0.0) * TWIPS) as u32)
                    };
                    let runs: String = spans.iter().map(run).collect();
                    let (before, pitch) = ((before * TWIPS) as u32, (pitch * TWIPS).max(20.0) as u32);
                    let mut stops = String::new();
                    for x in tabs {
                        let _ = write!(
                            stops,
                            r#"<w:tab w:val="left" w:pos="{}"/>"#,
                            ((f64::from(*x) * w - left) * TWIPS) as i32
                        );
                    }
                    if !stops.is_empty() {
                        stops = format!("<w:tabs>{stops}</w:tabs>");
                    }
                    let _ = write!(
                        body,
                        r#"<w:p><w:pPr>{stops}<w:spacing w:before="{before}" w:after="0" w:line="{pitch}" w:lineRule="exact"/>{layout}</w:pPr>{runs}</w:p>"#
                    );
                }
                Item::Text(Block::Table { cells, rect }) => {
                    y = f64::from(rect.y1) * h;
                    let columns = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
                    let width = (usable * TWIPS) as usize / columns;
                    body.push_str(r#"<w:tbl><w:tblPr><w:tblW w:w="5000" w:type="pct"/><w:tblBorders>"#);
                    for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
                        let _ = write!(body, r#"<w:{side} w:val="single" w:sz="4" w:color="A6A6A6"/>"#);
                    }
                    body.push_str("</w:tblBorders></w:tblPr><w:tblGrid>");
                    for _ in 0..columns {
                        let _ = write!(body, r#"<w:gridCol w:w="{width}"/>"#);
                    }
                    body.push_str("</w:tblGrid>");
                    for row in cells {
                        body.push_str("<w:tr>");
                        for i in 0..columns {
                            let text = escape(row.get(i).map_or("", String::as_str));
                            let _ = write!(
                                body,
                                r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:spacing w:after="0"/></w:pPr><w:r><w:rPr><w:sz w:val="18"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r></w:p></w:tc>"#
                            );
                        }
                        body.push_str("</w:tr>");
                    }
                    // Word exige un párrafo después de cada tabla.
                    body.push_str("</w:tbl><w:p/>");
                }
                Item::Picture(rect, data, extension) => {
                    y = f64::from(rect.y1) * h;
                    pictures += 1;
                    let id = pictures;
                    package.add(&format!("word/media/image{id}.{extension}"), data)?;
                    let _ = write!(
                        relations,
                        r#"<Relationship Id="rId{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image{id}.{extension}"/>"#
                    );
                    let (iw, ih) = (f64::from(rect.x1 - rect.x0) * w, f64::from(rect.y1 - rect.y0) * h);
                    // Una página escaneada ocupa toda la hoja: se reduce para que quepa en los márgenes.
                    let scale = (usable / iw).min((h - 2.0 * EDGE - 20.0) / ih).min(1.0);
                    let (cx, cy) = ((iw * scale * EMU) as u64, (ih * scale * EMU) as u64);
                    let indent =
                        ((f64::from(rect.x0) * w - left).clamp(0.0, (usable - iw * scale).max(0.0)) * TWIPS) as u32;
                    let _ = write!(
                        body,
                        r#"<w:p><w:pPr><w:spacing w:after="0"/><w:ind w:left="{indent}"/></w:pPr><w:r><w:drawing><wp:inline><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{id}" name="Imagen {id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Imagen {id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId{id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
                    );
                }
            }
        }
        let orientation = if w > h { r#" w:orient="landscape""# } else { "" };
        let edge = (EDGE * TWIPS) as u32;
        let section = format!(
            r#"<w:sectPr><w:pgSz w:w="{}" w:h="{}"{orientation}/><w:pgMar w:top="{edge}" w:right="{}" w:bottom="{edge}" w:left="{}" w:header="0" w:footer="0" w:gutter="0"/></w:sectPr>"#,
            (w * TWIPS) as u32,
            (h * TWIPS) as u32,
            (right * TWIPS) as u32,
            (left * TWIPS) as u32,
        );
        // Cada página es una sección; la última va suelta al final del cuerpo.
        if n + 1 < pages.len() {
            let _ = write!(body, "<w:p><w:pPr>{section}</w:pPr></w:p>");
        } else {
            body.push_str(&section);
        }
    }
    package.xml("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="jpeg" ContentType="image/jpeg"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#)?;
    package.xml("_rels/.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#)?;
    package.xml("word/_rels/document.xml.rels", &format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relations}</Relationships>"#))?;
    package.xml("word/document.xml", &format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>{body}</w:body></w:document>"#))?;
    package.finish()
}

/// Libro de Excel con una hoja por página.
pub fn xlsx(pages: Vec<Vec<TextSpan>>) -> Result<Vec<u8>, String> {
    let mut book = Workbook::new();
    let wrap = Format::new().set_text_wrap();
    for (n, spans) in pages.into_iter().enumerate() {
        let sheet = book.add_worksheet();
        sheet.set_name(format!("Página {}", n + 1)).map_err(|e| e.to_string())?;
        let mut widths: Vec<usize> = Vec::new();
        for (r, row) in tables::sheet(spans).into_iter().enumerate() {
            for (c, text) in row.into_iter().enumerate().filter(|(_, t)| !t.is_empty()) {
                let (Ok(r), Ok(c16)) = (u32::try_from(r), u16::try_from(c)) else { continue };
                widths.resize(widths.len().max(c + 1), 8);
                widths[c] = widths[c].max(text.chars().count().min(50));
                match tables::number(&text) {
                    Some(value) => sheet.write_number(r, c16, value),
                    None if text.chars().count() > 50 => sheet.write_string_with_format(r, c16, &text, &wrap),
                    None => sheet.write_string(r, c16, &text),
                }
                .map_err(|e| e.to_string())?;
            }
        }
        for (c, width) in widths.into_iter().enumerate() {
            if let Ok(c) = u16::try_from(c) {
                sheet.set_column_width(c, width as f64 + 2.0).map_err(|e| e.to_string())?;
            }
        }
    }
    book.save_to_buffer().map_err(|e| e.to_string())
}

/// Presentación con el fondo de cada página como imagen y el texto editable encima.
pub fn pptx(slides: &[Slide]) -> Result<Vec<u8>, String> {
    const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#;
    let relations = |items: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{items}</Relationships>"#
        )
    };
    let relation = |id: &str, kind: &str, target: &str| {
        format!(r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"/>"#)
    };
    let (width, height) = slides.first().map_or((960.0, 540.0), |s| s.size);
    let mut package = Package::new();
    let (mut types, mut list, mut links) = (String::new(), String::new(), String::new());
    for (n, slide) in slides.iter().enumerate() {
        let n = n + 1;
        // Todas las diapositivas comparten tamaño: las distintas se ajustan y se centran.
        let scale = (width / slide.size.0).min(height / slide.size.1);
        let (w, h) = (slide.size.0 * scale, slide.size.1 * scale);
        let (dx, dy) = ((width - w) / 2.0, (height - h) / 2.0);
        let emu = |v: f64| (v * EMU) as i64;
        let mut shapes = format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="2" name="Fondo"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#,
            emu(dx),
            emu(dy),
            emu(w),
            emu(h)
        );
        for (i, s) in slide.spans.iter().enumerate() {
            let (id, size) = (i + 3, f64::from(s.style.size) * scale);
            // La caja mide lo que el texto más un margen, porque la fuente puede variar un poco.
            let middle = f64::from(s.rect.y0 + s.rect.y1) / 2.0 * h + dy;
            let _ = write!(
                shapes,
                r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Texto {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="none" lIns="0" tIns="0" rIns="0" bIns="0" anchor="ctr"/><a:p><a:r><a:rPr lang="es-PE" sz="{sz}" b="{b}" i="{it}"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill><a:latin typeface="{font}"/></a:rPr><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#,
                x = emu(f64::from(s.rect.x0) * w + dx),
                y = emu(middle - size * 0.65),
                cx = emu(f64::from(s.rect.x1 - s.rect.x0) * w * 1.03),
                cy = emu(size * 1.3),
                sz = ((size * 100.0) as u32).clamp(100, 400_000),
                b = u8::from(s.style.bold),
                it = u8::from(s.style.italic),
                color = hex(s.style.color),
                font = font_name(&s.font),
                text = escape(s.text.trim_end()),
            );
        }
        package.add(&format!("ppt/media/image{n}.jpeg"), &slide.background)?;
        package.xml(
            &format!("ppt/slides/slide{n}.xml"),
            &format!(r#"<p:sld {NS}><p:cSld><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld></p:sld>"#),
        )?;
        package.xml(
            &format!("ppt/slides/_rels/slide{n}.xml.rels"),
            &relations(
                &(relation("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")
                    + &relation("rId2", "image", &format!("../media/image{n}.jpeg"))),
            ),
        )?;
        let _ = write!(
            types,
            r#"<Override PartName="/ppt/slides/slide{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#
        );
        let _ = write!(list, r#"<p:sldId id="{}" r:id="rId{}"/>"#, 255 + n, n + 1);
        links.push_str(&relation(&format!("rId{}", n + 1), "slide", &format!("slides/slide{n}.xml")));
    }
    package.xml("[Content_Types].xml", &format!(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="jpeg" ContentType="image/jpeg"/><Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/><Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/><Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>{types}</Types>"#))?;
    package.xml("_rels/.rels", &relations(&relation("rId1", "officeDocument", "ppt/presentation.xml")))?;
    package.xml(
        "ppt/_rels/presentation.xml.rels",
        &relations(&(relation("rId1", "slideMaster", "slideMasters/slideMaster1.xml") + &links)),
    )?;
    package.xml("ppt/presentation.xml", &format!(r#"<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{list}</p:sldIdLst><p:sldSz cx="{}" cy="{}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#, (width * EMU) as i64, (height * EMU) as i64))?;
    package.xml("ppt/slideMasters/slideMaster1.xml", &format!(r#"<p:sldMaster {NS}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#))?;
    package.xml(
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        &relations(
            &(relation("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")
                + &relation("rId2", "theme", "../theme/theme1.xml")),
        ),
    )?;
    package.xml("ppt/slideLayouts/slideLayout1.xml", &format!(r#"<p:sldLayout {NS} type="blank"><p:cSld name="En blanco"><p:spTree>{GROUP}</p:spTree></p:cSld></p:sldLayout>"#))?;
    package.xml(
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        &relations(&relation("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")),
    )?;
    let colors: String = [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "1F2937"),
        ("lt2", "EEF1F5"),
        ("accent1", "2563EB"),
        ("accent2", "7C3AED"),
        ("accent3", "15803D"),
        ("accent4", "B45309"),
        ("accent5", "DC2626"),
        ("accent6", "0E7490"),
        ("hlink", "2563EB"),
        ("folHlink", "7C3AED"),
    ]
    .iter()
    .map(|(name, c)| format!(r#"<a:{name}><a:srgbClr val="{c}"/></a:{name}>"#))
    .collect();
    let font = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>"#;
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let line = format!("<a:ln>{fill}</a:ln>");
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    package.xml("ppt/theme/theme1.xml", &format!(r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="RustPDF"><a:themeElements><a:clrScheme name="RustPDF">{colors}</a:clrScheme><a:fontScheme name="RustPDF"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name="RustPDF"><a:fillStyleLst>{fill}{fill}{fill}</a:fillStyleLst><a:lnStyleLst>{line}{line}{line}</a:lnStyleLst><a:effectStyleLst>{effect}{effect}{effect}</a:effectStyleLst><a:bgFillStyleLst>{fill}{fill}{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#))?;
    package.finish()
}

/// Convierte un archivo de Office a PDF con el Office instalado, sin mostrar ventanas.
pub fn to_pdf(input: &Path, output: &Path) -> Result<(), String> {
    const SCRIPT: &str = r"
$ErrorActionPreference='Stop'
$in=$env:RUSTPDF_IN; $out=$env:RUSTPDF_OUT
$kind=[IO.Path]::GetExtension($in).ToLower()
$start=Get-Date
# Anota el proceso de Office que se acaba de crear, por si hay que cerrarlo al agotarse el plazo.
function Note($name) {
  $p=@(Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -ge $start })
  if ($p.Count -eq 1) { [IO.File]::WriteAllText($out+'.pid',[string]$p[0].Id) }
}
$missing=[Type]::Missing
try {
  if ($kind -in '.xls','.xlsx','.csv') {
    $app=New-Object -ComObject Excel.Application; Note 'EXCEL'
    try {
      $app.Visible=$false; $app.DisplayAlerts=$false; $app.AutomationSecurity=3
      # La clave ficticia hace que un archivo protegido falle en vez de preguntar sin que nadie lo vea.
      $d=$app.Workbooks.Open($in,0,$true,$missing,'-'); $d.ExportAsFixedFormat(0,$out); $d.Close($false)
    } finally { $app.Quit() }
  } elseif ($kind -in '.ppt','.pptx','.pps') {
    # PowerPoint comparte un solo proceso: no se cierra si el usuario ya lo tenia abierto.
    $running=@(Get-Process POWERPNT -ErrorAction SilentlyContinue).Count -gt 0
    $app=New-Object -ComObject PowerPoint.Application; if (-not $running) { Note 'POWERPNT' }
    try {
      $app.AutomationSecurity=3
      $d=$app.Presentations.Open($in,-1,0,0); $d.SaveAs($out,32); $d.Close()
    } finally { if (-not $running) { $app.Quit() } }
  } else {
    $app=New-Object -ComObject Word.Application; Note 'WINWORD'
    try {
      $app.Visible=$false; $app.DisplayAlerts=0; $app.AutomationSecurity=3
      $d=$app.Documents.Open($in,$false,$true,$false,'-'); $d.ExportAsFixedFormat($out,17); $d.Close(0)
    } finally { $app.Quit() }
  }
} catch [Runtime.InteropServices.COMException] {
  if ($_.Exception.HResult -eq -2147221164) { exit 3 } else { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }
} catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }
";
    let result = Command::new(powershell())
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand"])
        .arg(encoded_script(SCRIPT))
        // Las rutas van por variables de entorno para que ningún nombre se interprete como código.
        .env("RUSTPDF_IN", input)
        .env("RUSTPDF_OUT", output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mark = PathBuf::from(format!("{}.pid", output.display()));
    let code = wait(result, &mark);
    // El archivo solo existe si Office llegó a arrancar.
    let _ = fs::remove_file(&mark);
    match code? {
        Some(0) if output.exists() => Ok(()),
        Some(3) => Err("Esta conversión necesita Microsoft Office, y no está instalado en este equipo.".into()),
        _ => Err("Office no pudo convertir el archivo. Comprueba que se abra bien y que no tenga contraseña.".into()),
    }
}

/// Espera a la conversión. Al agotarse el plazo cierra solo los procesos que ella creó.
fn wait(mut child: std::process::Child, mark: &Path) -> Result<Option<i32>, String> {
    const LIMIT: Duration = Duration::from_secs(300);
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(status.code());
        }
        if start.elapsed() > LIMIT {
            let office = fs::read_to_string(mark).ok().and_then(|s| s.trim().parse::<u32>().ok());
            for id in office.into_iter().chain([child.id()]) {
                let _ = Command::new(system32("taskkill.exe"))
                    .args(["/F", "/PID", &id.to_string()])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
            let _ = child.wait();
            return Err("Office no respondió en 5 minutos y se canceló la conversión.".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Programa de Windows por su ruta completa.
fn system32(name: &str) -> PathBuf {
    let root = env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

/// PowerShell de Windows por su ruta completa, para no ejecutar otro con el mismo nombre.
pub fn powershell() -> PathBuf {
    system32("WindowsPowerShell\\v1.0\\powershell.exe")
}

/// Forma en que PowerShell recibe un programa sin que intervengan las comillas.
pub fn encoded_script(script: &str) -> String {
    base64(&script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>())
}

pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (0..3).fold(0u32, |n, i| n << 8 | u32::from(chunk.get(i).copied().unwrap_or(0)));
        for i in 0..4 {
            let c = ALPHABET[(n >> (18 - 6 * i)) as usize & 63];
            out.push(if i <= chunk.len() { char::from(c) } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_base64_and_xml() {
        assert_eq!(["", "f", "fo", "foo"].map(|s| base64(s.as_bytes())), ["", "Zg==", "Zm8=", "Zm9v"]);
        assert_eq!(escape("a<b & \"c\"\u{1}"), "a&lt;b &amp; &quot;c&quot;");
    }
}

/// Conversiones completas con archivos reales; los resultados quedan en `pruebas`.
#[cfg(test)]
mod real {
    use super::*;
    use crate::pdfium::{Library, Purpose, Region, TEST_LOCK, test_dll};

    #[test]
    #[ignore = "necesita un PDF externo en RUSTPDF_PRUEBA"]
    fn exports_real_file() {
        let _guard = TEST_LOCK.lock();
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("pruebas");
        let input = PathBuf::from(env::var_os("RUSTPDF_PRUEBA").expect("falta RUSTPDF_PRUEBA"));
        let doc = Library::load(&test_dll()).and_then(|l| l.open(&input, None)).expect("se abre");
        let count = doc.page_count().min(12);
        let (mut pages, mut sheets, mut slides) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..count {
            let (size, spans) = (doc.page_size(i).expect("existe"), doc.spans(i).expect("texto"));
            pages.push(PageContent {
                size,
                spans: spans.clone(),
                images: encode_images(doc.images(i).expect("imágenes")),
            });
            sheets.push(spans.clone());
            doc.hide_text(i).expect("se oculta");
            let (w, h) = ((size.0 * 2.0) as i32, (size.1 * 2.0) as i32);
            let region = Region { page: i, full: (w, h), x: 0, y: 0, w, h, rotation: 0 };
            let pixels = doc.render(region, Purpose::Print).expect("se dibuja");
            let data = pixels.iter().flat_map(|p| (p | 0xFF00_0000).to_le_bytes()).collect();
            let (background, _) = encode(&Image::Pixels { data, width: w as u32, height: h as u32 }).expect("codifica");
            slides.push(Slide { size, background, spans });
        }
        for (name, data) in
            [("salida.docx", docx(&pages, &mut Ok)), ("salida.xlsx", xlsx(sheets)), ("salida.pptx", pptx(&slides))]
        {
            std::fs::write(out.join(name), data.expect(name)).expect("se escribe");
        }
    }

    fn convert(name: &str) {
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("pruebas");
        let pdf = out.join(format!("{name}.pdf"));
        let _ = std::fs::remove_file(&pdf);
        to_pdf(&out.join(name), &pdf).unwrap_or_else(|e| panic!("{name}: {e}"));
    }

    // Pruebas separadas: cada una usa un programa distinto y corren a la vez.
    #[test]
    #[ignore = "necesita Word y los archivos de exports_real_file"]
    fn office_converts_word() {
        convert("salida.docx");
    }

    #[test]
    #[ignore = "necesita Excel y los archivos de exports_real_file"]
    fn office_converts_excel() {
        convert("salida.xlsx");
    }

    #[test]
    #[ignore = "necesita PowerPoint y los archivos de exports_real_file"]
    fn office_converts_powerpoint() {
        convert("salida.pptx");
    }
}
