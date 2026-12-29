//! Text of commands and options. Bytes that are no UTF-8 stay in it as characters of a private
//! plane, so that what a script hands over comes out again as it was.

/// The characters for the bytes 0x80 to 0xff begin 0x80 after this one.
const BYTES: u32 = 0x10_ff00;

pub fn from_bytes(bytes: &[u8]) -> String {
    if let Some(text) = std::str::from_utf8(bytes).ok().filter(|text| !text.contains(|c| byte(c).is_some())) { return text.to_owned(); }
    let mut out = String::with_capacity(bytes.len());
    let keep = |bytes: &[u8], out: &mut String| out.extend(bytes.iter().filter_map(|&byte| char::from_u32(BYTES + u32::from(byte))));
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            // One of these characters itself stays as its bytes, and so never becomes one byte.
            if byte(c).is_some() { keep(c.encode_utf8(&mut [0; 4]).as_bytes(), &mut out); } else { out.push(c); }
        }
        keep(chunk.invalid(), &mut out);
    }
    out
}

/// A character of a program for a screen. The one that would stand for a byte is not there.
pub fn seen(c: char) -> char { if byte(c).is_some() { char::REPLACEMENT_CHARACTER } else { c } }

/// The address or the name of a link. It has nothing in it that a terminal or a shell acts on.
pub fn address(bytes: &[u8]) -> String { from_bytes(bytes).chars().filter(|&c| !c.is_control() && byte(c).is_none()).collect() }

fn byte(c: char) -> Option<u8> {
    u32::from(c).checked_sub(BYTES + 0x80).and_then(|n| u8::try_from(n + 0x80).ok())
}

pub fn to_bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    for c in text.chars() {
        match byte(c) {
            Some(byte) => bytes.push(byte),
            None => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    bytes
}

/// The character for an ASCII character of a value comes after this one.
const VALUES: u32 = 0x10_fd00;

/// A value of a format in the text of a command. Spaces, quotes, dashes, and all else that the command language
/// acts on are characters of the private plane until the text has been read, so a value stays within its argument.
/// A program can print those characters too, and they stand for nothing then.
pub fn as_value(value: &str) -> String {
    let as_value = |c: char| match c {
        c if c.is_ascii() && !c.is_ascii_alphanumeric() => char::from_u32(VALUES + u32::from(c)).unwrap_or(c),
        c if own_char(c) != c => char::REPLACEMENT_CHARACTER,
        c => c,
    };
    value.chars().map(as_value).collect()
}

fn own_char(c: char) -> char { u32::from(c).checked_sub(VALUES).and_then(|n| u8::try_from(n).ok()).filter(u8::is_ascii).map_or(c, char::from) }

/// The text with its values as they were.
pub fn with_values(text: &str) -> String { text.chars().map(own_char).collect() }

/// What was typed where a text with values stood at first. What is left of that text has its values still.
pub fn typed_over(first: &str, typed: &str) -> String {
    let first: Vec<char> = first.chars().collect();
    let mut out: Vec<char> = typed.chars().collect();
    let same = |(old, new): &(&char, &char)| own_char(**old) == **new;
    let start = first.iter().zip(&out).take_while(same).count();
    let end = first[start..].iter().rev().zip(out[start..].iter().rev()).take_while(same).count();
    let from = out.len() - end;
    out[..start].copy_from_slice(&first[..start]);
    out[from..].copy_from_slice(&first[first.len() - end..]);
    out.into_iter().collect()
}

/// How many columns a character takes.
pub fn columns(c: char) -> usize {
    if c.is_ascii() || byte(c).is_some() || c == '\u{ad}' { 1 } else if libvt::is_regional(c) { 2 } else { bu_locale::wcwidth(c).max(0) as usize }
}

pub fn width(text: &str) -> usize {
    text.chars().map(columns).sum()
}

/// The start of a text that fits in so many columns.
pub fn first_columns(text: &str, most: usize) -> &str {
    let mut used = 0;
    let end = text.char_indices().find(|&(_, c)| {
        used += columns(c);
        used > most
    });
    end.map_or(text, |(at, _)| &text[..at])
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
    fn of(text: &'a str) -> Self { Self { rest: text, pairs: 0, pair: "", is_cut: false } }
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
            let own = if self.rest[marks..].starts_with('[') { marks / 2 * 2 } else { marks };
            if own > 0 {
                (self.rest, self.pairs, self.pair) = (&self.rest[own..], own.div_ceil(2), if marks == 1 { "#" } else { "##" });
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
    if parts.is_cut { 0 } else { width }
}

/// The start of a text that shows in so many columns.
pub fn styled_start(text: &str, most: usize) -> String {
    let (mut used, mut out) = (0, String::new());
    let mut after_mark = false;
    for (part, width) in Parts::of(text) {
        let styles = width == 0 && part.len() > 1;
        // A style and the marks right before it stay together.
        if used + width > most || used >= most && !(styles && after_mark) { break; }
        after_mark = part == "##";
        used += width;
        out.push_str(part);
    }
    out
}

/// The end of a text that shows in so many columns, and all styles before it.
pub fn styled_end(text: &str, most: usize) -> String {
    let skip = styled_width(text).saturating_sub(most);
    if skip == 0 { return text.to_owned(); }
    let mut before = 0;
    let mut out = String::new();
    for (part, width) in Parts::of(text) {
        if width == 0 && part.len() > 1 || before >= skip { out.push_str(part); }
        before += width;
    }
    out
}

/// Text from a program or a user for a name: controls and strange bytes are shown, and do nothing.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\0' if !rest.peek().is_some_and(|next| matches!(next, '0'..='7')) => out.push_str("\\0"),
            c if c.is_control() => escape_control(c, &mut out),
            c => match byte(c) { Some(byte) => out.push_str(&format!("\\{byte:03o}")), None => out.push(c) },
        }
    }
    out
}

pub fn escape_control(c: char, out: &mut String) {
    match c {
        '\t' => out.push_str("\\t"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        c => {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() { out.push_str(&format!("\\{byte:03o}")); }
        }
    }
}

/// A text for the output of a client. Control characters and strange bytes are octal numbers there, and
/// without UTF-8 any other character that is not ASCII is an underscore for each of its columns.
pub fn printable(text: &str, utf8: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match byte(c) {
            Some(byte) => out.extend(format!("\\{byte:03o}").bytes()),
            None if c.is_ascii_control() && !matches!(c, '\t' | '\n') => out.extend(format!("\\{:03o}", c as u32).bytes()),
            None if c == '\t' && !utf8 => out.push(b'_'),
            None if c.is_ascii() || utf8 => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            None => out.extend(std::iter::repeat_n(b'_', columns(c))),
        }
    }
    out
}

/// The same for an error, in which control characters are underscores too.
pub fn printable_error(text: &str, utf8: bool) -> Vec<u8> {
    if utf8 { return to_bytes(text); }
    let plain: String = text.chars().map(|c| if c.is_ascii_control() { '_' } else { c }).collect();
    printable(&plain, false)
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
    if text.starts_with('~') && quote.is_empty() { out.push('\\'); }
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' if quote == "\"" => out.push_str("\\\""),
            '$' if quote == "\"" && rest.peek().is_some_and(|&c| c == '{' || c == '_' || c.is_ascii_alphabetic()) => out.push_str("\\$"),
            c if c.is_ascii_control() => escape_control(c, &mut out),
            c => out.push(c),
        }
    }
    out + quote
}
