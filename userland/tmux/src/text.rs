//! Texts with values and styles of formats in them, beside what `bu_mux::text` has.
pub use bu_mux::text::*;

/// The character for an ASCII character of a value comes after this one.
const VALUES: u32 = 0x10_fd00;

/// A value of a format in the text of a command. Spaces, quotes, dashes, and all else that the command language
/// acts on are characters of the private plane until the text has been read, so a value stays within its argument.
/// A program can print those characters too, and they stand for nothing then.
pub fn as_value(value: &str) -> String {
    let as_value = |c: char| match c {
        c if c.is_ascii() && !c.is_ascii_alphanumeric() => {
            char::from_u32(VALUES + u32::from(c)).unwrap_or(c)
        }
        c if own_char(c) != c => char::REPLACEMENT_CHARACTER,
        c => c,
    };
    value.chars().map(as_value).collect()
}

fn own_char(c: char) -> char {
    u32::from(c)
        .checked_sub(VALUES)
        .and_then(|n| u8::try_from(n).ok())
        .filter(u8::is_ascii)
        .map_or(c, char::from)
}

/// The text with its values as they were.
pub fn with_values(text: &str) -> String {
    text.chars().map(own_char).collect()
}

/// What was typed where a text with values stood at first. What is left of that text has its values still.
pub fn typed_over(first: &str, typed: &str) -> String {
    let first: Vec<char> = first.chars().collect();
    let mut out: Vec<char> = typed.chars().collect();
    let same = |(old, new): &(&char, &char)| own_char(**old) == **new;
    let start = first.iter().zip(&out).take_while(same).count();
    let end = first[start..]
        .iter()
        .rev()
        .zip(out[start..].iter().rev())
        .take_while(same)
        .count();
    let from = out.len() - end;
    out[..start].copy_from_slice(&first[..start]);
    out[from..].copy_from_slice(&first[first.len() - end..]);
    out.into_iter().collect()
}

/// The parts of a text with styles in it: what each is, and how wide it shows. A `#` that is written twice
/// shows once. The text ends before a style that has no end, and `is_cut` tells that.
struct Parts<'a> {
    rest: &'a str,
    /// Marks that come before the rest: how many, and what each is.
    pairs: usize,
    pair: &'static str,
    is_cut: bool,
}

impl<'a> Parts<'a> {
    fn of(text: &'a str) -> Self {
        Self {
            rest: text,
            pairs: 0,
            pair: "",
            is_cut: false,
        }
    }
}

impl<'a> Iterator for Parts<'a> {
    type Item = (&'a str, usize);

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(pairs) = self.pairs.checked_sub(1) {
            self.pairs = pairs;
            return Some((self.pair, 1));
        }
        let c = self.rest.chars().next()?;
        let (mut end, mut width) = (c.len_utf8(), columns(c));
        if c == '#' {
            let marks = self.rest.len() - self.rest.trim_start_matches('#').len();
            // The last one of an odd number belongs to a style.
            let own = if self.rest[marks..].starts_with('[') {
                marks / 2 * 2
            } else {
                marks
            };
            if own > 0 {
                (self.rest, self.pairs, self.pair) = (
                    &self.rest[own..],
                    own.div_ceil(2),
                    if marks == 1 { "#" } else { "##" },
                );
                return self.next();
            }
            let Some(close) = self.rest.find(']') else {
                (self.rest, self.is_cut) = ("", true);
                return None;
            };
            (end, width) = (close + 1, 0);
        }
        let (part, after) = self.rest.split_at(end);
        self.rest = after;
        Some((part, width))
    }
}

/// How many columns a text takes without its styles.
pub fn styled_width(text: &str) -> usize {
    let mut parts = Parts::of(text);
    let width = parts.by_ref().map(|part| part.1).sum();
    if parts.is_cut {
        0
    } else {
        width
    }
}

/// The start of a text that shows in so many columns.
pub fn styled_start(text: &str, most: usize) -> String {
    let (mut used, mut out) = (0, String::new());
    let mut after_mark = false;
    for (part, width) in Parts::of(text) {
        let styles = width == 0 && part.len() > 1;
        // A style and the marks right before it stay together.
        if used + width > most || used >= most && !(styles && after_mark) {
            break;
        }
        after_mark = part == "##";
        used += width;
        out.push_str(part);
    }
    out
}

/// The end of a text that shows in so many columns, and all styles before it.
pub fn styled_end(text: &str, most: usize) -> String {
    let skip = styled_width(text).saturating_sub(most);
    if skip == 0 {
        return text.to_owned();
    }
    let mut before = 0;
    let mut out = String::new();
    for (part, width) in Parts::of(text) {
        if width == 0 && part.len() > 1 || before >= skip {
            out.push_str(part);
        }
        before += width;
    }
    out
}

/// A text in the form in which the command language reads it back.
pub fn quoted(text: &str) -> String {
    let mut one = text.chars();
    match (one.next(), one.next()) {
        (None, _) => return "''".to_owned(),
        (Some(c), None) if "\"#$%';\\{}~".contains(c) => return format!("\\{c}"),
        _ => {}
    }
    let quote = if text.contains(|c| " #';$%{}".contains(c)) {
        "\""
    } else if text.contains('"') {
        "'"
    } else {
        ""
    };
    let mut out = quote.to_owned();
    if text.starts_with('~') && quote.is_empty() {
        out.push('\\');
    }
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' if quote == "\"" => out.push_str("\\\""),
            '$' if quote == "\""
                && rest
                    .peek()
                    .is_some_and(|&c| c == '{' || c == '_' || c.is_ascii_alphabetic()) =>
            {
                out.push_str("\\$")
            }
            c if c.is_ascii_control() => escape_control(c, &mut out),
            c => out.push(c),
        }
    }
    out + quote
}
