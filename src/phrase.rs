//! Lo que se le hace a un texto al escribirlo: mayúsculas, viñetas y numeración, como en un procesador de textos.

/// Cambio de mayúsculas y minúsculas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Upper,
    Lower,
    /// Mayúscula al empezar cada oración.
    Sentence,
    /// Mayúscula al empezar cada palabra.
    Title,
}

impl Case {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Upper, "MAYÚSCULAS"),
        (Self::Lower, "minúsculas"),
        (Self::Sentence, "Tipo oración"),
        (Self::Title, "Poner En Mayúscula"),
    ];

    pub fn apply(self, text: &str) -> String {
        if self == Self::Upper {
            return text.to_uppercase();
        }
        let lower = text.to_lowercase();
        if self == Self::Lower {
            return lower;
        }
        let mut out = String::with_capacity(lower.len());
        let (mut is_next, mut has_ended) = (true, false);
        for c in lower.chars() {
            if is_next && c.is_alphabetic() {
                out.extend(c.to_uppercase());
                (is_next, has_ended) = (false, false);
                continue;
            }
            out.push(c);
            match self {
                Self::Title => is_next = !(c.is_alphanumeric() || matches!(c, '\'' | '’')),
                _ if matches!(c, '.' | '?' | '!' | '…') => has_ended = true,
                // «3.5» no acaba una oración: hace falta un espacio detrás.
                _ if c == '\n' || (has_ended && c.is_whitespace()) => is_next = true,
                _ if c.is_alphanumeric() => (is_next, has_ended) = (false, false),
                _ => {}
            }
        }
        out
    }
}

/// Lo que lleva delante cada línea de una lista.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMark {
    None,
    Dot,
    Circle,
    Square,
    Dash,
    /// `1.`
    Number,
    /// `a)`
    Letter,
    /// `I.`
    Roman,
}

impl ListMark {
    pub const ALL: [Self; 8] =
        [Self::None, Self::Dot, Self::Circle, Self::Square, Self::Dash, Self::Number, Self::Letter, Self::Roman];

    /// Lo que va delante de la línea de ese orden, desde uno.
    pub fn before(self, n: u32) -> String {
        match self {
            Self::None => String::new(),
            Self::Dot => "• ".into(),
            Self::Circle => "○ ".into(),
            Self::Square => "■ ".into(),
            Self::Dash => "– ".into(),
            Self::Number => format!("{n}. "),
            Self::Letter => format!("{}) ", letters(n)),
            Self::Roman => format!("{}. ", roman(n)),
        }
    }

    /// Reconoce lo que lleva delante una línea: qué lista es, su número y cuántos bytes ocupa.
    pub fn read(line: &str) -> Option<(Self, u32, usize)> {
        for bullet in [Self::Dot, Self::Circle, Self::Square, Self::Dash] {
            let mark = bullet.before(1);
            if line.starts_with(&mark) {
                return Some((bullet, 1, mark.len()));
            }
        }
        let end = line.find(' ')?;
        let (sign, dot) = line[..end].split_at_checked(end.checked_sub(1)?)?;
        let found = match dot {
            "." if sign.bytes().all(|b| b.is_ascii_digit()) => (Self::Number, sign.parse().ok()?),
            "." => (Self::Roman, (1..=100).find(|n| roman(*n) == sign)?),
            ")" => (Self::Letter, (1..=100).find(|n| letters(*n) == sign)?),
            _ => return None,
        };
        Some((found.0, found.1, end + 1))
    }

    /// Pone esta lista en todas las líneas con algo escrito, en lugar de la que tuvieran. Si ya la llevan, la quita.
    pub fn apply(self, text: &str) -> String {
        let plain = |line: &str| Self::read(line).map_or(0, |m| m.2);
        let mut written = text.split('\n').filter(|l| !l.trim().is_empty()).peekable();
        let is_on = written.peek().is_some() && written.all(|l| Self::read(l).is_some_and(|m| m.0 == self));
        let marker = if is_on { Self::None } else { self };
        let is_blank = text.trim().is_empty();
        let mut n = 0;
        let lines = text.split('\n').map(|line| {
            if line.trim().is_empty() && !is_blank {
                return line.to_owned();
            }
            n += 1;
            format!("{}{}", marker.before(n), &line[plain(line)..])
        });
        lines.collect::<Vec<_>>().join("\n")
    }
}

/// Qué pasa al pulsar Intro en una línea de una lista.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// La línea nueva empieza así.
    Begins(String),
    /// La línea estaba vacía: la lista se acaba.
    Ends,
}

pub fn next_line(line: &str) -> Option<Next> {
    let (marker, n, used) = ListMark::read(line)?;
    Some(if line[used..].trim().is_empty() { Next::Ends } else { Next::Begins(marker.before(n + 1)) })
}

/// Número romano. A partir de 4000 no hay letras habituales y se escribe con cifras.
pub fn roman(n: u32) -> String {
    const PARTS: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    if !(1..4000).contains(&n) {
        return n.to_string();
    }
    let (mut rest, mut out) = (n, String::new());
    for (value, sign) in PARTS {
        while rest >= value {
            out.push_str(sign);
            rest -= value;
        }
    }
    out
}

/// Letra de ese orden: a, b… z, aa, bb… como en Word.
pub fn letters(n: u32) -> String {
    let Some(i) = n.checked_sub(1) else { return "0".into() };
    let letter = char::from(b'a' + (i % 26) as u8);
    let times = (i / 26 + 1) as usize;
    if times > 20 { n.to_string() } else { letter.to_string().repeat(times) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_the_case() {
        let text = "SEÑOR director: la IPRESS n.° 3.5 está lista. ¿puede venir?\nñandú";
        assert_eq!(Case::Lower.apply("ÁÑ"), "áñ");
        assert_eq!(Case::Upper.apply("áñ"), "ÁÑ");
        let sentence = "Señor director: la ipress n.° 3.5 está lista. ¿Puede venir?\nÑandú";
        assert_eq!(Case::Sentence.apply(text), sentence);
        assert_eq!(Case::Title.apply("ana maría o'brien"), "Ana María O'brien");
    }

    #[test]
    fn numbers_like_an_office_suite() {
        let all: Vec<String> = [1, 4, 9, 14, 40, 90, 400, 1994, 3999].map(roman).into();
        assert_eq!(all, ["I", "IV", "IX", "XIV", "XL", "XC", "CD", "MCMXCIV", "MMMCMXCIX"]);
        assert_eq!([1, 26, 27, 52, 53].map(letters), ["a", "z", "aa", "zz", "aaa"]);
        assert_eq!((roman(0), letters(0), roman(4000)), ("0".into(), "0".into(), "4000".into()));
    }

    #[test]
    fn lists_come_and_go() {
        for marker in ListMark::ALL.into_iter().skip(1) {
            let listed = marker.apply("uno\n\ndos");
            assert_eq!(listed, format!("{}uno\n\n{}dos", marker.before(1), marker.before(2)));
            assert_eq!(marker.apply(&listed), "uno\n\ndos", "la segunda vez se quita");
            assert_eq!(ListMark::Number.apply(&ListMark::Dot.apply("uno\ndos")), "1. uno\n2. dos");
            assert_eq!(ListMark::None.apply(&listed), "uno\n\ndos");
            assert_eq!(marker.apply(""), marker.before(1), "también en un cuadro vacío");
        }
        assert_eq!(next_line("9. algo"), Some(Next::Begins("10. ".into())));
        assert_eq!(next_line("• "), Some(Next::Ends));
        assert_eq!(next_line("Sr. Pérez"), None);
        assert_eq!(next_line("texto"), None);
    }
}
