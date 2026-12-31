//! The parts of a message (RFC 2045 and 2046), encoded words in a header (RFC 2047), names of
//! files (RFC 2183 and 2231), and character sets.
//!
//! Everything here is a stranger's text. No part is unpacked twice, the parts have a limit, and each
//! byte is read once for every level that it is in.
use crate::{
    html,
    text::{self, is_named, lines, Parts},
};
use bu_locale::charset::{Charset, Decoder, Encoder, Error};
use std::{borrow::Cow, collections::BTreeMap};

/// How deep parts can be in parts, and how many a message can have. What is beyond that is one file.
const DEPTH: usize = 20;
const COUNT: usize = 1000;
/// How many encoded words a field can have.
const WORDS: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Encoding {
    None,
    Base64,
    Quoted,
    Unknown,
}

/// A part of a message, or the whole of one that has no parts.
pub struct Part<'a> {
    /// `2`, or `2.1` for the first part in it.
    pub number: String,
    /// The type, such as `text/plain`, in small letters.
    pub kind: String,
    /// The name of the file, as the sender wrote it.
    pub name: Option<String>,
    /// The sender wants it to be a file.
    is_attached: bool,
    charset: Option<Charset>,
    encoding: Encoding,
    fields: Vec<&'a [u8]>,
    body: &'a [u8],
    pub parts: Vec<Part<'a>>,
}
impl<'a> Part<'a> {
    pub fn of(message: &'a [u8]) -> Self {
        Self::new(Parts::of(message), String::new(), true, "text/plain", 0, &mut 0)
    }
    /// `number` is that of the message around it if this is one.
    fn new(all: Parts<'a>, number: String, is_message: bool, usual: &str, depth: usize, count: &mut usize) -> Self {
        *count += 1;
        let (mut kind, values) = parameters(&all.field("Content-Type").unwrap_or_default());
        if !kind.contains('/') {
            kind = usual.into();
        }
        let (place, more) = parameters(&all.field("Content-Disposition").unwrap_or_default());
        let encoding = all.field("Content-Transfer-Encoding").map(|name| parameters(&name).0);
        let encoding = match encoding.as_deref().unwrap_or_default() {
            "" | "7bit" | "8bit" | "binary" => Encoding::None,
            "base64" => Encoding::Base64,
            "quoted-printable" => Encoding::Quoted,
            _ => Encoding::Unknown,
        };
        let name = value(&more, "filename").or_else(|| value(&values, "name"));
        let mut part = Self {
            number,
            name: name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()),
            is_attached: place == "attachment",
            charset: value(&values, "charset").and_then(|name| Charset::parse(&name)),
            encoding,
            body: all.body,
            fields: all.fields,
            parts: Vec::new(),
            kind,
        };
        if depth < DEPTH && part.kind.starts_with("multipart/") {
            let usual = if part.kind == "multipart/digest" { "message/rfc822" } else { "text/plain" };
            let boundary = value(&values, "boundary").unwrap_or_default();
            for (body, place) in split(part.body, boundary.trim_end().as_bytes()).into_iter().zip(1..) {
                if *count >= COUNT {
                    part.parts.clear();
                    break;
                }
                let number = below(&part.number, place);
                part.parts.push(Self::new(Parts::of(body), number, false, usual, depth + 1, count));
            }
        } else if depth < DEPTH && *count < COUNT && part.is_message() && !is_message {
            let inner = Self::new(Parts::of(part.body), part.number.clone(), true, "text/plain", depth + 1, count);
            part.parts.push(inner);
        }
        if part.parts.is_empty() && is_message {
            part.number = below(&part.number, 1);
        }
        part
    }
    /// Another message, which RFC 2046 allows no encoding.
    fn is_message(&self) -> bool {
        self.kind == "message/rfc822" && self.encoding == Encoding::None
    }
    fn is_text(&self) -> bool {
        let is_report = matches!(&self.kind[..], "message/delivery-status" | "message/disposition-notification");
        let is_data = matches!(&self.kind[..], "text/calendar" | "text/vcard" | "text/x-vcard" | "text/directory");
        (self.kind.starts_with("text/") && !is_data || is_report) && self.encoding != Encoding::Unknown
    }
    /// It is to be saved, and not to be read with the message.
    fn is_file(&self) -> bool {
        self.is_attached || self.parts.is_empty() && !self.is_text()
    }
    /// The parts that are no box for others, in their order.
    pub fn leaves(&self) -> Vec<&Self> {
        match &self.parts[..] {
            [] => vec![self],
            // A message counts itself, and so do its parts.
            parts if self.is_message() => [vec![self], parts.iter().flat_map(Self::leaves).collect()].concat(),
            parts => parts.iter().flat_map(Self::leaves).collect(),
        }
    }
    /// The parts to save. Those of a message in the message go with it.
    pub fn files(&self) -> Vec<&Self> {
        match &self.parts[..] {
            parts if !parts.is_empty() && !self.is_message() => parts.iter().flat_map(Self::files).collect(),
            _ if self.is_file() || self.is_message() || self.name.is_some() => vec![self],
            _ => Vec::new(),
        }
    }
    /// What the part is once it is unpacked.
    pub fn content(&self) -> Cow<'a, [u8]> {
        match self.encoding {
            Encoding::Base64 => Cow::Owned(from_base64(self.body)),
            Encoding::Quoted => Cow::Owned(from_quoted(self.body)),
            Encoding::None | Encoding::Unknown => Cow::Borrowed(self.body),
        }
    }
    /// The content as text, if it is one.
    fn text(&self, columns: usize) -> Option<String> {
        if !self.is_text() || !self.parts.is_empty() {
            return None;
        }
        let content = self.content();
        let text = match self.charset {
            Some(Charset::Ascii) | None => guessed(&content),
            Some(set) => read(set, &content),
        };
        let text = text.replace("\r\n", "\n");
        Some(if self.kind == "text/html" { html::text(&text, columns) } else { text })
    }
    /// A name for the file that has nothing in it but a name.
    pub fn file_name(&self) -> String {
        let name = self.name.as_deref().unwrap_or_default();
        let last = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
        let mut name: String = last.chars().map(|c| if c.is_control() { '_' } else { c }).collect();
        if name.starts_with(['.', '-']) {
            name.replace_range(..1, "_");
        }
        // Most systems take 255 bytes, and a number has to fit too.
        while name.len() > 200 {
            name.pop();
        }
        match (name.is_empty(), self.is_message()) {
            (false, _) => name,
            (_, true) => format!("message-{}.eml", self.number),
            _ => format!("part-{}{}", self.number, crate::attach::ending(&self.kind)),
        }
    }
    /// `report.pdf, application/pdf, 1234 bytes`.
    pub fn told(&self) -> String {
        let name = self.name.as_ref().map(|name| format!("{}, ", one_line(name))).unwrap_or_default();
        let size = self.content().len();
        format!("{name}{}, {size} byte{}", one_line(&self.kind), if size == 1 { "" } else { "s" })
    }

    /// Write the part for a reader.
    fn show(&self, out: &mut String, look: &Look) {
        if self.is_file() {
            begin(out);
            out.push_str(&format!("[Part {}: {}]\n", self.number, self.told()));
            return;
        }
        if self.is_message() && !self.parts.is_empty() {
            begin(out);
            let Some(inner) = self.parts.first() else { return };
            for field in &inner.fields {
                if text::name(field).is_none_or(look.keeps) {
                    out.push_str(&decoded(field).unwrap_or_else(|| guessed(field)));
                }
            }
            return inner.show(out, look);
        }
        if self.kind == "multipart/alternative" {
            let is_blank = |part: &Self| part.parts.is_empty() && part.content().trim_ascii().is_empty();
            let fits = |part: &Self, fits: &dyn Fn(&str) -> bool| fits(&part.kind) && !part.is_file() && !is_blank(part);
            let best = |kind: &dyn Fn(&str) -> bool| self.parts.iter().position(|part| fits(part, kind));
            let best = best(&|kind| kind == "text/plain")
                .or_else(|| best(&|kind| kind.starts_with("multipart/")))
                .or_else(|| best(&|_| true));
            for (place, part) in self.parts.iter().enumerate() {
                if best == Some(place) {
                    part.show(out, look);
                    continue;
                }
                // Another form of the same text is no news, nor are its pictures. An invitation or a file is.
                let is_news = |file: &&&Self| file.is_file() && (file.is_attached || !file.kind.starts_with("image/"));
                part.files().iter().filter(is_news).for_each(|file| file.show(out, look));
            }
            return;
        }
        if !self.parts.is_empty() {
            return self.parts.iter().for_each(|part| part.show(out, look));
        }
        begin(out);
        let text = self.text(look.columns).unwrap_or_default();
        out.push_str(text.trim_end_matches('\n'));
        out.push('\n');
    }
}
/// An empty line before what comes next.
fn begin(out: &mut String) {
    if !out.is_empty() {
        out.push('\n');
    }
}
fn below(number: &str, place: usize) -> String {
    if number.is_empty() { place.to_string() } else { format!("{number}.{place}") }
}

/// How a reader sees messages.
pub struct Look<'a> {
    /// The character set of the terminal.
    pub set: Charset,
    pub columns: usize,
    /// Which fields of a message in the message are shown.
    pub keeps: &'a dyn Fn(&[u8]) -> bool,
}
/// The text of a message for a reader. Nothing means that it is shown as it came.
pub fn body(message: &[u8], look: &Look) -> Option<Vec<u8>> {
    let part = Part::of(message);
    let is_same = match part.charset {
        Some(Charset::Ascii) | None => true,
        Some(set) => set.name() == look.set.name(),
    };
    if part.kind == "text/plain" && part.encoding == Encoding::None && !part.is_attached && is_same {
        return None;
    }
    let mut out = String::new();
    part.show(&mut out, look);
    out.push('\n');
    Some(write(look.set, &out))
}
/// A field of a header for a reader.
pub fn field(field: &[u8], set: Charset) -> Cow<'_, [u8]> {
    decoded(field).map_or(Cow::Borrowed(field), |text| Cow::Owned(write(set, &text)))
}
/// The value of a field in one line, for a reader.
pub fn value_of(parts: &Parts, name: &str, set: Charset) -> Option<Vec<u8>> {
    let value = parts.field(name)?;
    Some(field(&value, set).into_owned())
}

/// Cut a body at the lines `--BOUNDARY`. What is before the first one is for programs without MIME.
fn split<'a>(body: &'a [u8], boundary: &[u8]) -> Vec<&'a [u8]> {
    let (mut all, mut start, mut at) = (Vec::new(), None, 0);
    if boundary.is_empty() {
        return all;
    }
    for line in lines(body) {
        let rest = line.strip_prefix(b"--").and_then(|line| line.strip_prefix(boundary)).map(<[u8]>::trim_ascii_end);
        if let Some(end @ (b"" | b"--")) = rest {
            if let Some(start) = start {
                // The line end before the boundary is a part of the boundary.
                let part = &body[start..at];
                let part = part.strip_suffix(b"\n").unwrap_or(part);
                all.push(part.strip_suffix(b"\r").unwrap_or(part));
            }
            if end == b"--" {
                return all;
            }
            start = Some(at + line.len());
        }
        at += line.len();
    }
    // The message was cut off.
    all.extend(start.map(|start| &body[start..]));
    all
}

type Values = Vec<(String, Vec<u8>)>;
/// The value of a field and its parameters: `text/plain; charset=utf-8`.
fn parameters(field: &[u8]) -> (String, Values) {
    let (mut all, mut one) = (Vec::new(), (Vec::new(), None));
    let (mut quoted, mut depth) = (false, 0u32);
    let mut bytes = field.iter().copied();
    while let Some(c) = bytes.next() {
        let has_value = one.1.is_some();
        let to = one.1.as_mut().unwrap_or(&mut one.0);
        match c {
            b'\\' if quoted => to.extend(bytes.next()),
            b'"' if depth == 0 => quoted = !quoted,
            _ if quoted => to.push(c),
            b'(' => depth += 1,
            b')' if depth > 0 => depth -= 1,
            _ if depth > 0 => (),
            b';' => all.push(std::mem::take(&mut one)),
            b'=' if !has_value && !all.is_empty() => one.1 = Some(Vec::new()),
            _ => to.push(c),
        }
    }
    all.push(one);
    let name = |name: &[u8]| String::from_utf8_lossy(name.trim_ascii()).to_ascii_lowercase();
    let mut all = all.into_iter();
    let first = all.next().map_or_else(String::new, |(first, _)| name(&first));
    (first, all.filter_map(|(key, value)| Some((name(&key), value?.trim_ascii().to_vec()))).collect())
}
/// A parameter, which can be cut in several (`name*0`), and can name its character set (`name*`).
fn value(all: &Values, wanted: &str) -> Option<String> {
    let (mut pieces, mut plain) = (BTreeMap::new(), None);
    for (name, value) in all {
        let Some(rest) = name.strip_prefix(wanted) else { continue };
        let (place, is_coded) = match rest.strip_suffix('*') {
            Some(place) => (place, true),
            None => (rest, false),
        };
        match place.strip_prefix('*').map(str::parse::<u32>) {
            Some(Ok(place)) => _ = pieces.entry(place).or_insert((is_coded, value)),
            None if place.is_empty() && is_coded => _ = pieces.insert(0, (true, value)),
            None if place.is_empty() => _ = plain.get_or_insert(value),
            _ => (),
        }
    }
    let mut set = None;
    let mut whole = Vec::new();
    for (wanted, (place, (is_coded, value))) in (0..).zip(pieces) {
        if place != wanted {
            break;
        }
        let mut rest = &value[..];
        let mut parts = value.splitn(3, |c| *c == b'\'');
        if let (0, true, Some(name), Some(_), Some(text)) = (place, is_coded, parts.next(), parts.next(), parts.next()) {
            set = Charset::parse(&String::from_utf8_lossy(name));
            rest = text;
        }
        if is_coded { hex(rest, b'%', &mut whole) } else { whole.extend_from_slice(rest) }
    }
    if whole.is_empty() {
        // Many programs write encoded words here, though RFC 2047 does not allow it.
        return plain.map(|value| decoded(value).unwrap_or_else(|| guessed(value)));
    }
    Some(set.map_or_else(|| guessed(&whole), |set| read(set, &whole)))
}
/// Undo `%20` or `=20`.
fn hex(text: &[u8], sign: u8, out: &mut Vec<u8>) {
    let mut rest = text;
    while let Some((c, more)) = rest.split_first() {
        let digit = |at: usize| more.get(at).and_then(|c| char::from(*c).to_digit(16));
        rest = more;
        match (digit(0), digit(1)) {
            (Some(high), Some(low)) if *c == sign => {
                out.push((high << 4 | low) as u8);
                rest = &more[2..];
            }
            _ => out.push(*c),
        }
    }
}
/// Whatever is no digit does not count, as RFC 2045 has it.
pub fn from_base64(text: &[u8]) -> Vec<u8> {
    let (mut bits, mut count) = (0u32, 0);
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 3);
    let mut rest = text;
    while let [c, more @ ..] = rest {
        // Four digits are three bytes.
        if let (0, Some(four)) = (count, rest.first_chunk::<4>()) {
            let [a, b, c, d] = four.map(|c| VALUES[usize::from(c)]);
            if a | b | c | d < 64 {
                out.extend([a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d]);
                rest = &rest[4..];
                continue;
            }
        }
        rest = more;
        let digit = VALUES[usize::from(*c)];
        if *c == b'=' {
            // Several encodings can follow each other.
            (bits, count) = (0, 0);
        }
        if digit == NONE {
            continue;
        }
        bits = bits << 6 | u32::from(digit);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}
const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// The value of each digit, and `NONE` for what is none.
const VALUES: [u8; 256] = {
    let mut values = [NONE; 256];
    let mut at = 0;
    while at < DIGITS.len() {
        values[DIGITS[at] as usize] = at as u8;
        at += 1;
    }
    values
};
const NONE: u8 = 0xff;
pub fn to_base64(bytes: &[u8], out: &mut Vec<u8>) {
    let digits = |a: u8, b: u8, c: u8| {
        let bits = u32::from_be_bytes([0, a, b, c]);
        [18, 12, 6, 0].map(|place| DIGITS[(bits >> place & 63) as usize])
    };
    let whole = bytes.chunks_exact(3);
    let rest = whole.remainder();
    whole.for_each(|part| out.extend(digits(part[0], part[1], part[2])));
    match *rest {
        [a] => out.extend([&digits(a, 0, 0)[..2], b"=="].concat()),
        [a, b] => out.extend([&digits(a, b, 0)[..3], b"="].concat()),
        _ => (),
    }
}
fn from_quoted(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for line in lines(text) {
        let whole = line.trim_ascii_end();
        // A line end that is not there: the line goes on.
        if let Some(line) = whole.strip_suffix(b"=") {
            hex(line, b'=', &mut out);
            continue;
        }
        hex(whole, b'=', &mut out);
        if line.ends_with(b"\r\n") {
            out.push(b'\r');
        }
        if line.ends_with(b"\n") {
            out.push(b'\n');
        }
    }
    out
}

/// Undo `=?UTF-8?Q?...?=` in a text. Nothing means that there is none.
pub fn decoded(text: &[u8]) -> Option<String> {
    let mut out = String::new();
    // Words of one character set are read together: a character can begin in one and end in the next.
    let mut held: Option<(Charset, Vec<u8>)> = None;
    let (mut done, mut at, mut count) = (0, 0, 0);
    while let Some(start) = text[at..].windows(2).position(|pair| pair == b"=?").map(|start| at + start) {
        let Some((set, bytes, length)) = word(&text[start..]) else {
            at = start + 2;
            continue;
        };
        count += 1;
        if count > WORDS {
            break;
        }
        let between = &text[done..start];
        let goes_on = held.is_some() && between.iter().all(u8::is_ascii_whitespace);
        if !goes_on || held.as_ref().is_some_and(|(known, _)| known.name() != set.name()) {
            out.push_str(&held.take().map_or_else(String::new, |(set, bytes)| one_line(&read(set, &bytes))));
        }
        if !goes_on {
            out.push_str(&guessed(between));
        }
        held.get_or_insert((set, Vec::new())).1.extend(bytes);
        at = start + length;
        done = at;
    }
    let (set, bytes) = held?;
    out.push_str(&one_line(&read(set, &bytes)));
    out.push_str(&guessed(&text[done..]));
    Some(out)
}
/// An encoded word at the start of a text, and how long it is.
fn word(text: &[u8]) -> Option<(Charset, Vec<u8>, usize)> {
    let mut parts = text[2..].splitn(4, |c| *c == b'?');
    let (set, how, coded, rest) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let is_word = |part: &[u8]| !part.iter().any(u8::is_ascii_whitespace);
    if rest.first() != Some(&b'=') || !is_word(set) || !is_word(coded) {
        return None;
    }
    // A language can come after the set: `utf-8*en`.
    let set = set.split(|c| *c == b'*').next()?;
    let bytes = match how {
        b"B" | b"b" => from_base64(coded),
        b"Q" | b"q" => {
            let blanks: Vec<u8> = coded.iter().map(|c| if *c == b'_' { b' ' } else { *c }).collect();
            let mut out = Vec::new();
            hex(&blanks, b'=', &mut out);
            out
        }
        _ => return None,
    };
    let set = Charset::parse(std::str::from_utf8(set).ok()?)?;
    Some((set, bytes, text.len() - rest.len() + 1))
}
/// Text that can begin no other field and no other line.
fn one_line(text: &str) -> String {
    text.chars().map(|c| if matches!(c, '\n' | '\r' | '\0') { ' ' } else { c }).collect()
}

/// Encode what is more than ASCII in a text that a header has. `set` is what it is written in.
pub fn encoded(text: &[u8], set: &str) -> Vec<u8> {
    // What only looks like an encoded word would be read as one.
    let is_word = |word: &&[u8]| !word.is_ascii() || word.starts_with(b"=?");
    let words: Vec<_> = text.split_inclusive(|c| *c == b' ').collect();
    let (Some(first), Some(last)) = (words.iter().position(|word| is_word(word)), words.iter().rposition(|word| is_word(word)))
    else {
        return text.to_vec();
    };
    let middle = words[first..=last].concat();
    let end = middle.trim_ascii_end().len();
    folded(&[&words[..first].concat(), coded(&middle[..end], set).as_bytes(), &middle[end..], &words[last + 1..].concat()].concat())
}
/// A line with an encoded word has no more than 76 characters. The name of the field is before the first one.
fn folded(value: &[u8]) -> Vec<u8> {
    let (mut out, mut width) = (Vec::with_capacity(value.len()), 16);
    for word in value.split_inclusive(|c| *c == b' ') {
        let size = word.trim_ascii_end().len();
        // A line of blanks would end the header.
        if width + size > 76 && size > 0 && out.ends_with(b" ") && !out.ends_with(b"  ") {
            out.insert(out.len() - 1, b'\n');
            width = 1;
        }
        out.extend_from_slice(word);
        width = word.iter().rposition(|c| *c == b'\n').map_or(width + word.len(), |at| word.len() - at);
    }
    out
}
/// `Zoë <zoe@example.org>` or `zoe@example.org (Zoë)`, with the name encoded.
pub fn encoded_address(address: &[u8], set: &str) -> Vec<u8> {
    if address.is_ascii() {
        return address.to_vec();
    }
    if let Some(at) = address.iter().rposition(|c| *c == b'<') {
        let (name, rest) = address.split_at(at);
        let mut plain = Vec::new();
        let mut bytes = name.trim_ascii().iter().copied();
        while let Some(c) = bytes.next() {
            match c {
                b'\\' => plain.extend(bytes.next()),
                b'"' => (),
                _ => plain.push(c),
            }
        }
        return if plain.is_ascii() { address.to_vec() } else { [coded(&plain, set).as_bytes(), b" ", rest].concat() };
    }
    let open = address.iter().position(|c| *c == b'(');
    if let (Some(open), Some(rest)) = (open, address.strip_suffix(b")")) {
        return [&address[..=open], coded(&rest[open + 1..], set).as_bytes(), b")"].concat();
    }
    address.to_vec()
}
/// The whole text in encoded words, each no longer than 75 characters, in lines of their own.
fn coded(text: &[u8], set: &str) -> String {
    let is_plain = |c: &u8| c.is_ascii_alphanumeric() || b"!*+-/".contains(c);
    let quoted = text.iter().filter(|c| !is_plain(c) && **c != b' ').count() * 2 + text.len();
    let is_quoted = quoted <= text.len() * 2;
    // The name of the field is in the first line too.
    let most = 60 - "=??Q??=".len() - set.len().min(40);
    let mut words = vec![(Vec::new(), 0)];
    // No character is cut. In a set of single bytes each one is a character.
    let characters: Vec<&[u8]> = match std::str::from_utf8(text) {
        Ok(text) => text.split_inclusive(|_| true).map(str::as_bytes).collect(),
        Err(_) => text.chunks(1).collect(),
    };
    for c in characters {
        let size = if is_quoted { c.iter().map(|c| if is_plain(c) || *c == b' ' { 1 } else { 3 }).sum() } else { c.len() };
        let most = if is_quoted { most } else { most / 4 * 3 };
        if words.last().is_some_and(|(_, used)| used + size > most) {
            words.push((Vec::new(), 0));
        }
        if let Some((word, used)) = words.last_mut() {
            word.extend_from_slice(c);
            *used += size;
        }
    }
    let word = |(word, _): &(Vec<u8>, usize)| {
        let word = match is_quoted {
            false => {
                let mut out = Vec::new();
                to_base64(word, &mut out);
                out.into_iter().map(char::from).collect::<String>()
            }
            true => word.iter().map(|c| match c {
                b' ' => "_".into(),
                c if is_plain(c) => char::from(*c).to_string(),
                c => format!("={c:02X}"),
            }).collect(),
        };
        format!("=?{set}?{}?{word}?=", if is_quoted { 'Q' } else { 'B' })
    };
    words.iter().map(word).collect::<Vec<_>>().join("\n ")
}

/// Text in a character set. What is no character becomes U+FFFD.
pub fn read(set: Charset, bytes: &[u8]) -> String {
    if let Charset::Utf8 = set {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let (set, mut at) = set.by_mark(bytes).unwrap_or((set, 0));
    let mut decoder = Decoder::new(set);
    let mut out = String::with_capacity(bytes.len());
    // The first character of a pair takes no bytes, and then the second one does.
    let mut stands = 0;
    while at < bytes.len() {
        let (c, length) = match decoder.next(&bytes[at..]) {
            Ok(found) => found,
            Err(Error::Invalid(length)) => (Some(char::REPLACEMENT_CHARACTER), length.max(1)),
            Err(Error::Short) => (Some(char::REPLACEMENT_CHARACTER), bytes.len() - at),
        };
        out.extend(c);
        stands = if length == 0 { stands + 1 } else { 0 };
        at += if stands > 2 { 1 } else { length };
    }
    out
}
/// Text whose set nobody names: UTF-8 if it is that, or else a character for each byte.
fn guessed(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(_) => bytes.iter().copied().map(char::from).collect(),
    }
}
/// Text in the set of the terminal, with `?` for what it does not have.
pub fn write(set: Charset, text: &str) -> Vec<u8> {
    if let Charset::Utf8 = set {
        return text.as_bytes().to_vec();
    }
    let mut encoder = Encoder::new(set);
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        if !encoder.push(c, &mut out) {
            encoder.push('?', &mut out);
        }
    }
    encoder.finish(&mut out);
    out
}

/// Whether a field can hold encoded words, and whether it is a list of addresses.
pub fn is_coded(field: &[u8]) -> Option<bool> {
    let is_one = |names: &[&str]| names.iter().any(|name| is_named(field, name.as_bytes()));
    let is_own = text::name(field).is_none_or(|name| name.get(..8).is_some_and(|start| start.eq_ignore_ascii_case(b"content-")));
    (!is_own).then(|| is_one(&["From", "To", "Cc", "Bcc", "Reply-To", "Sender", "Resent-From", "Resent-To", "Resent-Cc"]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: Look = Look { set: Charset::Utf8, columns: 80, keeps: &|name| !name.eq_ignore_ascii_case(b"Received") };
    fn shown(message: &str) -> String {
        body(message.as_bytes(), &LOOK).map_or("as it came".into(), |text| String::from_utf8(text).unwrap())
    }
    /// A message with most of what there is.
    const RICH: &str = "From a Mon Dec 28 09:15:00 2026
Subject: =?ISO-8859-1?Q?Caf=E9?= =?utf-8?B?IOKCrA==?= x
Content-Type: multipart/mixed; boundary=\"a b\" (a comment)

For programs without MIME
--a b
Content-Type: multipart/alternative; boundary=c

--c
Content-Type: text/plain; charset=iso-8859-1
Content-Transfer-Encoding: quoted-printable

Caf=E9 is=
 open  \t
--c
Content-Type: text/html

<p>Caf&eacute; is <b>open</b>
--c
Content-Type: text/calendar; name=when.ics

BEGIN
--c--
--a b
Content-Type: application/pdf; name=\"old\"
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename*0*=UTF-8''r%C3%A9; filename*1=\"port.pdf\"

JVBE Ri0x
LjQ=
--a b
Content-Type: message/rfc822

Received: x
Subject: =?utf-8?q?inner=0Afield?=
Content-Type: multipart/digest; boundary=d

--d

Subject: deep

deep text
--d--
--a b
Content-Type: text/x-odd
Content-Transfer-Encoding: x-odd

?
--a b--
no part
";

    #[test]
    fn a_message_is_read_by_its_parts() {
        let wanted = "Café is open

[Part 1.3: when.ics, text/calendar, 5 bytes]

[Part 2: réport.pdf, application/pdf, 8 bytes]

Subject: inner field
Content-Type: multipart/digest; boundary=d

Subject: deep

deep text

[Part 4: text/x-odd, 1 byte]

";
        assert_eq!(shown(RICH), wanted);
        let part = Part::of(RICH.as_bytes());
        let numbers: Vec<_> = part.leaves().iter().map(|part| part.number.clone()).collect();
        assert_eq!(numbers, ["1.1", "1.2", "1.3", "2", "3", "3.1", "3.1.1", "4"]);
        let files: Vec<_> = part.files().iter().map(|part| part.file_name()).collect();
        assert_eq!(files, ["when.ics", "réport.pdf", "message-3.eml", "part-4"]);
        assert_eq!(&*part.files()[1].content(), b"%PDF-1.4");
    }
    #[test]
    fn a_plain_message_stays_as_it_came() {
        for head in ["", "Content-Type: text/plain; charset=us-ascii\nContent-Transfer-Encoding: 8bit\n", "Content-Type: text\n"] {
            assert_eq!(shown(&format!("Subject: x\n{head}\n caf\u{e9} \n\n")), "as it came");
        }
        let koi = b"Content-Type: text/plain; charset=koi8-r\n\n\xf0\xd2\xc9\xd7\xc5\xd4\n";
        assert_eq!(body(koi, &LOOK).unwrap(), "Привет\n\n".as_bytes());
        // A terminal without these letters.
        let latin = Look { set: Charset::parse("ISO-8859-1").unwrap(), ..LOOK };
        assert_eq!(body(koi, &latin).unwrap(), b"??????\n\n");
        assert_eq!(shown("Content-Type: text/html\n\n<b>x</b>"), "x\n\n");
    }
    #[test]
    fn the_name_of_a_file_is_only_a_name() {
        for (given, wanted) in [
            ("../../etc/passwd", "passwd"),
            ("C:\\\\x\\\\y.exe", "y.exe"),
            (".profile", "_profile"),
            ("-rf", "_rf"),
            ("..", "_."),
            ("a/", "part-1.pdf"),
            ("a\u{1b}[2Jb", "a_[2Jb"),
        ] {
            let message = format!("Content-Type: application/pdf; name=\"{given}\"\n\n");
            assert_eq!(Part::of(message.as_bytes()).file_name(), wanted);
        }
        let long = format!("Content-Type: x/y; name={}\n\n", "é".repeat(300));
        assert_eq!(Part::of(long.as_bytes()).file_name().len(), 200);
    }
    #[test]
    fn what_is_encoded_can_be_read() {
        for text in [
            "plain", "Zoë", "one Zoë two", "日本語の件名はとても長いので、いくつかの語に分けなければなりません。それは確かです。",
            "a =?utf-8?Q?no?= word", "Grüße an alle, die das lesen, und an die, die es nicht lesen, mit = und _ und ?",
        ] {
            let coded = encoded(text.as_bytes(), "UTF-8");
            assert!(coded.is_ascii() && coded.split(|c| *c == b'\n').all(|line| line.len() <= 76), "{coded:?}");
            let coded = text::unfolded(&coded);
            assert_eq!(decoded(&coded).unwrap_or(String::from_utf8(coded).unwrap()), text);
        }
        let address = |text: &str| String::from_utf8(encoded_address(text.as_bytes(), "UTF-8")).unwrap();
        assert_eq!(address("\"Zoë, A\" <zoe@x>"), "=?UTF-8?Q?Zo=C3=AB=2C_A?= <zoe@x>");
        assert_eq!(address("zoe@x (Zoë)"), "zoe@x (=?UTF-8?Q?Zo=C3=AB?=)");
        assert_eq!(address("\"A, B\" <a@x>"), "\"A, B\" <a@x>");
        // A character that is cut between two words, and words that are none.
        assert_eq!(decoded(b"=?utf-8?Q?=C3?=\n =?utf-8*en?Q?=AB?= =?x?=").unwrap(), "ë =?x?=");
        assert_eq!(decoded(b"=?utf-8?X?a?= =?none?Q?a?= =?utf-8?Q?a b?="), None);
        for size in 0..5 {
            let bytes = &b"\xff\0abc"[..size];
            let mut coded = b"  ".to_vec();
            to_base64(bytes, &mut coded);
            coded.insert(4.min(coded.len()), b'\n');
            assert_eq!(from_base64(&coded), bytes);
        }
    }
    /// Whatever a message has in it, reading it ends soon, with a bounded memory.
    #[test]
    fn damaged_messages_are_read() {
        let deep: String = (0..30).map(|n| format!("Content-Type: multipart/mixed; boundary=b{n}\n\n--b{n}\n")).collect();
        let many = format!("Content-Type: multipart/mixed; boundary=b\n\n{}", "--b\n\nx\n".repeat(20));
        let words = format!("Subject: {}\n\n", "=?utf-7?Q?+AGE?= ".repeat(20));
        let page = "Content-Type: text/html\n\n<a href='x' b=<p>&#x41;<!-- --><script></script>".to_owned();
        let good: Vec<Vec<u8>> = [RICH, &deep, &many, &words, &page].map(|text| text.as_bytes().to_vec()).to_vec();
        bu_damage::run("mail", 1000, 8 << 20, &good, |bytes| {
            let look = Look { set: Charset::parse("ISO-2022-JP").unwrap(), ..LOOK };
            let parts = Parts::of(bytes);
            let _ = (body(bytes, &look), value_of(&parts, "Subject", look.set));
            for part in Part::of(bytes).files() {
                assert!(!part.file_name().contains('/'));
            }
        });
        let start = std::time::Instant::now();
        for text in ["<", "<a ", "&", "=?", "=?a?Q?", "</", "<script>", "a;b=\"", "--b\n", "=?utf-7?Q?+AGE?= "] {
            let text = text.repeat(1 << 17);
            for head in ["Content-Type: text/html", "Content-Type: multipart/mixed; boundary=b", "Subject: "] {
                let _ = body(format!("{head}\n\n{text}").as_bytes(), &LOOK);
            }
            let _ = (decoded(text.as_bytes()), parameters(text.as_bytes()));
        }
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
