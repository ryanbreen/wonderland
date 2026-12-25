//! Find the references in a document as it arrives: the attributes of HTML
//! that hold one, and the url(...) and @import of style sheets. Only an
//! unfinished token is held back, so the size of a page does not limit the
//! scan.
use super::letters::{Letters, Shift};
use std::io::{self, Write};

// Longer than any reference the URL parser accepts, with room for the
// white space around it.
const HELD: usize = 16 * 1024;
const REFERENCE: usize = 8192;

/// The elements whose content is text, where `<!--` starts no comment.
const RAW: [&str; 4] = ["script", "style", "textarea", "title"];

/// The elements and attributes with a reference, and whether the page needs
/// what it leads to.
const PLACES: &[(&str, &[&str], bool)] = &[
    ("a", &["href"], false),
    ("applet", &["code"], true),
    ("area", &["href"], false),
    ("audio", &["src"], true),
    ("bgsound", &["src"], true),
    ("body", &["background"], true),
    ("embed", &["src"], true),
    ("fig", &["src"], true),
    // Converted, and never followed.
    ("form", &["action"], false),
    ("frame", &["src"], true),
    ("iframe", &["src"], true),
    ("img", &["src", "lowsrc", "srcset"], true),
    ("input", &["src"], true),
    ("layer", &["src"], true),
    // Its rel says more.
    ("link", &["href"], false),
    ("object", &["data"], true),
    ("overlay", &["src"], true),
    ("script", &["src"], true),
    ("source", &["src", "srcset"], true),
    ("table", &["background"], true),
    ("td", &["background"], true),
    ("th", &["background"], true),
    ("video", &["poster", "src"], true),
];

/// Where in a document the scan is.
#[derive(Clone, Copy, Default, PartialEq)]
enum Place {
    #[default]
    Text,
    /// Inside a tag, before an attribute.
    Tag,
    /// In a value that is too long to hold, up to this quote.
    Value(u8),
    /// Up to the end tag of this element.
    Raw(&'static str),
    /// A style sheet, to its end.
    Css,
    Comment,
    CssComment,
}

/// Where a reference stands in its document, without any quotes.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub start: usize,
    pub end: usize,
    /// The reference alone, where the mark has more than it.
    pub from: usize,
    pub to: usize,
    /// A new value here needs no quotes of its own.
    pub quoted: bool,
    /// It is in an attribute between apostrophes, which can hold more than it.
    pub single: bool,
    /// In a style sheet itself, which has no HTML references.
    pub css: bool,
    /// The page needs it to be shown: an image, a style sheet, or the like.
    pub inline: bool,
    /// The element, or nothing for a style.
    pub tag: &'static str,
    /// The seconds before a refresh, where the mark has them too.
    pub wait: Option<u64>,
}

/// What the attributes of a tag say together.
#[derive(Default)]
struct Tag {
    name: Vec<u8>,
    /// How many references came before it, and whether its rel names something
    /// that the page needs.
    first: usize,
    needed: bool,
    /// The http-equiv or the name of a meta, and its content with the place.
    kind: Vec<u8>,
    content: Option<(Vec<u8>, Mark)>,
}

#[derive(Default)]
pub(super) struct Links {
    /// The place of `tail` in the document.
    offset: usize,
    tail: Vec<u8>,
    place: Place,
    tag: Tag,
    /// The attribute has apostrophes around it.
    single: bool,
    /// The encoding of the document.
    pub letters: Letters,
    /// The rest of the document has its characters of two bytes marked, up to the
    /// end of `tail`.
    shift: Option<Shift>,
    /// Comments end as SGML has it, with --strict-comments.
    strict: bool,
    /// A meta asks robots to follow nothing.
    pub closed: bool,
    /// The first base href in the document.
    pub base: Option<Vec<u8>>,
    pub base_mark: Option<Mark>,
    pub found: Vec<Box<[u8]>>,
    /// One for each of `found`.
    pub marks: Vec<Mark>,
}

fn same(name: &[u8], word: &str) -> bool {
    name.eq_ignore_ascii_case(word.as_bytes())
}
/// The length of a declaration, in which each `--` starts or ends a comment,
/// and a `>` outside of these ends the declaration.
fn declaration(text: &[u8]) -> Option<usize> {
    let mut comment = false;
    let mut at = 2;
    loop {
        match text.get(at)? {
            b'-' if text.get(at + 1)? == &b'-' => {
                comment = !comment;
                at += 2;
            }
            b'>' if !comment => return Some(at + 1),
            _ => at += 1,
        }
    }
}
fn position(text: &[u8], word: &[u8]) -> Option<usize> {
    text.windows(word.len())
        .position(|part| part.eq_ignore_ascii_case(word))
}

impl Links {
    /// Scan a page. Comments end as SGML has it if `strict` is set.
    pub fn page(strict: bool) -> Self {
        Self {
            strict,
            ..Self::default()
        }
    }
    /// Scan a style sheet.
    pub fn css() -> Self {
        Self {
            place: Place::Css,
            ..Self::default()
        }
    }

    /// Match what a document that ends here leaves undecided.
    pub fn finish(&mut self) {
        self.scan(true);
    }

    fn scan(&mut self, last: bool) {
        let mut page = std::mem::take(&mut self.tail);
        let mut at = 0;
        while at < page.len() {
            // A meta can have named the encoding.
            if self.shift.is_none() && self.letters.shifts() {
                let shift = self.shift.insert(Shift::default());
                shift.mark(&mut page[at..], true);
            }
            let last = last || page.len() - at >= HELD;
            match self.token(&page[at..], last) {
                Some(used) => {
                    at += used;
                    self.offset += used;
                }
                None => break,
            }
        }
        self.tail = page[at..].to_vec();
    }

    /// Consume one token, or wait when later bytes could change it.
    fn token(&mut self, page: &[u8], last: bool) -> Option<usize> {
        match self.place {
            Place::Text => match page.iter().position(|b| *b == b'<') {
                Some(0) => self.markup(page, last),
                next => Some(next.unwrap_or(page.len())),
            },
            Place::Comment => {
                let next = page.iter().position(|b| *b == b'-').unwrap_or(page.len());
                if next > 0 {
                    return Some(next);
                }
                if page.len() < 4 && !last {
                    return None;
                }
                let mut ends = [b"-->".as_slice(), b"--!>"].into_iter();
                let end = ends.find(|end| page.starts_with(end));
                if end.is_some() {
                    self.place = Place::Text;
                }
                Some(end.map_or(1, <[u8]>::len))
            }
            Place::Value(quote) => Some(match page.iter().position(|b| *b == quote) {
                Some(at) => {
                    self.place = Place::Tag;
                    at + 1
                }
                None => page.len(),
            }),
            Place::Tag => self.attribute(page, last),
            Place::Css | Place::CssComment => self.style(page, last),
            Place::Raw(element) => {
                let ended = [b"</", element.as_bytes()].concat();
                let after = |at: usize| {
                    let next = page.get(at + ended.len());
                    next.is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
                };
                let mut from = 0;
                let mut end = None;
                while let Some(at) = position(&page[from..], &ended) {
                    if after(from + at) {
                        end = Some(from + at);
                        break;
                    }
                    from += at + 1;
                }
                match end {
                    Some(0) if page.len() <= ended.len() && !last => None,
                    Some(0) => {
                        self.place = Place::Tag;
                        self.tag = Tag::default();
                        Some(ended.len())
                    }
                    // The part before the end tag stands alone.
                    Some(end) if element == "style" => self.style(&page[..end], true),
                    Some(end) => Some(end),
                    None => {
                        let held = if last { 0 } else { ended.len() };
                        let whole = &page[..page.len().saturating_sub(held)];
                        if whole.is_empty() {
                            None
                        } else if element == "style" {
                            self.style(whole, last)
                        } else {
                            Some(whole.len())
                        }
                    }
                }
            }
        }
    }

    /// Note what a `<` starts, and return the bytes it takes.
    fn markup(&mut self, page: &[u8], last: bool) -> Option<usize> {
        if self.strict && page.starts_with(b"<!") {
            // One that never ends is no comment.
            return declaration(page).or(last.then_some(1));
        }
        // `<!-->` and `<!--->` are whole comments.
        for empty in [b"<!-->".as_slice(), b"<!--->"] {
            if page.starts_with(empty) {
                return Some(empty.len());
            }
        }
        if page.starts_with(b"<!--") {
            if page.len() < 6 && !last {
                return None;
            }
            self.place = Place::Comment;
            return Some(4);
        }
        let ended = page.get(1) == Some(&b'/');
        let name = &page[1 + usize::from(ended)..];
        let n = name
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        if n == name.len() && !last && n < 64 {
            return None;
        }
        if !name.first().is_some_and(u8::is_ascii_alphabetic) {
            return if page.len() < 4 && !last {
                None
            } else {
                Some(1)
            };
        }
        self.place = Place::Tag;
        self.tag = Tag {
            name: if ended {
                Vec::new()
            } else {
                name[..n].to_ascii_lowercase()
            },
            first: self.found.len(),
            ..Tag::default()
        };
        Some(1 + usize::from(ended) + n)
    }

    /// Take an attribute, or the end of the tag.
    fn attribute(&mut self, page: &[u8], last: bool) -> Option<usize> {
        if page[0] == b'>' {
            self.end_tag();
            return Some(1);
        }
        let blank = |b: &&u8| b.is_ascii_whitespace() || matches!(b, b'/' | b'=' | b'"' | b'\'');
        let n = page.iter().take_while(blank).count();
        if n > 0 {
            return Some(n);
        }
        let ends = |b: &u8| b.is_ascii_whitespace() || matches!(b, b'=' | b'>' | b'/');
        let n = page.iter().position(ends);
        if n.is_none() && !last {
            return None;
        }
        let n = n.unwrap_or(page.len());
        let rest = page[n..].trim_ascii_start();
        if rest.is_empty() && !last {
            return None;
        }
        let Some(rest) = rest.strip_prefix(b"=") else {
            return Some(n);
        };
        let mut rest = rest.trim_ascii_start();
        if rest.is_empty() && !last {
            return None;
        }
        let quote = rest.first().copied().filter(|b| matches!(b, b'\'' | b'"'));
        if quote.is_some() {
            rest = &rest[1..];
        }
        let end = rest.iter().position(|b| match quote {
            Some(quote) => *b == quote,
            None => b.is_ascii_whitespace() || *b == b'>',
        });
        if end.is_none() {
            if !last {
                return None;
            }
            if let Some(quote) = quote.filter(|_| page.len() >= HELD) {
                self.place = Place::Value(quote);
                return Some(page.len());
            }
        }
        let end = end.unwrap_or(rest.len());
        let start = page.len() - rest.len();
        if quote.is_some() || end > 0 {
            self.single = quote == Some(b'\'');
            self.value(&page[..n], &rest[..end], start, quote.is_some());
        }
        Some(start + end + usize::from(quote.is_some() && end < rest.len()))
    }

    /// Look at an attribute of the current tag. `start` is the place of the
    /// value after `offset`.
    fn value(&mut self, name: &[u8], value: &[u8], start: usize, quoted: bool) {
        let at = self.offset + start;
        if same(name, "style") {
            let mut from = 0;
            while from < value.len() {
                let kept = (self.place, self.offset);
                (self.place, self.offset) = (Place::Css, at + from);
                from += self.style(&value[from..], true).unwrap_or(1).max(1);
                (self.place, self.offset) = kept;
            }
            return;
        }
        let tag = std::mem::take(&mut self.tag.name);
        match &tag[..] {
            b"base" if same(name, "href") && self.base.is_none() => {
                let mark = self.mark(value, at, quoted, "base", false);
                self.base = Some(self.text(value.trim_ascii())).filter(|base| !base.is_empty());
                self.base_mark = self.base.as_ref().map(|_| mark);
            }
            b"meta" if same(name, "http-equiv") || same(name, "name") => {
                self.tag.kind = value.trim_ascii().to_ascii_lowercase();
            }
            b"meta" if same(name, "content") => {
                let mark = self.mark(value, at, quoted, "meta", false);
                self.tag.content = Some((value.to_vec(), mark));
            }
            b"link" if same(name, "rel") => {
                let mut words = value.split(u8::is_ascii_whitespace);
                let needed = ["stylesheet", "icon", "manifest"];
                self.tag.needed |= words.any(|word| needed.iter().any(|own| same(word, own)));
            }
            _ => {
                let place = PLACES.iter().find(|place| same(&tag, place.0));
                if let Some(&(element, names, inline)) = place {
                    if names.iter().any(|own| same(name, own)) {
                        if same(name, "srcset") {
                            self.set(value, at, element);
                        } else {
                            let mark = self.mark(value, at, quoted, element, inline);
                            self.reference(value, mark);
                        }
                    }
                }
            }
        }
        self.tag.name = tag;
    }
    fn mark(&self, value: &[u8], at: usize, quoted: bool, tag: &'static str, inline: bool) -> Mark {
        Mark {
            start: at,
            end: at + value.len(),
            from: at,
            to: at + value.len(),
            quoted,
            single: self.single,
            css: false,
            inline,
            tag,
            wait: None,
        }
    }
    /// The images of a srcset, each with a size after it.
    fn set(&mut self, value: &[u8], at: usize, tag: &'static str) {
        let mut from = 0;
        while from < value.len() {
            let gap = |b: &&u8| b.is_ascii_whitespace() || **b == b',';
            from += value[from..].iter().take_while(gap).count();
            let rest = &value[from..];
            let end = rest.iter().position(u8::is_ascii_whitespace);
            let word = &rest[..end.unwrap_or(rest.len())];
            let link = &word[..word.len() - word.iter().rev().take_while(|b| **b == b',').count()];
            if !link.is_empty() {
                let mark = self.mark(link, at + from, true, tag, true);
                self.reference(link, mark);
            }
            from += word.len();
            if word.len() == link.len() {
                let rest = &value[from..];
                from += rest.iter().position(|b| *b == b',').unwrap_or(rest.len());
            }
        }
    }
    fn end_tag(&mut self) {
        let tag = std::mem::take(&mut self.tag);
        let raw = RAW.into_iter().find(|raw| tag.name == raw.as_bytes());
        self.place = raw.map_or(Place::Text, Place::Raw);
        if tag.name == b"link" && tag.needed {
            for mark in &mut self.marks[tag.first..] {
                mark.inline = true;
            }
        }
        let Some((content, mark)) = tag.content else {
            return;
        };
        if tag.kind == b"robots" {
            let words = content.split(|b| *b == b',').map(<[u8]>::trim_ascii);
            for word in words {
                self.closed |= same(word, "nofollow") || same(word, "none");
            }
        } else if tag.kind == b"content-type" {
            self.letters.meta(&content);
        } else if tag.kind == b"refresh" {
            // `5; url=page` leads there after five seconds.
            let Some(url) = position(&content, b"url=") else {
                return;
            };
            let Some(time) = content[..url].trim_ascii().strip_suffix(b";") else {
                return;
            };
            let time = std::str::from_utf8(time).map(str::trim);
            let Some(wait) = time.ok().and_then(|time| match time {
                "" => Some(0),
                _ => time.parse().ok(),
            }) else {
                return;
            };
            let mut from = url + 4;
            let mut value = &content[from..];
            if let Some((quote @ (b'\'' | b'"'), rest)) = value.split_first() {
                from += 1;
                value = &rest[..rest.iter().position(|b| b == quote).unwrap_or(rest.len())];
            }
            let mark = Mark {
                from: mark.start + from,
                wait: Some(wait),
                ..mark
            };
            self.reference(value, mark);
        }
    }

    /// Take a token of a style sheet.
    fn style(&mut self, page: &[u8], last: bool) -> Option<usize> {
        if self.place == Place::CssComment {
            return Some(match position(page, b"*/") {
                Some(at) => {
                    self.place = Place::Css;
                    at + 2
                }
                None if last => page.len(),
                None if page.len() < 2 => return None,
                None => page.len() - 1,
            });
        }
        let (sheet, css) = (
            self.place == Place::Css && self.tag.name.is_empty(),
            Place::Css,
        );
        match page[0] {
            b'/' => {
                if page.len() < 2 && !last {
                    return None;
                }
                if page.starts_with(b"/*") {
                    let Some(end) = position(page, b"*/") else {
                        // Only a sheet of its own is read in parts.
                        if sheet && self.place == css {
                            self.place = Place::CssComment;
                            return Some(2);
                        }
                        return last.then_some(page.len());
                    };
                    return Some(end + 2);
                }
                Some(1)
            }
            quote @ (b'"' | b'\'') => {
                let ends = |b: &u8| *b == quote || *b == b'\n';
                match before(&page[1..], ends) {
                    Some(end) => Some(end + 2),
                    None if last => Some(page.len()),
                    None => None,
                }
            }
            b'@' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' => {
                let named = |b: &&u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
                let n = 1 + page[1..].iter().take_while(named).count();
                if n == page.len() && !last {
                    return None;
                }
                let url = same(&page[..n], "url");
                if !url && !same(&page[..n], "@import") {
                    return Some(n);
                }
                let rest = &page[n..];
                let rest = match url {
                    true if rest.starts_with(b"(") => &rest[1..],
                    true => return Some(n),
                    false => rest,
                };
                let rest = rest.trim_ascii_start();
                if rest.is_empty() && !last {
                    return None;
                }
                let quote = rest.first().copied().filter(|b| matches!(b, b'\'' | b'"'));
                if quote.is_none() && !url {
                    // A url(...) comes next.
                    return Some(n);
                }
                let rest = &rest[usize::from(quote.is_some())..];
                let end = before(rest, |b| match quote {
                    Some(quote) => *b == quote,
                    None => b.is_ascii_whitespace() || *b == b')',
                });
                if end.is_none() && !last {
                    return None;
                }
                let value = &rest[..end.unwrap_or(rest.len())];
                let start = page.len() - rest.len();
                let mut mark = self.mark(value, self.offset + start, true, "", true);
                mark.css = self.tag.name.is_empty();
                self.reference(value, mark);
                Some(start + value.len() + usize::from(quote.is_some() && end.is_some()))
            }
            _ => Some(1),
        }
    }

    /// A reference as it is meant, without the quoting of HTML.
    fn text(&self, value: &[u8]) -> Vec<u8> {
        let value = self.letters.text(value);
        let mut raw = Vec::with_capacity(value.len());
        let mut rest = &value[..];
        while let Some((&byte, tail)) = rest.split_first() {
            if let Some((char, tail)) = numeric(rest) {
                raw.extend(char.encode_utf8(&mut [0; 4]).as_bytes());
                rest = tail;
                continue;
            }
            rest = tail;
            match byte {
                b'&' => {
                    let names = [("amp;", b'&'), ("lt;", b'<'), ("gt;", b'>')];
                    let mut names = names.iter().chain(&[("quot;", b'"'), ("apos;", b'\'')]);
                    let known = names.find_map(|(name, byte)| {
                        Some((tail.strip_prefix(name.as_bytes())?, *byte))
                    });
                    let byte;
                    (rest, byte) = known.unwrap_or((tail, b'&'));
                    raw.push(byte);
                }
                // A line can break inside a long reference.
                b'\n' | b'\r' => {}
                _ => raw.push(byte),
            }
        }
        raw
    }
    /// Note a reference, which starts at `mark.from` with any white space.
    fn reference(&mut self, value: &[u8], mut mark: Mark) {
        mark.from += value.len() - value.trim_ascii_start().len();
        let value = value.trim_ascii();
        mark.to = mark.from + value.len();
        if value.len() > REFERENCE {
            return;
        }
        let raw = if mark.css {
            self.letters.text(value).into_owned()
        } else {
            self.text(value)
        };
        // Only a style has no element.
        let raw = match mark.tag.is_empty() {
            true => unescaped(&raw),
            false => raw,
        };
        // In CSS a fragment alone is one of the document that has the style, and an
        // empty URL is none.
        if !mark.tag.is_empty() || !raw.is_empty() && !raw.starts_with(b"#") {
            self.found.push(raw.into());
            self.marks.push(mark);
        }
    }
}

/// What an escape of a style sheet stands for, if it is a number, and how long it is behind its
/// backslash (CSS Syntax section 4.3.7). A blank ends a number, and belongs to it.
fn escaped(text: &[u8]) -> (Option<char>, usize) {
    let digits = text.iter().take(6).take_while(|b| b.is_ascii_hexdigit());
    let (digits, rest) = text.split_at(digits.count());
    let blank = match rest {
        [b'\r', b'\n', ..] => 2,
        [b, ..] if b.is_ascii_whitespace() => 1,
        _ => 0,
    };
    if digits.is_empty() {
        // An escaped end of a line is one too.
        return (None, blank.max(1).min(text.len()));
    }
    let number = std::str::from_utf8(digits).ok();
    let number = number.and_then(|text| u32::from_str_radix(text, 16).ok());
    let char = number.filter(|own| *own > 0).and_then(char::from_u32);
    let char = char.unwrap_or(char::REPLACEMENT_CHARACTER);
    (Some(char), digits.len() + blank)
}
/// Where the first byte of a kind stands that no backslash escapes.
fn before(text: &[u8], ends: impl Fn(&u8) -> bool) -> Option<usize> {
    let mut at = 0;
    loop {
        match text.get(at)? {
            b'\\' => at += 1 + escaped(&text[at + 1..]).1,
            b if ends(b) => return Some(at),
            _ => at += 1,
        }
    }
}
/// A reference of a style sheet without its escapes.
fn unescaped(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let (char, size) = escaped(tail);
        match char {
            Some(char) => out.extend(char.encode_utf8(&mut [0; 4]).as_bytes()),
            None => out.extend(tail[..size].iter().filter(|b| !matches!(b, b'\r' | b'\n'))),
        }
        rest = &tail[size..];
    }
    out
}

/// Where the fragment of a reference starts that is written as in the document.
/// `css` says that it is not HTML, and `style` that it has the escapes of a style.
pub(super) fn fragment(value: &[u8], css: bool, style: bool) -> usize {
    // HTML's references come first, as a style's escapes can hold them. Each byte keeps the
    // place where its character is written.
    let (mut text, mut places) = (Vec::new(), Vec::new());
    let mut at = 0;
    while at < value.len() {
        let place = at;
        match numeric(&value[at..]).filter(|_| !css) {
            Some((char, rest)) => {
                text.extend(char.encode_utf8(&mut [0; 4]).as_bytes());
                at = value.len() - rest.len();
            }
            None => {
                text.push(value[at]);
                at += 1;
            }
        }
        places.resize(text.len(), place);
    }
    let mut at = 0;
    while let Some(&byte) = text.get(at) {
        let rest = &text[at + 1..];
        let mut size = 0;
        let mut found = byte == b'#';
        if style && byte == b'\\' {
            let char;
            (char, size) = escaped(rest);
            found = char == Some('#') || char.is_none() && rest.starts_with(b"#");
        }
        if found {
            return places[at];
        }
        at += 1 + size;
    }
    value.len()
}

/// Take an HTML numeric character reference such as `&#38;` or `&#x26;` from
/// the front. The semicolon is optional, and a number that is not a character
/// gives U+FFFD.
fn numeric(text: &[u8]) -> Option<(char, &[u8])> {
    let digits = text.strip_prefix(b"&#")?;
    let (base, digits) = match digits {
        [b'x' | b'X', digits @ ..] => (16, digits),
        _ => (10, digits),
    };
    let digit = |b: &u8| char::from(*b).to_digit(base);
    let n = digits.iter().take_while(|b| digit(b).is_some()).count();
    if n == 0 {
        return None;
    }
    let (digits, rest) = digits.split_at(n);
    let code = digits
        .iter()
        .filter_map(digit)
        .fold(0u32, |n, d| n.saturating_mul(base).saturating_add(d));
    let char = char::from_u32(code)
        .filter(|c| *c != '\0')
        .unwrap_or(char::REPLACEMENT_CHARACTER);
    Some((char, rest.strip_prefix(b";").unwrap_or(rest)))
}

impl Write for Links {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let old = self.tail.len();
        self.tail.extend_from_slice(data);
        if let Some(shift) = &mut self.shift {
            shift.mark(&mut self.tail[old..], true);
        }
        self.scan(false);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
fn read(mut links: Links, page: &[u8], size: usize) -> Links {
    for part in page.chunks(size) {
        links.write_all(part).unwrap();
    }
    links.finish();
    links
}
#[cfg(test)]
fn texts(links: &Links) -> Vec<&str> {
    let text = |link| std::str::from_utf8(link).unwrap();
    links.found.iter().map(|link| text(link)).collect()
}

#[test]
fn splits_do_not_change_links() {
    let page = b"<base target=x href='/d/'><a href = \"a&amp;b\">x</a><img data-src=no src=c>\
        <style>i{background:url( 'e f' ) url(g)}/* url(no) */ @import \"h\";</style>\
        <img alt='>' srcset='i 1x, j,k 2x'><p style=\"background:url('l')\">\
        <meta content='3; URL=m' http-equiv=refresh><a href=#top><a href=last";
    let whole = read(Links::default(), page, page.len());
    let wanted = [
        "a&b", "c", "e f", "g", "h", "i", "j,k", "l", "m", "#top", "last",
    ];
    assert_eq!(texts(&whole), wanted);
    let marked = whole.marks.iter().map(|m| &page[m.start..m.end]);
    let written = wanted.map(|link| match link {
        "a&b" => "a&amp;b",
        // A refresh is written anew with its time.
        "m" => "3; URL=m",
        _ => link,
    });
    assert!(marked.eq(written.map(str::as_bytes)));
    assert_eq!(whole.base.as_deref(), Some(b"/d/".as_slice()));
    let bytes = read(Links::default(), page, 1);
    assert_eq!(bytes.found, whole.found);
    assert_eq!(bytes.base, whole.base);
}

#[test]
fn escapes_in_a_style() {
    let page = br#"a{background:url(p\ q)}b{x:"\"url(no)";y:url("q\"r)")}c{x:url(x\28 1\29)}
        d{x:url(\000061 b);y:url('i\27s\
t')}@import "i\6d.css";e{x:url(g\)h)url(a\\b)url(\0)}<x style="x:url('\26 amp;&#92;62')">"#;
    let page = [b"<style>", &page[..]].concat();
    let page = String::from_utf8(page).unwrap().replace("<x", "</style><x");
    let whole = read(Links::default(), page.as_bytes(), page.len());
    let wanted = [
        "p q", "q\"r)", "x(1)", "ab", "i'st", "im.css", "g)h", "a\\b", "\u{fffd}", "&amp;b",
    ];
    assert_eq!(texts(&whole), wanted);
    let marked = whole.marks.iter().map(|m| &page[m.start..m.end]);
    assert_eq!(marked.take(2).collect::<Vec<_>>(), ["p\\ q", "q\\\"r)"]);
    let bytes = read(Links::default(), page.as_bytes(), 1);
    assert_eq!(bytes.found, whole.found);
}

#[test]
fn links_beyond_four_mebibytes() {
    let mut links = Links::default();
    links.write_all(b"<img alt='").unwrap();
    for _ in 0..5 * 256 {
        links.write_all(&[b'x'; 4096]).unwrap();
        assert!(links.tail.len() <= HELD);
    }
    links.write_all(b" href=no'><a href='late'>").unwrap();
    links.finish();
    assert_eq!(texts(&links), ["late"]);
}

#[test]
fn characters_with_a_name_or_a_number() {
    for (value, url) in [
        (
            "/?q=&lt;b&gt;&amp;&quot;c&apos;&nbsp;&lt",
            "/?q=<b>&\"c'&nbsp;&lt",
        ),
        ("/&amp;lt;", "/&lt;"),
        ("/p?x=1&#38;y=2", "/p?x=1&y=2"),
        ("/p?x=1&#x26;y&#X3D;2", "/p?x=1&y=2"),
        ("/p?a&#38b", "/p?a&b"),
        // One pass only, and no digits means no reference.
        ("/p?a&amp;#38;b", "/p?a&#38;b"),
        ("/p?a&#;b&#x;&", "/p?a&#;b&#x;&"),
        (
            "/&#233;&#0;&#xD800;&#99999999999;",
            "/\u{e9}\u{fffd}\u{fffd}\u{fffd}",
        ),
    ] {
        let page = format!("<a href=\"{value}\"><a href='&#35;top'>");
        let links = read(Links::default(), page.as_bytes(), 1);
        assert_eq!(texts(&links), [url, "#top"], "{value}");
    }
}

#[test]
fn strict_comments_end_in_pairs() {
    for (page, expected) in [
        (
            "<!-- a -- > <a href=1> <!-- b --><a href=2><!-- <a href=3> --><a href=4>",
            &["1", "2", "4"] as &[&str],
        ),
        (
            "<!-- a -- b -- > <a href=1> --> <a href=2><!-- c -- d --><a href=3>",
            &["2", "3"],
        ),
        (
            "<!DOCTYPE html -- <a href=0> -- ><a href=1><!--><a href=2>--><a href=3>",
            &["1", "3"],
        ),
        ("<!---- c --><a href=1><!------><a href=2>", &["2"]),
        ("<!-- a - > <a href=1>", &["1"]),
    ] {
        for size in [1, page.len()] {
            let links = read(Links::page(true), page.as_bytes(), size);
            assert_eq!(texts(&links), expected, "{page}");
        }
    }
}

#[test]
fn comments_hide_links() {
    let sheet = read(
        Links::css(),
        b"<!-- i{background:url(1)} /* url(2) */ -->",
        1,
    );
    assert_eq!(texts(&sheet), ["1"]);
    for (page, expected) in [
        (
            "<!-- <a href=/old>old</a> --><a href=/ok>",
            &["/ok"] as &[&str],
        ),
        (
            "<!--><a href=1><!---><a href=2><!----><a href=3>",
            &["1", "2", "3"],
        ),
        (
            "<!-- > -- -> <a href=no> --!><a href=1><!-- <a href=no>",
            &["1"],
        ),
        // Elsewhere the same characters do not start a comment.
        (
            "<style><!-- i{background:url(1)} --></style><a href=2>",
            &["1", "2"],
        ),
        (
            "<script src=1>s='<!--</scripts>'</script ><a title='<!--' href=2>",
            &["1", "2"],
        ),
        (
            "<title><!--</title><style><!--</STYLE><!--<a href=no>--><a href=1>",
            &["1"],
        ),
    ] {
        for size in [1, page.len()] {
            let links = read(Links::default(), page.as_bytes(), size);
            assert_eq!(texts(&links), expected, "{page}");
        }
    }
}

#[test]
fn what_a_page_needs() {
    let page = b"<link href=a.css rel='alternate StyleSheet'><link rel=next href=b>\
        <a href=c><img src=d></a><style>i{background:url(e)}</style>";
    for size in [1, page.len()] {
        let links = read(Links::default(), page, size);
        let needed: Vec<_> = links.marks.iter().map(|m| m.inline).collect();
        assert_eq!(needed, [true, false, false, true, true]);
    }
}

#[test]
fn characters_with_the_bytes_of_quotes() {
    // In ISO-2022-JP the first of these has the bytes of `$"`, and the second
    // those of `$<`.
    let kana = b"\x1b$B$\"\x1b(B";
    let page = [
        &b"<meta http-equiv=content-type content='text/html; charset=ISO-2022-JP'>"[..],
        b"<p>\x1b$B$<a>\x1b(B</p><a href=\"",
        kana,
        b"\"><img srcset='1",
        kana,
        b",2 2x'><style>i{background:url(\"3",
        kana,
        b"\")}</style><a href=last>",
    ]
    .concat();
    for size in [1, page.len()] {
        let links = read(Links::default(), &page, size);
        let wanted = ["\u{3042}", "1\u{3042},2", "3\u{3042}", "last"];
        assert_eq!(texts(&links), wanted);
        let mark = links.marks[0];
        assert_eq!(page[mark.from..mark.to], *kana);
    }
}

#[test]
fn fragments_in_the_letters_of_the_page() {
    for (value, css, style, found) in [
        ("a#b", false, false, "#b"),
        ("a&#233;&#35;b", false, false, "&#35;b"),
        ("a&#35;b", true, true, "#35;b"),
        ("a", false, false, ""),
        ("a\\23 b", false, false, ""),
        ("a\\e9 \\23 b", true, true, "\\23 b"),
        ("a\\#b", false, true, "\\#b"),
        ("a\\&#35;b", false, true, "\\&#35;b"),
        ("a\\&#50;3 b", false, true, "\\&#50;3 b"),
        ("a\\&amp;&#92;#b", false, true, "&#92;#b"),
        ("a\\", true, true, ""),
    ] {
        let at = fragment(value.as_bytes(), css, style);
        assert_eq!(&value[at..], found);
    }
}
