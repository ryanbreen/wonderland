use super::folds::FOLDS;

// The classes hold ASCII characters alone, as PCRE2's do unless a pattern asks
// for Unicode properties.
pub fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
fn space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ')
}
pub fn vertical(c: char) -> bool {
    matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}
fn horizontal(c: char) -> bool {
    c == '\u{180e}' || c.is_whitespace() && !vertical(c)
}

/// The letters whose case does not matter.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    None,
    /// Those of ASCII, where a byte is a character.
    Ascii,
    All,
}

pub fn equal(a: char, b: char, fold: Fold) -> bool {
    a == b || folded_in(b, a, a, fold)
}

// Follow the simple-fold cycle so a range can contain any equivalent,
// even when neither endpoint is the canonical folded character.
fn folded_in(c: char, lo: char, hi: char, fold: Fold) -> bool {
    match fold {
        Fold::None => return false,
        Fold::Ascii => {
            let other = char::from_u32(c as u32 ^ 0x20);
            return c.is_ascii_alphabetic() && other.is_some_and(|c| (lo..=hi).contains(&c));
        }
        Fold::All => {}
    }
    let mut n = c as u32;
    while let Ok(i) = FOLDS.binary_search_by_key(&n, |pair| pair.0) {
        n = FOLDS[i].1;
        if n == c as u32 {
            break;
        }
        if (lo as u32..=hi as u32).contains(&n) {
            return true;
        }
    }
    false
}

pub struct Set {
    pub parts: Vec<Part>,
    pub inverted: bool,
    pub fold: Fold,
}
pub enum Part {
    Literal(char),
    Range(char, char),
    Kind(char),
    Posix(String, bool),
}
impl Set {
    pub fn matches(&self, c: char) -> bool {
        self.inverted
            != self.parts.iter().any(|part| match *part {
                Part::Literal(a) => equal(a, c, self.fold),
                Part::Range(a, b) => (a..=b).contains(&c) || folded_in(c, a, b, self.fold),
                Part::Kind(k) => {
                    k.is_ascii_uppercase()
                        != match k.to_ascii_lowercase() {
                            'd' => c.is_ascii_digit(),
                            'w' => word(c),
                            's' => space(c),
                            'h' => horizontal(c),
                            'v' => vertical(c),
                            '.' => true,
                            'n' => c != '\n',
                            _ => unreachable!(),
                        }
                }
                Part::Posix(ref name, neg) => {
                    neg != posix(name, c, self.fold != Fold::None).unwrap()
                }
            })
    }
}
pub fn posix(name: &str, c: char, fold: bool) -> Option<bool> {
    Some(match name {
        "alpha" => c.is_ascii_alphabetic(),
        "alnum" => c.is_ascii_alphanumeric(),
        "ascii" => c.is_ascii(),
        "blank" => matches!(c, '\t' | ' '),
        "cntrl" => c.is_ascii_control(),
        "digit" => c.is_ascii_digit(),
        "graph" => c.is_ascii_graphic(),
        "print" => c.is_ascii_graphic() || c == ' ',
        "lower" => c.is_ascii_lowercase() || fold && c.is_ascii_uppercase(),
        "upper" => c.is_ascii_uppercase() || fold && c.is_ascii_lowercase(),
        "space" => space(c),
        "word" => word(c),
        "punct" => c.is_ascii_punctuation(),
        "xdigit" => c.is_ascii_hexdigit(),
        _ => return None,
    })
}
