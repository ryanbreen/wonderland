//! Read the lines of a pattern file.
use super::{
    run, strength, Amount, Clock, Entry, Flags, Kind, Line, Order, Patterns, Place, Pointer, Value,
    MESSAGE_LIMIT,
};

type Parsed<T> = Result<T, String>;

/// Give what the pattern file says to `patterns`, and tell if all of it is sound.
pub fn file(
    patterns: &mut Patterns,
    index: usize,
    name: &[u8],
    text: &[u8],
    warn: &mut dyn FnMut(String),
) -> bool {
    let shown = String::from_utf8_lossy(name).into_owned();
    let mut sound = true;
    let mut current: Option<Entry> = None;
    // Lines below a wrong pattern have nowhere to go.
    let mut lost = false;
    for (number, line) in text.split(|&b| b == b'\n').enumerate() {
        if is_comment(line) {
            continue;
        }
        let number = number + 1;
        let mut note = |text: String| warn(format!("{shown}, {number}: Warning: {text}"));
        let result = match line.strip_prefix(b"!:") {
            Some(extra) => match current.as_mut().and_then(|entry| entry.lines.last_mut()) {
                Some(last) => annotate(last, extra),
                None => Err(format!("no pattern for `{}'", lossy(line))),
            },
            None if levels(line.trim_ascii_start()) == 0 => {
                finish(patterns, current.take());
                let first = self::line(number, line, &mut note);
                lost = first.is_err();
                first.map(|first| {
                    current = Some(Entry {
                        file: index,
                        lines: vec![first],
                        strength: 0,
                        text: false,
                    });
                })
            }
            None if lost => continue,
            None => below(current.as_mut(), number, line, &mut note),
        };
        if let Err(problem) = result {
            sound = false;
            note(problem);
        }
    }
    finish(patterns, current);
    sound
}

pub fn is_comment(line: &[u8]) -> bool {
    let line = line.trim_ascii_start();
    line.is_empty() || line[0] == b'#'
}

fn below(
    entry: Option<&mut Entry>,
    number: usize,
    text: &[u8],
    note: &mut dyn FnMut(String),
) -> Parsed<()> {
    let line = line(number, text, note)?;
    let Some(entry) = entry else {
        return Err("no pattern at level 0 comes before this one".into());
    };
    if line.kind == Kind::Name {
        return Err("a `name' can only be at level 0".into());
    }
    let above = entry.lines[entry.lines.len() - 1].level;
    if line.level > above + 1 {
        note(format!("level {} follows level {above}", line.level));
    }
    entry.lines.push(line);
    Ok(())
}

fn finish(patterns: &mut Patterns, entry: Option<Entry>) {
    let Some(mut entry) = entry else { return };
    let first = &entry.lines[0];
    entry.strength = strength(first);
    let readable = |bytes: &[u8]| bytes.iter().all(|&b| run::is_plain(b));
    entry.text = !first.flags.binary
        && (first.flags.text
            || matches!(first.kind, Kind::Regex | Kind::Search)
                && !matches!(&first.value, Value::Bytes(b) if !readable(b)));
    match first.kind {
        Kind::Name => patterns.named.push(entry),
        _ => patterns.entries.push(entry),
    }
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn word(bytes: &[u8]) -> (&[u8], &[u8]) {
    let bytes = bytes.trim_ascii_start();
    let end = bytes.iter().position(u8::is_ascii_whitespace);
    bytes.split_at(end.unwrap_or(bytes.len()))
}

/// `!:mime`, `!:ext`, `!:apple`, and `!:strength` add to the line before them.
fn annotate(line: &mut Line, extra: &[u8]) -> Parsed<()> {
    let (name, rest) = word(extra);
    let (value, _) = word(rest);
    if name == b"strength" && extra.starts_with(name) {
        let rest = rest.trim_ascii();
        let Some((&operator, rest)) = rest.split_first() else {
            return Ok(());
        };
        if !b"+-*/".contains(&operator) {
            return Err(format!("unknown strength operator `{}'", operator as char));
        }
        let (factor, _) = number(rest).ok_or("a strength needs a number")?;
        if factor > 255 {
            return Err(format!("the strength factor `{factor}' is over 255"));
        }
        if line.strength.is_some() {
            return Err("the pattern already has a strength".into());
        }
        line.strength = Some((operator, factor));
        return Ok(());
    }
    let (kind, place) = match name {
        b"mime" => ("MIME type", &mut line.mime),
        b"ext" => ("list of extensions", &mut line.extensions),
        b"apple" => ("creator and type", &mut line.apple),
        _ => return Err(format!("unknown entry `!:{}'", lossy(extra))),
    };
    if line.message.is_empty() {
        return Err(format!("a {kind} needs a line with a message"));
    }
    if !place.is_empty() {
        let old = lossy(place);
        return Err(format!("the line already has the {kind} `{old}'"));
    }
    *place = value.to_vec();
    Ok(())
}

fn levels(text: &[u8]) -> usize {
    text.iter().take_while(|&&b| b == b'>').count()
}

fn line(number: usize, text: &[u8], note: &mut dyn FnMut(String)) -> Parsed<Line> {
    let text = text.trim_ascii_start();
    let level = levels(text);
    let (place, rest) =
        place(&text[level..]).ok_or_else(|| format!("offset `{}' invalid", lossy(text)))?;
    let rest = rest.trim_ascii_start();
    let invalid = || format!("type `{}' invalid", lossy(rest));
    let (kind, unsigned, length) = kind(rest).ok_or_else(invalid)?;
    let mut line = Line {
        number,
        level,
        place,
        kind,
        type_name: lossy(&rest[..length]),
        unsigned,
        flags: Flags::default(),
        range: 0,
        prefix: (1, Order::Big, false),
        from_entry: false,
        mask: None,
        operator: b'=',
        value: Value::None,
        regex: None,
        joined: false,
        message: Vec::new(),
        mime: Vec::new(),
        apple: Vec::new(),
        extensions: Vec::new(),
        strength: None,
    };
    let mut rest = &rest[length..];
    if kind.is_text() || kind == Kind::Indirect {
        if let Some(modifiers) = rest.strip_prefix(b"/") {
            rest = line.modify(modifiers)?;
        }
    } else if kind.width().is_some() {
        if let Some((&operator, after)) = rest.split_first() {
            if b"&|^+-*/%".contains(&operator) {
                let unreadable = || format!("unreadable number `{}'", lossy(after));
                let (mask, after) = self::number(after).ok_or_else(unreadable)?;
                line.mask = Some((operator, mask));
                rest = after;
            }
        }
    }
    if rest.first().is_some_and(|b| !b.is_ascii_whitespace()) {
        return Err(invalid());
    }
    let rest = line.compare(rest.trim_ascii_start())?;
    let mut message = rest.trim_ascii_start();
    if let Some(after) = message.strip_prefix(br"\b") {
        (line.joined, message) = (true, after);
    }
    if message.len() > MESSAGE_LIMIT {
        message = &message[..MESSAGE_LIMIT];
        note(format!("message `{}' cut", lossy(message)));
    }
    line.message = message.to_vec();
    run::check(&line.message, kind).map_err(|problem| {
        let (kind, message) = (&line.type_name, lossy(message));
        format!("{problem} for `{kind}' in the message `{message}'")
    })?;
    Ok(line)
}

impl Line {
    fn modify<'a>(&mut self, modifiers: &'a [u8]) -> Parsed<&'a [u8]> {
        let mut rest = modifiers;
        while let Some((&b, after)) = rest.split_first() {
            if b.is_ascii_whitespace() {
                break;
            }
            let from_here = std::mem::replace(&mut rest, after);
            let counted = self.kind == Kind::Counted;
            let flags = &mut self.flags;
            match b {
                b'/' => {}
                b'r' if self.kind == Kind::Indirect => self.from_entry = true,
                _ if self.kind == Kind::Indirect => {
                    return Err(format!("indirect modifier `{}' invalid", b as char))
                }
                b'0'..=b'9' => {
                    let (range, after) = number(from_here).expect("a digit starts a number");
                    self.range = usize::try_from(range).unwrap_or(usize::MAX);
                    rest = after;
                }
                b'B' if counted => self.prefix.0 = 1,
                b'H' if counted => (self.prefix.0, self.prefix.1) = (2, Order::Big),
                b'h' if counted => (self.prefix.0, self.prefix.1) = (2, Order::Little),
                b'L' if counted => (self.prefix.0, self.prefix.1) = (4, Order::Big),
                b'l' if counted => (self.prefix.0, self.prefix.1) = (4, Order::Little),
                b'J' if counted => self.prefix.2 = true,
                b'l' if self.kind == Kind::Regex => flags.lines = true,
                b's' if matches!(self.kind, Kind::Regex | Kind::Search) => flags.start = true,
                b'W' => flags.compact = true,
                b'w' => flags.optional = true,
                b'c' => flags.lower = true,
                b'C' => flags.upper = true,
                b't' => flags.text = true,
                b'b' => flags.binary = true,
                b'T' => flags.trim = true,
                b'f' => flags.word = true,
                _ => return Err(format!("string modifier `{}' invalid", b as char)),
            }
        }
        Ok(rest)
    }

    /// The operator and the value.
    fn compare<'a>(&mut self, text: &'a [u8]) -> Parsed<&'a [u8]> {
        let any =
            matches!(text, [b'x', rest @ ..] if rest.first().is_none_or(u8::is_ascii_whitespace));
        if matches!(self.kind, Kind::Name | Kind::Use) {
            let (name, rest) = string(text);
            if name.is_empty() {
                return Err(format!("`{}' needs a name", self.type_name));
            }
            self.value = Value::Bytes(name);
            return Ok(rest);
        }
        if any {
            self.operator = b'x';
            return Ok(&text[1..]);
        }
        if matches!(self.kind, Kind::Default | Kind::Clear | Kind::Indirect) {
            return Err(format!("`{}' only takes the test x", self.type_name));
        }
        let mut rest = text;
        if let Some((&operator, after)) = text.split_first() {
            if b"=<>!&^".contains(&operator) {
                self.operator = operator;
                rest = after;
                if let Some(after) = rest.strip_prefix(b"=").filter(|_| operator != b'!') {
                    if matches!(operator, b'<' | b'>') {
                        return Err(format!("the test `{}=' is not supported", operator as char));
                    }
                    rest = after;
                }
            }
        }
        if self.kind.is_text() || matches!(self.kind, Kind::Guid(_)) {
            let (value, rest) = string(rest);
            if self.kind == Kind::Regex {
                self.regex = Some(self.expression(&value)?);
            }
            self.value = Value::Bytes(match self.kind {
                Kind::Guid(_) => value.to_ascii_uppercase(),
                _ => value,
            });
            return Ok(rest);
        }
        let unreadable = || format!("unreadable number `{}'", lossy(rest));
        if let Kind::Float(..) = self.kind {
            let (value, after) = float(rest).ok_or_else(unreadable)?;
            self.value = Value::Float(value);
            return Ok(after);
        }
        let (value, after) = number(rest).ok_or_else(unreadable)?;
        let bits = 8 * self.kind.width().unwrap_or(8);
        if bits < 64 && value >> bits != 0 && (value as i64) >> (bits - 1) != -1 {
            let kind = &self.type_name;
            return Err(format!("the value {value:#x} is too large for `{kind}'"));
        }
        self.value = Value::Number(run::extend(value, bits / 8, self.unsigned));
        // The size letters of C can follow, as in 10UL.
        let after = after
            .strip_prefix(b"u")
            .or(after.strip_prefix(b"U"))
            .unwrap_or(after);
        Ok(match after {
            [b'c' | b'C' | b'h' | b'H' | b'l' | b'L' | b's' | b'S', rest @ ..] => rest,
            _ => after,
        })
    }

    fn expression(&self, pattern: &[u8]) -> Parsed<bu_regex::Regex> {
        let shown = lossy(pattern);
        if !pattern.iter().all(|&b| run::is_plain(b)) {
            return Err(format!(
                "regex `{shown}' has characters other than ASCII text"
            ));
        }
        let options = bu_regex::Options {
            icase: self.flags.lower || self.flags.upper,
            newline: true,
            ..Default::default()
        };
        bu_regex::Regex::new_bytes(pattern, options)
            .map_err(|problem| format!("regex `{shown}': {problem}"))
    }
}

/// A number in C form: decimal, octal after 0, or hexadecimal after 0x.
fn number(text: &[u8]) -> Option<(u64, &[u8])> {
    let text = text.trim_ascii_start();
    let (negative, digits) = match text {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, text),
    };
    let (base, digits) = match digits {
        [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit() => (16, &digits[2..]),
        [b'0', ..] => (8, digits),
        _ => (10, digits),
    };
    let mut value = 0u64;
    let mut length = 0;
    for digit in digits.iter().map_while(|&b| (b as char).to_digit(base)) {
        let next = value.checked_mul(base.into());
        value = next
            .and_then(|n| n.checked_add(digit.into()))
            .unwrap_or(u64::MAX);
        length += 1;
    }
    let value = if negative {
        value.wrapping_neg()
    } else {
        value
    };
    (length > 0).then_some((value, &digits[length..]))
}

fn float(text: &[u8]) -> Option<(f64, &[u8])> {
    let text = text.trim_ascii_start();
    let end = text.iter().position(u8::is_ascii_whitespace);
    let word = std::str::from_utf8(&text[..end.unwrap_or(text.len())]).ok()?;
    // The longest start that reads as a number.
    (1..=word.len()).rev().find_map(|end| {
        let value = word.get(..end)?.parse().ok()?;
        Some((value, &text[end..]))
    })
}

/// Characters to the next blank, with the escapes of C. Any other character
/// after a backslash stands for itself.
fn string(text: &[u8]) -> (Vec<u8>, &[u8]) {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((&b, after)) = rest.split_first() {
        if b.is_ascii_whitespace() {
            break;
        }
        rest = after;
        if b != b'\\' {
            out.push(b);
            continue;
        }
        let Some((&b, after)) = rest.split_first() else {
            out.push(b'\\');
            break;
        };
        rest = after;
        let digits = |base, most, text: &[u8]| {
            let digits = text.iter().take(most);
            let digits = digits.map_while(|&b| (b as char).to_digit(base));
            digits.fold((0u32, 0), |(n, len), digit| (n * base + digit, len + 1))
        };
        out.push(match b {
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 11,
            b'0'..=b'7' => {
                let (value, length) = digits(8, 2, rest);
                rest = &rest[length..];
                ((u32::from(b - b'0') << (3 * length)) + value) as u8
            }
            b'x' => {
                let (value, length) = digits(16, 2, rest);
                rest = &rest[length..];
                if length == 0 {
                    b'x'
                } else {
                    value as u8
                }
            }
            _ => b,
        });
    }
    (out, rest)
}

/// An offset, and the text after it.
fn place(text: &[u8]) -> Option<(Place, &[u8])> {
    let (relative, text) = match text.strip_prefix(b"&") {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let Some(inner) = text.strip_prefix(b"(") else {
        let from_end = !relative && text.starts_with(b"-");
        let (offset, rest) = number(text)?;
        let place = Place {
            offset: offset as i64,
            from_end,
            relative,
            pointer: None,
        };
        return Some((place, rest));
    };
    let mut pointer = Pointer {
        relative: false,
        letter: b'l',
        signed: false,
        change: None,
    };
    let mut rest = inner;
    if let Some(after) = rest.strip_prefix(b"&") {
        (pointer.relative, rest) = (true, after);
    }
    let (offset, after) = number(rest)?;
    rest = after;
    if let [mark @ (b'.' | b','), letter, after @ ..] = rest {
        if !b"bBcCeEfFgGhHiIlLmoqQsS".contains(letter) {
            return None;
        }
        (pointer.signed, pointer.letter) = (*mark == b',', *letter);
        rest = after;
    }
    if let [operator @ (b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^'), after @ ..] = rest {
        let amount = match after.strip_prefix(b"(") {
            Some(after) => {
                let (n, after) = number(after)?;
                rest = after.strip_prefix(b")")?;
                Amount::At(n as i64)
            }
            None => {
                let (n, after) = number(after)?;
                rest = after;
                Amount::Number(n as i64)
            }
        };
        pointer.change = Some((*operator, amount));
    }
    let place = Place {
        offset: offset as i64,
        from_end: false,
        relative,
        pointer: Some(pointer),
    };
    Some((place, rest.strip_prefix(b")")?))
}

/// The type, whether it is unsigned, and the length of its name.
fn kind(text: &[u8]) -> Option<(Kind, bool, usize)> {
    let length = text
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    let name = std::str::from_utf8(&text[..length]).ok()?;
    if let Some(kind) = named(name) {
        return Some((kind, false, length));
    }
    if let Some(kind) = name.strip_prefix('u').and_then(named) {
        return Some((kind, true, length));
    }
    // The names of the Single UNIX Specification.
    let width = match name.get(1..)? {
        "C" | "1" => 1,
        "S" | "2" => 2,
        "I" | "L" | "4" => 4,
        "Q" | "8" => 8,
        _ => return None,
    };
    let kind = Kind::Integer(width, Order::Native);
    match &name[..1] {
        "d" => Some((kind, false, length)),
        "u" => Some((kind, true, length)),
        _ => None,
    }
}

fn named(name: &str) -> Option<Kind> {
    Some(match name {
        "byte" => Kind::Integer(1, Order::Native),
        "string" | "s" => Kind::Text,
        "pstring" => Kind::Counted,
        "bestring16" => Kind::Text16(Order::Big),
        "lestring16" => Kind::Text16(Order::Little),
        "regex" => Kind::Regex,
        "search" => Kind::Search,
        "octal" => Kind::Octal,
        "offset" => Kind::Offset,
        "default" => Kind::Default,
        "clear" => Kind::Clear,
        "name" => Kind::Name,
        "use" => Kind::Use,
        "indirect" => Kind::Indirect,
        _ => {
            let (order, name) = match name.get(..2) {
                Some("le") => (Order::Little, &name[2..]),
                Some("be") => (Order::Big, &name[2..]),
                Some("me") => (Order::Middle, &name[2..]),
                _ => (Order::Native, name),
            };
            let kind = match name {
                "long" => Kind::Integer(4, order),
                "date" => Kind::Date(4, order, Clock::Utc),
                "ldate" => Kind::Date(4, order, Clock::Local),
                // The middle order only has these.
                _ if order == Order::Middle => return None,
                "short" => Kind::Integer(2, order),
                "quad" => Kind::Integer(8, order),
                "float" => Kind::Float(4, order),
                "double" => Kind::Float(8, order),
                "qdate" => Kind::Date(8, order, Clock::Utc),
                "qldate" => Kind::Date(8, order, Clock::Local),
                "qwdate" => Kind::Date(8, order, Clock::Windows),
                "msdosdate" => Kind::DosDate(order),
                "msdostime" => Kind::DosTime(order),
                "guid" => Kind::Guid(order),
                "id3" if order != Order::Native => Kind::Id3(order),
                _ => return None,
            };
            return Some(kind);
        }
    })
}
