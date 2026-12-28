//! Traducción en el propio equipo con los modelos libres de Firefox. Nada del documento sale a Internet.
//!
//! Cada idioma se descarga una vez, si alguien lo pide. Todos van y vienen del inglés: entre otros dos se pasa por él.

use std::path::{Path, PathBuf};
use std::{env, fs};

use fxtranslate::engine::Engine;

use crate::batch::{Held, Tools, load};
use crate::download;
use crate::office::{self, PageContent};
use crate::pdfium::{PdfError, TextSpan};
use crate::tables::Block;

/// Idiomas que se ofrecen, con los mismos códigos que la interfaz.
pub const LANGUAGES: [(&str, &str); 6] =
    [("es", "Español"), ("en", "Inglés"), ("pt", "Portugués"), ("fr", "Francés"), ("de", "Alemán"), ("it", "Italiano")];

struct File {
    language: &'static str,
    name: &'static str,
    size: u64,
    /// Huella publicada por Mozilla: si no coincide, no se usa.
    sha256: &'static str,
}

const fn file(language: &'static str, name: &'static str, size: u64, sha256: &'static str) -> File {
    File { language, name, size, sha256 }
}

/// Copia propia de los modelos, para no depender de los servidores de Mozilla ni cargarlos.
const SOURCE: &str = "https://github.com/jrsprescott/rustpdf/releases/download/traduccion-1";

static FILES: [File; 25] = [
    file("es", "es.vocab", 816_054, "5ae254fa9b15aa182e70fd2a6186b1333c63a29a48043a9224c6aa4fcac058ad"),
    file("es", "es-en.model", 31_561_787, "4aed7734152ae0045d1a69ae49c86cfda18f53c61f90e95e1d1de1c7c7c3b033"),
    file("es", "es-en.lex", 4_636_248, "e2610211d3b9577d012638fe7e7e74ed7b4b708ce96b9e792e67c282a6492daa"),
    file("es", "en-es.model", 31_561_787, "3b1c399511c01c84c36fae5c0524df44096288efdc8236e182b5c97d7ad2244c"),
    file("es", "en-es.lex", 4_198_436, "7d51237c0a07027dcd61643cfbbb0f8c48597d19907ef53d2cae9d6bec2cf25c"),
    file("pt", "pt.vocab", 816_726, "d9f46182823d5bbc84201252b2dfcac28f63e561f0ec827ed858f241864c9def"),
    file("pt", "pt-en.model", 31_561_787, "7b854f1ec5a485dd33efd7c1bc01dd7d5a57f566957c5e47722af333f0ce9157"),
    file("pt", "pt-en.lex", 4_634_492, "2685d8b6530be92a4db4cc61f15a097eb114552be15cb6c1699e9d2d99d24470"),
    file("pt", "en-pt.model", 31_561_787, "07892fd2544ee79dcb643615d8f2debb9793fae16842e87c328e27a3dd26a770"),
    file("pt", "en-pt.lex", 3_970_340, "ccb4c31c9e1899d77a200e71a86958e6ef6c8649627d0bbf3f873b57d9f236bd"),
    file("fr", "fr.vocab", 814_404, "783abf3abe075afdf8d85d233994bef2c3a064e935ab1bed946820aff6ac002a"),
    file("fr", "fr-en.model", 31_561_787, "15f997bc0d13808b0b0fbd0786e684a3c8a52adcd8071844b76123fdacbf2b90"),
    file("fr", "fr-en.lex", 4_824_120, "87c6752ea908f5f0347c10ac0cf7d80d9c2f4f20c81c90168f3e8230b56d4440"),
    file("fr", "en-fr.model", 31_561_787, "6322e296d4fecfe395a8d5723da4ec37ecbe6d7613bb1dfcf4b28e2a47498b68"),
    file("fr", "en-fr.lex", 4_372_936, "2585ed98d3af0bc949865aedeb390493d591f56870814376e73e4144c41ed059"),
    file("de", "de.vocab", 810_073, "69f730becafa48e3bb2c244eab66456877c08959a02f2bd5519b5a3088b62f9c"),
    file("de", "de-en.model", 31_561_787, "3e6f7c2c2425d10824797270b382bee718ff34af2cab9308841c82ca46dc6f20"),
    file("de", "de-en.lex", 4_945_796, "113b98460468360cca68c042e1cddf49c4e1931cbb975ed04349c9a3bd607010"),
    file("de", "en-de.model", 31_561_787, "8df29d9494d19f47fd5d97c6a73474c6f657e9f81c1a607c431d02befdf3810f"),
    file("de", "en-de.lex", 4_347_672, "7ed39f1cffbd68a27ddf05bbfe068de2060f1d7e69f1a20e27ae923551dd7393"),
    file("it", "it.vocab", 812_724, "3ef0211d4ae6db21440892f180f2019fe2bfc110a330ffa9d2eca9665e4f2bc5"),
    file("it", "it-en.model", 31_561_787, "21b70978ce2f3b4da7a06b5de86a09abe3acd30b9eee1b2ebb3582b9bad790bf"),
    file("it", "it-en.lex", 4_713_616, "0700d6d70b30490e68ff9deca0b45b80310745b491855bde3a13e1692d0cbce1"),
    file("it", "en-it.model", 31_561_787, "248f47568788ecc351da7e5e07064d4153b4f71e011364ae2c931ffeec4d1cc2"),
    file("it", "en-it.lex", 4_133_192, "8b21914804625b2777dae7fdb636eb78f02a3eb8b7bceaa50f29ac740961da93"),
];

/// Carpeta de los descargados, propia de cada usuario.
fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("RustPDF").join("traduccion"))
}

/// Archivos que faltan para pasar de un idioma a otro.
fn missing<'a>(folder: &'a Path, from: &'a str, to: &'a str) -> impl Iterator<Item = &'static File> + 'a {
    let is_here = |f: &File| fs::metadata(folder.join(f.name)).is_ok_and(|m| m.len() == f.size);
    FILES.iter().filter(move |f| (f.language == from || f.language == to) && !is_here(f))
}

/// Bytes que faltan por descargar para traducir entre dos idiomas.
pub fn missing_size(from: &str, to: &str) -> u64 {
    folder().map_or(0, |f| missing(&f, from, to).map(|f| f.size).sum())
}

/// Descarga lo que falte. `report` recibe los bytes hechos y el total, y puede cancelar.
///
/// # Errors
///
/// Si falla la conexión o un archivo no es el publicado.
pub fn install(from: &str, to: &str, report: &dyn Fn(u64, u64) -> Result<(), String>) -> Result<(), String> {
    let folder = folder().ok_or("No se encontró la carpeta del usuario.")?;
    let total = missing_size(from, to);
    let mut before = 0;
    for f in missing(&folder, from, to).collect::<Vec<_>>() {
        let url = format!("{SOURCE}/{}", f.name);
        download::to_file(&url, f.size, f.sha256, &folder.join(f.name), &|done| report(before + done, total))?;
        before += f.size;
    }
    Ok(())
}

/// Traductor de un idioma a otro, en uno o dos pasos.
pub struct Translator(Vec<Engine>);

impl Translator {
    /// Abre los modelos ya descargados.
    ///
    /// # Errors
    ///
    /// Si falta alguno o está dañado.
    pub fn open(from: &str, to: &str) -> Result<Self, String> {
        Self::open_in(&folder().ok_or("No se encontró la carpeta del usuario.")?, from, to)
    }

    fn open_in(folder: &Path, from: &str, to: &str) -> Result<Self, String> {
        if missing(folder, from, to).next().is_some() {
            return Err("Falta descargar los idiomas de la traducción.".into());
        }
        let step = |from: &str, to: &str| {
            let vocabulary = folder.join(format!("{}.vocab", if from == "en" { to } else { from }));
            let part = |kind: &str| folder.join(format!("{from}-{to}.{kind}"));
            let error = |e: String| format!("No se pudo abrir el traductor: {e}");
            let words = fs::read(part("lex")).map_err(|e| error(e.to_string()))?;
            let engine = Engine::load_mmapped(part("model"), &vocabulary, &vocabulary).map_err(error)?;
            Ok::<_, String>(engine.with_shortlist_bytes(&words))
        };
        Ok(Self(match (from, to) {
            _ if from == to => Vec::new(),
            ("en", _) | (_, "en") => vec![step(from, to)?],
            _ => vec![step(from, "en")?, step("en", to)?],
        }))
    }

    /// Traduce varios textos. `check` se consulta entre grupos y puede cancelar.
    ///
    /// # Errors
    ///
    /// Si se cancela.
    pub fn translate(&self, texts: &[String], check: &dyn Fn() -> Result<(), String>) -> Result<Vec<String>, String> {
        /// Frases que se traducen juntas.
        const GROUP: usize = 16;
        let mut pieces: Vec<String> = Vec::new();
        // Cada texto se parte en frases; se recuerda qué trozos son suyos.
        let plan: Vec<Vec<Piece>> = texts
            .iter()
            .map(|t| {
                sentences(t)
                    .into_iter()
                    .map(|s| {
                        if s.chars().filter(|c| c.is_alphabetic()).count() < 2 {
                            return Piece::Kept(s.to_owned());
                        }
                        // La viñeta o el guion inicial confunden al modelo.
                        let (mark, s) = s.split_at(s.find(char::is_alphanumeric).unwrap_or(0));
                        let (text, is_loud) = quieter(s);
                        pieces.push(text);
                        let starts_big = s.starts_with(char::is_uppercase);
                        Piece::Translated { at: pieces.len() - 1, is_loud, mark: mark.to_owned(), starts_big }
                    })
                    .collect()
            })
            .collect();
        for engine in &self.0 {
            // De longitud parecida, para que las cortas no esperen a las largas.
            let mut order: Vec<usize> = (0..pieces.len()).collect();
            order.sort_by_key(|&i| pieces[i].len());
            for group in order.chunks(GROUP) {
                check()?;
                let batch: Vec<&str> = group.iter().map(|&i| pieces[i].as_str()).collect();
                let done = engine.translate_batch(&batch);
                for (&i, text) in group.iter().zip(done) {
                    pieces[i] = text;
                }
            }
        }
        let join = |parts: Vec<Piece>| {
            let parts = parts.into_iter().map(|p| match p {
                Piece::Kept(text) => text,
                Piece::Translated { at, is_loud: true, mark, .. } => mark + &readable(&pieces[at]).to_uppercase(),
                Piece::Translated { at, mark, starts_big, .. } => {
                    let text = readable(&pieces[at]);
                    let mut letters = text.chars();
                    match letters.next().filter(|_| starts_big) {
                        Some(first) => mark + &first.to_uppercase().to_string() + letters.as_str(),
                        None => mark + &text,
                    }
                }
            });
            parts.collect::<Vec<_>>().join(" ")
        };
        Ok(plan.into_iter().map(join).collect())
    }
}

enum Piece {
    /// Números o signos: no hay nada que traducir.
    Kept(String),
    Translated {
        at: usize,
        is_loud: bool,
        /// Signos que van delante, como «• » o «¿».
        mark: String,
        starts_big: bool,
    },
}

/// Los signos que el modelo no conoce salen como sus bytes, «<0xC2><0xB7>»: los vuelve a juntar.
fn readable(text: &str) -> String {
    if !text.contains("<0x") {
        return text.to_owned();
    }
    let (mut out, mut rest) = (Vec::with_capacity(text.len()), text);
    while !rest.is_empty() {
        let byte = rest.strip_prefix("<0x").and_then(|r| r.split_at_checked(3)).filter(|(b, _)| b.ends_with('>'));
        if let Some((value, after)) = byte.and_then(|(b, after)| Some((u8::from_str_radix(&b[..2], 16).ok()?, after))) {
            out.push(value);
            rest = after;
        } else {
            let next = rest.chars().next().map_or(1, char::len_utf8);
            out.extend_from_slice(&rest.as_bytes()[..next]);
            rest = &rest[next..];
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parte un párrafo en frases que el modelo puede leer enteras.
fn sentences(text: &str) -> Vec<&str> {
    /// Letras a partir de las que también se corta en una coma.
    const LONG: usize = 350;
    let text = text.trim();
    let (mut out, mut start) = (Vec::new(), 0);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for w in chars.windows(3) {
        let [(at, end), (_, space), (next, first)] = [w[0], w[1], w[2]];
        if space != ' ' || at < start {
            continue;
        }
        let part = &text[start..at];
        let word = part.rsplit([' ', '(']).next().unwrap_or_default();
        // «Dr. Pérez» o «N. 5» no terminan una frase.
        let is_full = matches!(end, '?' | '!' | ';')
            || (end == '.'
                && first.is_uppercase()
                && (word.chars().count() > 3 || word.contains(|c: char| c.is_numeric())));
        if is_full || (end == ',' && part.chars().count() > LONG) {
            out.push(text[start..next].trim_end());
            start = next;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// El modelo no entiende las frases en mayúsculas: se le dan en minúsculas. Devuelve si hay que devolverlas a
/// mayúsculas después.
fn quieter(text: &str) -> (String, bool) {
    let is_loud = |w: &str| {
        let letters = w.chars().filter(|c| c.is_alphabetic());
        letters.clone().count() > 1 && !letters.clone().any(char::is_lowercase)
    };
    let words: Vec<&str> = text.split(' ').collect();
    let real = |w: &&&str| w.chars().filter(|c| c.is_alphabetic()).count() > 1;
    let all = words.iter().filter(real).all(|w| is_loud(w)) && words.iter().filter(real).count() > 1;
    // Un arranque como «ARTÍCULO PRIMERO.- APROBAR el plan».
    let run = words.iter().take_while(|w| is_loud(w) || !w.contains(char::is_alphabetic)).count();
    let run = if all { words.len() } else { run };
    if words[..run].iter().filter(|w| is_loud(w)).count() < 2 {
        return (text.to_owned(), false);
    }
    let lower = words[..run].join(" ").to_lowercase();
    let mut letters = lower.chars();
    let mut out: String = letters.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    out.push_str(letters.as_str());
    for w in &words[run..] {
        out.push(' ');
        out.push_str(w);
    }
    (out, all)
}

/// Traduce un texto suelto, como una selección, párrafo a párrafo.
///
/// # Errors
///
/// Si se cancela o falta descargar un idioma.
pub fn text(tools: &Tools<'_>, text: &str, from: &str, to: &str) -> Result<String, String> {
    (tools.report)("Traduciendo", 0, 0);
    let translator = Translator::open(from, to)?;
    Ok(translator.translate(&paragraphs(text), &|| tools.check())?.join("\r\n"))
}

/// Junta las líneas de un mismo párrafo: el salto lo puso el ancho de la hoja, no quien escribió.
fn paragraphs(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // La línea anterior estaba llena, así que la frase puede seguir.
    let mut goes_on = false;
    let longest = text.lines().map(|l| l.trim().chars().count()).max().unwrap_or(0);
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            goes_on = false;
            continue;
        }
        match out.last_mut().filter(|_| goes_on) {
            Some(last) => match last.strip_suffix('-').filter(|w| w.ends_with(char::is_alphabetic)) {
                // Palabra partida al final de la línea.
                Some(cut) if line.starts_with(char::is_lowercase) => *last = format!("{cut}{line}"),
                _ => {
                    last.push(' ');
                    last.push_str(line);
                }
            },
            None => out.push(line.to_owned()),
        }
        let is_full = line.chars().count() * 10 >= longest * 7;
        goes_on = is_full || !line.ends_with(['.', ':', '!', '?']);
    }
    out
}

/// Traduce un documento entero y lo devuelve como un archivo de Word.
///
/// # Errors
///
/// Si se cancela, el documento no tiene texto o falta descargar un idioma.
pub fn document(tools: &Tools<'_>, data: Vec<u8>, from: &str, to: &str) -> Result<Vec<u8>, String> {
    let error = |e: PdfError| e.to_string();
    let translator = Translator::open(from, to)?;
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data, None).map_err(error))?;
    let total = doc.with(|d| d.page_count());
    let mut pages = Vec::new();
    for i in 0..total {
        tools.check()?;
        (tools.report)("Leyendo", i, total);
        pages.push(doc.with(|d| {
            Ok::<_, String>(PageContent {
                size: d.page_size(i).ok_or("La página no existe.")?,
                spans: d.spans(i).map_err(error)?,
                images: office::encode_images(d.images(i).map_err(error)?),
            })
        })?);
    }
    if pages.iter().all(|p| p.spans.is_empty()) {
        return Err("Este documento no tiene texto que traducir. Si es un escaneo, usa antes «Reconocer texto».".into());
    }
    let mut done = 0;
    office::docx(&pages, &mut |blocks| {
        (tools.report)("Traduciendo", done, total);
        done += 1;
        translate_blocks(&translator, blocks, &|| tools.check())
    })
}

fn translate_blocks(
    translator: &Translator,
    mut blocks: Vec<Block>,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<Vec<Block>, String> {
    let mut texts = Vec::new();
    for block in &mut blocks {
        match block {
            Block::Paragraph { spans, tabs, .. } => {
                if tabs.is_empty() {
                    merge(spans);
                }
                texts.extend(spans.iter().map(|s| s.text.clone()));
            }
            Block::Table { cells, .. } => texts.extend(cells.iter().flatten().cloned()),
        }
    }
    let mut done = translator.translate(&texts, check)?.into_iter();
    for block in &mut blocks {
        match block {
            Block::Paragraph { spans, .. } => {
                for span in spans {
                    // El tabulador y el espacio final separan tramos: la traducción los perdería.
                    let end = &span.text[span.text.trim_end().len()..];
                    span.text = done.next().unwrap_or_default().trim_end().to_owned() + end;
                }
            }
            Block::Table { cells, .. } => {
                cells.iter_mut().flatten().for_each(|c| *c = done.next().unwrap_or_default());
            }
        }
    }
    Ok(blocks)
}

/// Une los tramos de un párrafo: una frase cortada por una negrita no se puede traducir a trozos. Queda el aspecto del
/// que más texto tiene.
fn merge(spans: &mut Vec<TextSpan>) {
    let text: String = spans.iter().map(|s| s.text.as_str()).collect();
    if let Some(at) = (0..spans.len()).max_by_key(|&i| spans[i].text.len()) {
        let mut main = spans.swap_remove(at);
        main.text = text;
        *spans = vec![main];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sound() {
        for (code, _) in LANGUAGES.iter().filter(|l| l.0 != "en") {
            let files: Vec<_> = FILES.iter().filter(|f| f.language == *code).collect();
            assert_eq!(files.len(), 5, "{code}");
            assert!(files.iter().all(|f| f.sha256.len() == 64 && f.size > 500_000));
        }
        assert!(crate::i18n::LANGUAGES.iter().all(|l| LANGUAGES.iter().any(|t| t.0 == l.0)));
    }

    #[test]
    fn splits_sentences_but_not_abbreviations() {
        assert_eq!(
            sentences("Visto el informe. El Dr. Pérez firma; se archiva. Fin"),
            ["Visto el informe.", "El Dr. Pérez firma;", "se archiva.", "Fin"]
        );
        let long = format!("{}, y sigue", "palabra ".repeat(60).trim_end());
        assert_eq!(sentences(&long).len(), 2);
        assert!(sentences("  ").is_empty());
    }

    #[test]
    fn unknown_signs_come_back_whole() {
        assert_eq!(readable("<0xC2><0xB7> Año <0x"), "· Año <0x");
        assert_eq!(readable("a <0xZZ> b"), "a <0xZZ> b");
    }

    #[test]
    fn lines_of_a_paragraph_are_joined() {
        let text = "El hospital aprobó el infor-\r\nme de este año y lo envió.\r\nFin.\r\n\r\nOtro párrafo";
        assert_eq!(paragraphs(text), ["El hospital aprobó el informe de este año y lo envió. Fin.", "Otro párrafo"]);
        assert!(paragraphs(" \r\n ").is_empty());
    }

    #[test]
    fn capitals_are_lowered_only_when_they_are_a_heading() {
        assert_eq!(
            quieter("ARTÍCULO PRIMERO.- APROBAR el plan del MINSA"),
            ("Artículo primero.- aprobar el plan del MINSA".into(), false)
        );
        assert_eq!(quieter("SE RESUELVE: APROBAR"), ("Se resuelve: aprobar".into(), true));
        assert_eq!(quieter("MINSA aprobó el plan"), ("MINSA aprobó el plan".into(), false));
        assert_eq!(quieter("Informe N.º 5"), ("Informe N.º 5".into(), false));
    }

    /// Con los modelos en la carpeta que diga `RUSTPDF_TRADUCCION`.
    #[test]
    #[ignore = "necesita los modelos descargados"]
    fn real_file_translates_between_every_pair() {
        let folder = PathBuf::from(env::var_os("RUSTPDF_TRADUCCION").expect("carpeta de los modelos"));
        let text = "El hospital aprobó el informe anual. SE RESUELVE: 28/12/2026";
        for (to, _) in LANGUAGES {
            let there = Translator::open_in(&folder, "es", to).expect("abre");
            let out = there.translate(&[text.into(), "S/ 1 250,50".into()], &|| Ok(())).expect("traduce");
            println!("{to}: {out:?}");
            assert_eq!(out[1], "S/ 1 250,50");
            assert!(out[0].contains("2026"));
            let back =
                Translator::open_in(&folder, to, "es").expect("abre").translate(&out, &|| Ok(())).expect("vuelve");
            assert!(back[0].to_lowercase().contains("hospital"), "{to}: {back:?}");
        }
        assert!(
            Translator::open_in(&folder, "es", "en")
                .expect("abre")
                .translate(&[text.into()], &|| Err("no".into()))
                .is_err()
        );
    }
}
