//! Revisa la numeración impresa de las páginas o los folios: lo que falta, lo repetido y lo que está fuera de su sitio.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::batch::{Held, Tools, load};
use crate::i18n::tr;
use crate::pdfium::{PdfError, TextSpan};
use crate::text::words;

/// Problema encontrado, con la página del documento donde se nota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Faltan del primero al segundo, justo antes de esa página o al final.
    Missing(i64, i64),
    Repeated(i64),
    Misplaced(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub page: usize,
    pub problem: Problem,
}

impl Finding {
    pub fn text(&self) -> String {
        let text = match self.problem {
            Problem::Missing(a, b) if a == b => format!("Falta el número {a}"),
            Problem::Missing(a, b) => format!("Faltan del {a} al {b}"),
            Problem::Repeated(n) => format!("El número {n} está repetido"),
            Problem::Misplaced(n) => format!("El número {n} está fuera de su sitio"),
        };
        tr(&text).into_owned()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
    /// Páginas con un número reconocible.
    pub numbered: usize,
    pub total: usize,
}

/// Número impreso en una página y, si lo dice, de cuántos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    page: usize,
    number: i64,
    of: Option<i64>,
}

/// Lee los números del borde de cada página y los revisa.
///
/// # Errors
///
/// Si se cancela, el documento no se puede leer o no tiene numeración.
pub fn check(tools: &Tools<'_>, data: Vec<u8>) -> Result<Report, String> {
    let error = |e: PdfError| e.to_string();
    let library = load(tools)?;
    let mut doc = Held::new(|| library.open_bytes(data, None).map_err(error))?;
    let total = doc.with(|d| d.page_count());
    let mut pages = Vec::with_capacity(total);
    for page in 0..total {
        tools.check()?;
        (tools.report)("Revisando la numeración", page, total);
        pages.push(doc.with(|d| d.spans(page)).map_err(error)?);
    }
    let series = best_series(&pages).ok_or(
        "No se encontró una numeración que revisar. Si es un escaneo, usa antes «Reconocer texto»; si no tiene, usa \
         «Numerar» o «Foliar».",
    )?;
    Ok(Report { numbered: series.len(), findings: review(&series, total), total })
}

/// Separa el texto que acompaña al número: «Página 3 de 10», «Folio 000125», «- 7 -» o «7 | Informe».
fn parse(text: &str) -> Option<(String, i64, Option<i64>)> {
    /// Más texto alrededor es una frase, no un número de página.
    const MAX_AROUND: usize = 40;
    const JOINERS: [&str; 6] = [" de ", " of ", " sur ", " von ", " di ", "/"];
    let edge = |c: char| c.is_whitespace() || "-–—|.·()[]:".contains(c);
    let text = text.trim_matches(edge);
    let is_digit = |c: char| c.is_ascii_digit();
    // Un número y lo que queda a su izquierda.
    let tail = |s: &str| {
        let start = s.trim_end_matches(is_digit).len();
        let number = s[start..].parse::<i64>().ok().filter(|_| s.len() - start <= 7)?;
        Some((s[..start].to_owned(), number))
    };
    let around = |s: &str| (s.chars().count() <= MAX_AROUND && !s.contains(is_digit)).then(|| words(s).join(" "));
    if let Some((left, of)) = tail(text) {
        let joined = JOINERS.iter().find_map(|j| {
            let left = if *j == "/" { left.trim_end() } else { &left };
            left.strip_suffix(j).map(str::trim_end)
        });
        if let Some((prefix, number)) = joined.and_then(tail)
            && number <= of
        {
            return Some((around(&prefix)?, number, Some(of)));
        }
        return Some((around(&left)?, of, None));
    }
    let end = text.find(|c: char| !c.is_ascii_digit())?;
    let number = text.get(..end).filter(|n| (1..=7).contains(&n.len()))?.parse().ok()?;
    Some((around(&text[end..])? + "…", number, None))
}

/// Elige, entre todo lo que parece un número de página, lo que mejor avanza de una en una.
fn best_series(pages: &[Vec<TextSpan>]) -> Option<Vec<Stamp>> {
    /// Parte de la hoja, arriba y abajo, donde se numera.
    const MARGIN: f32 = 0.13;
    /// El número siempre está en el mismo sitio, o alterna de lado.
    const ANYWHERE: u8 = 9;
    type Key = (String, bool, bool, u8);
    let mut found: BTreeMap<Key, Vec<Vec<Stamp>>> = BTreeMap::new();
    for (page, spans) in pages.iter().enumerate() {
        for span in spans {
            let (x, y) = ((span.rect.x0 + span.rect.x1) / 2.0, (span.rect.y0 + span.rect.y1) / 2.0);
            if (MARGIN..=1.0 - MARGIN).contains(&y) {
                continue;
            }
            let Some((label, number, of)) = parse(&span.text) else { continue };
            for side in [(x.clamp(0.0, 0.99) * 3.0) as u8, ANYWHERE] {
                let key = (label.clone(), of.is_some(), y < 0.5, side);
                let groups = found.entry(key).or_insert_with(|| vec![Vec::new(); pages.len()]);
                let stamp = Stamp { page, number, of };
                if !groups[page].contains(&stamp) {
                    groups[page].push(stamp);
                }
            }
        }
    }
    let score = |s: &[Stamp]| {
        let run = sections(s, false).iter().map(|s| in_order(s).len()).sum::<usize>();
        run.max(in_order(&mirrored(s)).len())
    };
    found
        .into_values()
        // Con dos candidatos en la misma página no se sabe cuál es.
        .map(|groups| groups.into_iter().filter(|g| g.len() == 1).flatten().collect::<Vec<Stamp>>())
        .map(|s| (score(&s), s))
        .filter(|(good, s)| *good >= 2 && good * 10 >= s.len() * 6 && is_dense(s, pages.len()))
        .max_by_key(|(good, _)| *good)
        .map(|(_, s)| s)
}

/// Los números de página están juntos: un año o un número de expediente no.
fn is_dense(series: &[Stamp], pages: usize) -> bool {
    let mut numbers: Vec<i64> = series.iter().map(|s| s.number).collect();
    numbers.sort_unstable();
    // Se perdona que alguno suelto se haya leído mal.
    let cut = numbers.len() / 10;
    numbers[numbers.len() - 1 - cut] - numbers[cut] <= pages as i64 * 3 + 20
}

fn mirrored(series: &[Stamp]) -> Vec<Stamp> {
    series.iter().map(|s| Stamp { number: -s.number, of: None, ..*s }).collect()
}

/// Reparte la numeración donde vuelve a empezar, como al unir varios documentos.
fn sections(series: &[Stamp], is_mirrored: bool) -> Vec<Vec<Stamp>> {
    let mut out: Vec<Vec<Stamp>> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    for (i, s) in series.iter().enumerate() {
        let next = series.get(i + 1).map(|n| n.number);
        let restarts = !is_mirrored && s.number == 1 && (seen.contains(&1) || (next == Some(2) && seen.contains(&2)));
        if out.is_empty() || restarts {
            out.push(Vec::new());
            seen.clear();
        }
        seen.insert(s.number);
        out.last_mut().expect("hay una sección").push(*s);
    }
    out
}

/// Posiciones de la secuencia creciente más larga: las páginas que sí están en su sitio.
fn in_order(series: &[Stamp]) -> Vec<usize> {
    // Para cada longitud, dónde acaba la secuencia que termina en el número más bajo.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::with_capacity(series.len());
    for (i, s) in series.iter().enumerate() {
        let at = ends.partition_point(|&e| series[e].number < s.number);
        before.push(at.checked_sub(1).map(|p| ends[p]));
        if at == ends.len() {
            ends.push(i);
        } else if series[ends[at]].number > s.number {
            ends[at] = i;
        }
    }
    let mut out: Vec<usize> = std::iter::successors(ends.last().copied(), |&i| before[i]).collect();
    out.reverse();
    out
}

fn review(series: &[Stamp], total: usize) -> Vec<Finding> {
    let down = mirrored(series);
    let is_down = in_order(&down).len() > sections(series, false).iter().map(|s| in_order(s).len()).sum::<usize>();
    let sections = if is_down { sections(&down, true) } else { sections(series, false) };
    let mut out = Vec::new();
    for (i, section) in sections.iter().enumerate() {
        // Páginas del documento que le tocan a esta parte.
        let first = if i == 0 { 0 } else { section[0].page };
        let end = sections.get(i + 1).map_or(total, |next| next[0].page);
        review_section(section, first..end, &mut out);
    }
    out.sort_by_key(|f| f.page);
    out
}

fn review_section(section: &[Stamp], pages: std::ops::Range<usize>, out: &mut Vec<Finding>) {
    let kept: Vec<Stamp> = in_order(section).into_iter().map(|i| section[i]).collect();
    let mut count: HashMap<i64, usize> = HashMap::new();
    for s in section {
        *count.entry(s.number).or_default() += 1;
    }
    let numbered: HashSet<usize> = section.iter().map(|s| s.page).collect();
    let mut missing = |from: i64, to: i64, between: std::ops::Range<usize>, page: usize| {
        // Una hoja sin número puede ser la que parece faltar, y otra puede estar en otro sitio.
        let blank = between.filter(|p| !numbered.contains(p)).count();
        let absent: Vec<i64> = (from..=to).filter(|n| !count.contains_key(n)).collect();
        if absent.len() <= blank {
            return;
        }
        let mut runs: Vec<(i64, i64)> = Vec::new();
        for n in absent {
            match runs.last_mut() {
                Some(run) if run.1 + 1 == n => run.1 = n,
                _ => runs.push((n, n)),
            }
        }
        out.extend(runs.into_iter().map(|(a, b)| {
            let (a, b) = (a.abs().min(b.abs()), a.abs().max(b.abs()));
            Finding { page, problem: Problem::Missing(a, b) }
        }));
    };
    for w in kept.windows(2) {
        /// Un salto mayor es un número mal leído, no miles de hojas perdidas.
        const MAX_GAP: i64 = 5000;
        if w[1].number - w[0].number <= MAX_GAP {
            missing(w[0].number + 1, w[1].number - 1, w[0].page + 1..w[1].page, w[1].page);
        }
    }
    // Solo si dice cuántas son se sabe si falta el principio o el final.
    if let (Some(first), Some(last)) = (kept.first(), kept.last())
        && let Some(of) = last.of
    {
        missing(1, first.number - 1, pages.start..first.page, first.page);
        missing(last.number + 1, of.min(last.number + 5000), last.page + 1..pages.end, last.page);
    }
    let good: HashSet<usize> = kept.iter().map(|s| s.page).collect();
    for s in section.iter().filter(|s| !good.contains(&s.page)) {
        let is_repeated = kept.iter().any(|k| k.number == s.number);
        let number = s.number.abs();
        let problem = if is_repeated { Problem::Repeated(number) } else { Problem::Misplaced(number) };
        out.push(Finding { page: s.page, problem });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::pdfium::{Edit, Folio, Library, Place, TEST_LOCK, test_dll};

    fn problems(numbers: &[i64], of: Option<i64>) -> Vec<(usize, Problem)> {
        // Un cero es una página sin número.
        let stamp = |(page, &number): (usize, &i64)| (number > 0).then_some(Stamp { page, number, of });
        let series: Vec<Stamp> = numbers.iter().enumerate().filter_map(stamp).collect();
        review(&series, numbers.len()).into_iter().map(|f| (f.page, f.problem)).collect()
    }

    #[test]
    fn reads_the_usual_forms() {
        let p = parse;
        assert_eq!(p("Página 3 de 10"), Some(("pagina".into(), 3, Some(10))));
        assert_eq!(p(" - 7 - "), Some((String::new(), 7, None)));
        assert_eq!(p("3 / 4"), Some((String::new(), 3, Some(4))));
        assert_eq!(p("Folio 000125"), Some(("folio".into(), 125, None)));
        assert_eq!(p("12 | Memoria anual"), Some(("memoria anual…".into(), 12, None)));
        assert_eq!(p("Ley 27444, artículo 5 y siguientes"), None);
        assert_eq!(p("Dirección"), None);
    }

    #[test]
    fn finds_what_is_wrong_and_nothing_else() {
        use Problem::{Misplaced, Missing, Repeated};
        assert_eq!(problems(&[1, 2, 3, 4], None), []);
        assert_eq!(problems(&[125, 124, 123], None), [], "foliado de atrás hacia delante");
        assert_eq!(problems(&[0, 2, 0, 4, 5], None), [], "hojas sin número en su sitio");
        assert_eq!(problems(&[1, 2, 5, 6], None), [(2, Missing(3, 4))]);
        assert_eq!(problems(&[9, 8, 5, 4], None), [(2, Missing(6, 7))]);
        assert_eq!(problems(&[1, 2, 2, 3], None), [(2, Repeated(2))]);
        assert_eq!(problems(&[1, 4, 2, 3, 5], None), [(1, Misplaced(4))]);
        assert_eq!(problems(&[1, 2, 3, 1, 2], None), [], "dos documentos unidos");
        assert_eq!(problems(&[2, 3], Some(5)), [(0, Missing(1, 1)), (1, Missing(4, 5))]);
    }

    #[test]
    fn checks_a_real_document() {
        let _guard = TEST_LOCK.lock();
        let dll = test_dll();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/basico.pdf");
        let data = |edits: &[Edit]| {
            let doc = Library::load(&dll).and_then(|l| l.open(&path, None)).expect("se abre");
            edits.iter().for_each(|e| doc.apply(e).expect("se aplica"));
            doc.to_bytes().expect("guarda")
        };
        let cancel = AtomicBool::new(false);
        let tools = Tools { dll: &dll, ocr: Path::new(""), cancel: &cancel, report: &|_, _, _| {} };
        let blank = || Edit::InsertBlank { at: 1 };
        let good = check(&tools, data(&[blank(), blank(), Edit::NumberPages(crate::pdfium::Numbers::default())]))
            .expect("revisa");
        assert_eq!(good.findings, []);
        let total = good.total;
        let lost = check(
            &tools,
            data(&[blank(), blank(), Edit::NumberPages(crate::pdfium::Numbers::default()), Edit::DeletePages(vec![1])]),
        );
        assert_eq!(lost.expect("revisa").findings, [Finding { page: 1, problem: Problem::Missing(2, 2) }]);
        let folio = Folio {
            prefix: String::new(),
            first: 40,
            digits: 6,
            place: Place::TopRight,
            descending: true,
            in_words: false,
            ..Default::default()
        };
        let moved = data(&[blank(), blank(), Edit::Folio(folio), Edit::MovePages { pages: vec![total - 1], to: 0 }]);
        let moved = check(&tools, moved).expect("revisa");
        assert_eq!(moved.findings.len(), 1, "{moved:?}");
        assert!(matches!(moved.findings[0], Finding { page: 0, problem: Problem::Misplaced(_) }), "{moved:?}");
        assert!(check(&tools, data(&[])).is_err(), "sin numeración no afirma nada");
    }
}
