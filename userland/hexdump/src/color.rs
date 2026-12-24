//! The colors of a format, `_L[COLOR...]` after a conversion: hexdump(1), COLORS.

/// The names of terminal-colors.d(5) that a format can use.
const COLORS: &[(&str, &str)] = &[
    ("black", "30"),
    ("red", "31"),
    ("green", "32"),
    ("brown", "33"),
    ("blue", "34"),
    ("magenta", "35"),
    ("cyan", "36"),
    ("gray", "37"),
    ("lightgray", "37"),
    ("darkgray", "1;30"),
    ("lightred", "1;31"),
    ("lightgreen", "1;32"),
    ("yellow", "1;33"),
    ("lightblue", "1;34"),
    ("lightmagenta", "1;35"),
    ("lightcyan", "1;36"),
    ("white", "1;37"),
    ("reset", "0"),
    ("bold", "1"),
    ("halfbright", "2"),
    ("blink", "5"),
    ("reverse", "7"),
];

enum Value {
    Number(u64),
    Text(Vec<u8>),
}

struct Rule {
    color: &'static str,
    /// The color is for the units that do not have the value.
    not: bool,
    value: Option<Value>,
    first: u64,
    last: u64,
}

pub struct Rules(Vec<Rule>);

/// The digits at the front, as strtoull(3) in base 0 takes them.
fn number(text: &[u8]) -> Option<(u64, &[u8])> {
    let (radix, digits) = match text {
        [b'0', b'x' | b'X', rest @ ..] => (16, rest),
        [b'0', ..] => (8, text),
        _ => (10, text),
    };
    let end = digits
        .iter()
        .take_while(|&&b| (b as char).is_digit(radix))
        .count();
    let value = digits[..end].iter().try_fold(0u64, |n, &b| {
        n.checked_mul(radix.into())?
            .checked_add((b as char).to_digit(radix)?.into())
    })?;
    Some((value, &digits[end..]))
}

impl Rules {
    /// Rules between brackets, for a unit of `size` bytes. `None` is a value or a range that
    /// no unit of that size can have. A color without a name here turns every rule off.
    pub fn parse(text: &[u8], size: usize) -> Option<Self> {
        let mut rules = Vec::new();
        for rule in text.split(|&b| b == b',') {
            let (not, rule) = match rule.strip_prefix(b"!") {
                Some(rule) => (true, rule),
                None => (false, rule),
            };
            let end = rule
                .iter()
                .position(|b| b":@".contains(b))
                .unwrap_or(rule.len());
            let (name, mut rest) = rule.split_at(end);
            let mut colors = COLORS.iter();
            let Some((_, color)) = colors.find(|(color, _)| color.as_bytes() == name) else {
                return Some(Self(Vec::new()));
            };
            let mut value = None;
            if let Some(text) = rest.strip_prefix(b":") {
                let end = text.iter().position(|&b| b == b'@').unwrap_or(text.len());
                let (word, after) = text.split_at(end);
                value = Some(if word.starts_with(b"0") {
                    Value::Number(number(word)?.0)
                } else if word.len() == size && size > 0 {
                    Value::Text(word.to_vec())
                } else {
                    return None;
                });
                rest = after;
            }
            let (mut first, mut last) = (0, u64::MAX);
            if let Some(range) = rest.strip_prefix(b"@") {
                let (start, after) = number(range)?;
                (first, last) = (start, start);
                if let Some(end) = after.strip_prefix(b"-") {
                    last = number(end)?.0;
                } else if !after.is_empty() {
                    (first, last) = (1, 0);
                }
                if first > last && after.starts_with(b"-") {
                    return None;
                }
            }
            rules.push(Rule {
                color,
                not,
                value,
                first,
                last,
            });
        }
        Some(Self(rules))
    }

    /// The color of a unit at an offset. The first rule that fits it counts.
    pub fn color(&self, offset: u64, value: u64, data: &[u8]) -> Option<&'static str> {
        let fits = |rule: &&Rule| {
            let same = match &rule.value {
                None => return true,
                Some(Value::Number(n)) => *n == value,
                Some(Value::Text(text)) => text == data,
            };
            same != rule.not
        };
        let mut rules = self
            .0
            .iter()
            .filter(|r| (r.first..=r.last).contains(&offset));
        rules.find(fits).map(|rule| rule.color)
    }
}
