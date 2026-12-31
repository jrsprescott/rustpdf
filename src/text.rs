//! Texto de una página: selección, copia y búsqueda sin distinguir mayúsculas ni tildes.

/// Rectángulo en coordenadas de página 0..1, con origen arriba a la izquierda.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }

    /// Aplica cuartos de vuelta en sentido horario.
    pub fn rotated(self, quarter_turns: u8) -> Self {
        (0..quarter_turns % 4).fold(self, |r, _| Self { x0: 1.0 - r.y1, y0: r.x0, x1: 1.0 - r.y0, y1: r.x1 })
    }

    pub fn union(self, o: Self) -> Self {
        Self { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }

    /// Distancia que prioriza la línea: alejarse en vertical cuesta más que en horizontal.
    pub fn distance(&self, x: f32, y: f32) -> f32 {
        let dx = (self.x0 - x).max(x - self.x1).max(0.0);
        let dy = (self.y0 - y).max(y - self.y1).max(0.0);
        dx + dy * 20.0
    }
}

/// Deshace la rotación de un punto 0..1 en pantalla.
pub fn unrotate_point(x: f32, y: f32, quarter_turns: u8) -> (f32, f32) {
    (0..quarter_turns % 4).fold((x, y), |(x, y), _| (y, 1.0 - x))
}

#[derive(Debug, Clone, Copy)]
pub struct TextChar {
    /// Unidad UTF-16 o punto de código, según lo entrega PDFium.
    pub unit: u32,
    /// Vacío para los espacios y saltos que PDFium deduce.
    pub rect: Rect,
}

#[derive(Debug, Clone, Default)]
pub struct PageText {
    pub chars: Vec<TextChar>,
}

impl PageText {
    /// Texto sin lugar en la página, para buscar dentro de él.
    pub fn plain(text: &str) -> Self {
        let rect = Rect { x0: 0.0, y0: 0.0, x1: 0.0, y1: 0.0 };
        Self { chars: text.chars().map(|c| TextChar { unit: c.into(), rect }).collect() }
    }

    /// Carácter más cercano a un punto.
    pub fn nearest(&self, x: f32, y: f32) -> Option<usize> {
        self.chars
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.rect.is_empty())
            .min_by(|(_, a), (_, b)| a.rect.distance(x, y).total_cmp(&b.rect.distance(x, y)))
            .map(|(i, _)| i)
    }

    /// Indica si el punto cae sobre un carácter.
    pub fn hits(&self, x: f32, y: f32) -> bool {
        self.chars.iter().any(|c| c.rect.contains(x, y) && !c.rect.is_empty())
    }

    /// Límites (inclusivos) de la palabra que contiene `index`.
    pub fn word_at(&self, index: usize) -> (usize, usize) {
        let is_word = |i: usize| {
            self.chars.get(i).and_then(|c| char::from_u32(c.unit)).is_some_and(|c| c.is_alphanumeric() || c == '_')
        };
        if !is_word(index) {
            return (index, index);
        }
        let first = (0..index).rev().take_while(|&i| is_word(i)).last().unwrap_or(index);
        let last = (index + 1..self.chars.len()).take_while(|&i| is_word(i)).last().unwrap_or(index);
        (first, last)
    }

    /// Límites (inclusivos) del tramo de línea que contiene `index`, sin saltar a otra columna.
    pub fn line_at(&self, index: usize) -> (usize, usize) {
        let mut first = index;
        for i in (0..index).rev() {
            let r = self.chars[i].rect;
            if matches!(self.chars[i].unit, 10 | 13) || (!r.is_empty() && !continues(&r, &self.chars[first].rect)) {
                break;
            }
            if !r.is_empty() {
                first = i;
            }
        }
        (first, self.span_end(index))
    }

    /// Último carácter del tramo de línea que empieza en `start`.
    pub fn span_end(&self, start: usize) -> usize {
        let mut last = start;
        for i in start + 1..self.chars.len() {
            let r = self.chars[i].rect;
            if matches!(self.chars[i].unit, 10 | 13) || (!r.is_empty() && !continues(&self.chars[last].rect, &r)) {
                break;
            }
            if !r.is_empty() {
                last = i;
            }
        }
        last
    }

    /// Texto entre dos índices inclusivos.
    pub fn slice(&self, first: usize, last: usize) -> String {
        let end = (last + 1).min(self.chars.len());
        let mut units = Vec::new();
        for c in self.chars.get(first..end).unwrap_or_default() {
            match c.unit {
                0 | 2 | 0xFFFE => {}
                u @ 1..=0xFFFF => units.push(u as u16),
                u => {
                    if let Some(c) = char::from_u32(u) {
                        units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
                    }
                }
            }
        }
        String::from_utf16_lossy(&units)
    }

    /// Rectángulos que cubren un intervalo inclusivo, uno por tramo de línea.
    pub fn rects(&self, first: usize, last: usize) -> Vec<Rect> {
        let end = (last + 1).min(self.chars.len());
        let mut out: Vec<Rect> = Vec::new();
        for r in self.chars.get(first..end).unwrap_or_default().iter().map(|c| c.rect) {
            if r.is_empty() {
                continue;
            }
            match out.last_mut() {
                Some(p) if same_line(p, &r) => *p = p.union(r),
                _ => out.push(r),
            }
        }
        out
    }

    /// Intervalos inclusivos donde aparece `query`.
    pub fn find(&self, query: &str) -> Vec<(usize, usize)> {
        let needle: Vec<char> = fold(query.trim().chars().map(|c| (0, c))).into_iter().map(|(_, c)| c).collect();
        if needle.is_empty() {
            return Vec::new();
        }
        let hay = fold(self.chars.iter().enumerate().filter_map(|(i, c)| Some((i, char::from_u32(c.unit)?))));
        let mut out = Vec::new();
        let mut i = 0;
        while i + needle.len() <= hay.len() {
            if hay[i..i + needle.len()].iter().map(|(_, c)| c).eq(&needle) {
                out.push((hay[i].0, hay[i + needle.len() - 1].0));
                i += needle.len();
            } else {
                i += 1;
            }
        }
        out
    }
}

/// Datos personales que se reconocen por su forma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Personal {
    /// Documento nacional de identidad del Perú: 8 cifras.
    Dni,
    /// Celular peruano: 9 cifras que empiezan por 9, con o sin separadores.
    Phone,
    Email,
}

impl PageText {
    /// Intervalos inclusivos con datos de una clase.
    pub fn find_personal(&self, kind: Personal) -> Vec<(usize, usize)> {
        let chars: Vec<char> = self.chars.iter().map(|c| char::from_u32(c.unit).unwrap_or('\u{0}')).collect();
        if kind == Personal::Email {
            let is_part = |c: char| c.is_alphanumeric() || "._%+-@".contains(c);
            return runs(&chars, is_part)
                .into_iter()
                .map(|(a, b)| (a, (a..=b).rev().find(|&i| chars[i].is_alphanumeric()).unwrap_or(b)))
                .filter(|&(a, b)| {
                    let word: String = chars[a..=b].iter().collect();
                    word.split_once('@').is_some_and(|(user, host)| !user.is_empty() && host.contains('.'))
                })
                .collect();
        }
        let (wanted, separators) = if kind == Personal::Dni { (8, "") } else { (9, " -.") };
        // Pegado a una letra o a otra cifra es un código, no un documento.
        let is_glued = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
        let mut out = Vec::new();
        for start in 0..chars.len() {
            if !chars[start].is_ascii_digit()
                || (kind == Personal::Phone && chars[start] != '9')
                || is_glued(start.checked_sub(1).and_then(|i| chars.get(i)))
            {
                continue;
            }
            let (mut end, mut digits) = (start, 1);
            while digits < wanted {
                // Entre dos cifras se admite un solo separador.
                let step = 1 + usize::from(chars.get(end + 1).is_some_and(|c| separators.contains(*c)));
                if !chars.get(end + step).is_some_and(char::is_ascii_digit) {
                    break;
                }
                (end, digits) = (end + step, digits + 1);
            }
            if digits == wanted && !is_glued(chars.get(end + 1)) {
                out.push((start, end));
            }
        }
        out
    }
}

/// Tramos máximos de caracteres que cumplen una condición.
fn runs(chars: &[char], accepts: impl Fn(char) -> bool) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (i, _) in chars.iter().enumerate().filter(|(_, c)| accepts(**c)) {
        match out.last_mut() {
            Some(last) if last.1 + 1 == i => last.1 = i,
            _ => out.push((i, i)),
        }
    }
    out
}

/// Número en letras, como se escribe en los folios.
pub fn in_words(n: u32) -> String {
    const UNITS: [&str; 30] = [
        "cero",
        "uno",
        "dos",
        "tres",
        "cuatro",
        "cinco",
        "seis",
        "siete",
        "ocho",
        "nueve",
        "diez",
        "once",
        "doce",
        "trece",
        "catorce",
        "quince",
        "dieciséis",
        "diecisiete",
        "dieciocho",
        "diecinueve",
        "veinte",
        "veintiuno",
        "veintidós",
        "veintitrés",
        "veinticuatro",
        "veinticinco",
        "veintiséis",
        "veintisiete",
        "veintiocho",
        "veintinueve",
    ];
    const TENS: [&str; 10] =
        ["", "", "", "treinta", "cuarenta", "cincuenta", "sesenta", "setenta", "ochenta", "noventa"];
    const HUNDREDS: [&str; 10] = [
        "",
        "ciento",
        "doscientos",
        "trescientos",
        "cuatrocientos",
        "quinientos",
        "seiscientos",
        "setecientos",
        "ochocientos",
        "novecientos",
    ];
    // Delante de «mil», uno pierde la última letra.
    let before = |n: u32| {
        let words = in_words(n);
        match words.strip_suffix("veintiuno") {
            Some(rest) => format!("{rest}veintiún"),
            None => words.strip_suffix("uno").map_or(words.clone(), |rest| format!("{rest}un")),
        }
    };
    let join = |head: String, rest: u32| if rest == 0 { head } else { format!("{head} {}", in_words(rest)) };
    match n {
        0..30 => UNITS[n as usize].into(),
        30..100 if n.is_multiple_of(10) => TENS[n as usize / 10].into(),
        30..100 => format!("{} y {}", TENS[n as usize / 10], UNITS[n as usize % 10]),
        100 => "cien".into(),
        101..1000 => join(HUNDREDS[n as usize / 100].into(), n % 100),
        1000..2000 => join("mil".into(), n % 1000),
        2000..1_000_000 => join(format!("{} mil", before(n / 1000)), n % 1000),
        1_000_000..2_000_000 => join("un millón".into(), n % 1_000_000),
        _ => join(format!("{} millones", before(n / 1_000_000)), n % 1_000_000),
    }
}

/// Indica si `b` sigue a `a` en la misma línea sin un hueco propio de otra columna.
fn continues(a: &Rect, b: &Rect) -> bool {
    /// Hueco máximo, en alturas de letra. La página suele ser más alta que ancha, de ahí el margen.
    const MAX_GAP: f32 = 2.0;
    let height = (a.y1 - a.y0).max(b.y1 - b.y0);
    // Las comas y tildes son bajas: basta con que las franjas se toquen con holgura.
    let near = b.y0 < a.y1 + height * 0.5 && b.y1 > a.y0 - height * 0.5;
    near && b.x0 > a.x0 - height && b.x0 - a.x1 < (height * MAX_GAP).max(0.02)
}

fn same_line(a: &Rect, b: &Rect) -> bool {
    let overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
    let gap = (b.x0 - a.x1).max(a.x0 - b.x1);
    overlap > 0.3 * (a.y1 - a.y0).min(b.y1 - b.y0) && gap < 0.05
}

/// Pasa a minúsculas, quita tildes, une espacios y descarta marcas invisibles.
fn fold(chars: impl Iterator<Item = (usize, char)>) -> Vec<(usize, char)> {
    let mut out: Vec<(usize, char)> = Vec::new();
    for (i, c) in chars {
        if c.is_whitespace() {
            if out.last().is_some_and(|&(_, p)| p != ' ') {
                out.push((i, ' '));
            }
            continue;
        }
        // Controles, guiones opcionales y tildes combinantes sueltas.
        if c.is_control() || matches!(c, '\u{AD}' | '\u{FFFE}' | '\u{300}'..='\u{36F}') {
            continue;
        }
        match c {
            'ﬁ' => out.extend([(i, 'f'), (i, 'i')]),
            'ﬂ' => out.extend([(i, 'f'), (i, 'l')]),
            _ => out.extend(c.to_lowercase().map(|c| (i, strip_accent(c)))),
        }
    }
    out
}

/// Palabras de un texto en minúsculas y sin tildes, para compararlas.
pub fn words(text: &str) -> Vec<String> {
    let plain: String = fold(text.chars().enumerate()).into_iter().map(|(_, c)| c).collect();
    plain.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

fn strip_accent(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        // La ñ se conserva: en español es otra letra.
        _ => c,
    }
}

/// Idioma más probable de un texto, entre los de la interfaz, por sus palabras más comunes.
pub fn guess_language(text: &str) -> Option<&'static str> {
    const COMMON: [(&str, &[&str]); 6] = [
        ("es", &["el", "los", "las", "del", "por", "con", "para", "una", "y", "que", "se", "al", "su", "es"]),
        ("en", &["the", "of", "and", "to", "is", "for", "with", "that", "by", "this", "are", "be", "or", "on"]),
        ("pt", &["os", "das", "dos", "da", "do", "não", "uma", "com", "em", "para", "ao", "pela", "que", "e"]),
        ("fr", &["le", "les", "des", "du", "et", "est", "pour", "une", "dans", "par", "sur", "au", "que", "la"]),
        ("de", &["der", "die", "das", "und", "ist", "von", "mit", "den", "für", "ein", "eine", "zu", "im", "auf"]),
        ("it", &["il", "gli", "di", "della", "che", "per", "con", "una", "non", "sono", "nel", "alla", "è", "e"]),
    ];
    let mut hits = [0usize; COMMON.len()];
    for word in text.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).take(2000) {
        let word = word.to_lowercase();
        for (n, (_, list)) in hits.iter_mut().zip(COMMON) {
            *n += usize::from(list.contains(&word.as_str()));
        }
    }
    let best = (0..hits.len()).rev().max_by_key(|&i| hits[i])?;
    (hits[best] > 0).then_some(COMMON[best].0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(s: &str) -> PageText {
        let chars = s
            .chars()
            .enumerate()
            .map(|(i, c)| {
                let x = i as f32 * 0.01;
                let rect =
                    if c.is_whitespace() { Rect::default() } else { Rect { x0: x, y0: 0.1, x1: x + 0.01, y1: 0.12 } };
                TextChar { unit: c as u32, rect }
            })
            .collect();
        PageText { chars }
    }

    #[test]
    fn guesses_the_language() {
        for (text, language) in [
            ("El presente expediente consta de los folios que se indican para su archivo.", "es"),
            ("The patient shall sign the form and return it to this office.", "en"),
            ("O documento não pode ser alterado sem a autorização dos responsáveis da área.", "pt"),
            ("Le présent document est destiné au service des archives pour une durée limitée.", "fr"),
            ("Die Unterlagen sind mit dem Antrag und der Rechnung für das Amt einzureichen.", "de"),
            ("Il documento deve essere firmato e conservato nel registro della struttura per gli atti.", "it"),
        ] {
            assert_eq!(guess_language(text), Some(language), "{text}");
        }
        assert_eq!(guess_language("12345 S/ 88"), None);
    }

    #[test]
    fn finds_personal_data() {
        let find = |s: &str, kind| -> Vec<String> {
            page(s).find_personal(kind).into_iter().map(|(a, b)| page(s).slice(a, b)).collect()
        };
        let text = "DNI: 40123456, RUC 20401234567, código A40123456 y 987 654 321, 987-654-322. Escribe a ana.r@salud.gob.pe.";
        assert_eq!(find(text, Personal::Dni), ["40123456"]);
        assert_eq!(find(text, Personal::Phone), ["987 654 321", "987-654-322"]);
        assert_eq!(find("40123456 987654321 1", Personal::Dni), ["40123456"]);
        assert_eq!(find("40123456 987654321 1", Personal::Phone), ["987654321"]);
        assert_eq!(find(text, Personal::Email), ["ana.r@salud.gob.pe"]);
    }

    #[test]
    fn writes_numbers_in_words() {
        for (n, words) in [
            (0, "cero"),
            (16, "dieciséis"),
            (31, "treinta y uno"),
            (100, "cien"),
            (123, "ciento veintitrés"),
            (1000, "mil"),
            (21_001, "veintiún mil uno"),
            (131_500, "ciento treinta y un mil quinientos"),
            (1_000_000, "un millón"),
        ] {
            assert_eq!(in_words(n), words);
        }
    }

    #[test]
    fn finds_without_accents_or_case_across_line_breaks() {
        let p = page("El ANÁLISIS\r\nclínico y otro analisis");
        assert_eq!(p.find("análisis"), [(3, 10), (28, 35)]);
        assert_eq!(p.find("analisis clinico"), [(3, 19)]);
        assert!(p.find("   ").is_empty());
        assert!(page("año").find("ano").is_empty());
    }

    #[test]
    fn selects_words_and_copies_text() {
        let p = page("uno dós tres");
        assert_eq!(p.word_at(5), (4, 6));
        assert_eq!(p.word_at(0), (0, 2));
        assert_eq!(p.slice(4, 6), "dós");
        assert_eq!(p.slice(9, 500), "res");
        assert_eq!(p.rects(0, 11).len(), 1);
        assert_eq!(p.nearest(0.045, 0.9), Some(4));
    }

    #[test]
    fn rotation_round_trips() {
        let r = Rect { x0: 0.1, y0: 0.2, x1: 0.3, y1: 0.25 };
        for turns in 0..4 {
            let v = r.rotated(turns);
            let (x, y) = unrotate_point((v.x0 + v.x1) / 2.0, (v.y0 + v.y1) / 2.0, turns);
            assert!(r.contains(x, y), "giro {turns}: {x},{y}");
        }
    }
}
