//! Find the references in a document as it arrives: the attributes of HTML
//! that hold one, and the url(...) and @import of style sheets. Only an
//! unfinished token is held back, so the size of a page does not limit the
//! scan.
use super::{
    letters::{Letters, Shift},
    web, Options, Url,
};
use std::io::{self, Write};

// A tag or a comment counts only when its end is there. This is how long one can be and
// still turn out to be none; a longer one is read in parts.
const HELD: usize = 1024 * 1024;
const REFERENCE: usize = 8192;

/// The elements and attributes with a reference, and whether the page needs
/// what it leads to.
const PLACES: &[(&str, &[&str], bool)] = &[
    ("a", &["href"], false),
    ("applet", &["code"], true),
    ("area", &["href"], false),
    ("audio", &["src", "poster"], true),
    ("bgsound", &["src"], true),
    ("body", &["background"], true),
    ("embed", &["src"], true),
    ("embed", &["href"], false),
    ("fig", &["src"], true),
    // Converted, and never followed.
    ("form", &["action"], false),
    ("frame", &["src"], true),
    ("iframe", &["src"], true),
    ("img", &["src", "href", "lowsrc", "srcset"], true),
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
/// Of two attributes with one of these names in a tag, only the first counts. That is so for
/// the href of a base or a link alone.
const ONCE: [&str; 7] = [
    "href",
    "style",
    "srcset",
    "content",
    "http-equiv",
    "name",
    "rel",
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
    /// In the text of a script or a style element, where more quotes would end a string.
    pub script: bool,
    /// The attribute has no value, and this is its name.
    pub bare: bool,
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
    /// Which names of `ONCE` it had, one bit for each.
    had: u8,
    /// A slash was the last thing in it.
    slash: bool,
    /// The http-equiv and the name of a meta, and its content with the place.
    header: Vec<u8>,
    kind: Vec<u8>,
    content: Option<(Vec<u8>, Mark)>,
}

/// The text of a style element, which has tags in it all the same.
struct Sheet {
    scan: Links,
    /// Where each `<style>` that has no end yet ends.
    open: Vec<usize>,
    /// The parts between a `<style>` and its `</style>`. No other part is a style.
    closed: Vec<(usize, usize)>,
}

/// What a `<` starts.
enum Markup {
    /// A tag with its attributes.
    Tag,
    /// An end tag, a comment, or a declaration of this length, or what is nothing at all.
    Past(usize),
    /// More of the document has to say.
    More,
}

#[derive(Default)]
pub(super) struct Links {
    /// The place of `tail` in the document.
    offset: usize,
    tail: Vec<u8>,
    /// A shorter tail is not looked at again.
    wait: usize,
    /// The document ends with the tail.
    ended: bool,
    /// No comment ends in the rest of the document.
    endless: bool,
    sheet: Option<Box<Sheet>>,
    place: Place,
    tag: Tag,
    /// The attribute has apostrophes around it.
    single: bool,
    /// The attribute has no value.
    bare: bool,
    /// Inside a script element.
    script: bool,
    /// The encoding of the document.
    pub letters: Letters,
    /// The rest of the document has its characters of two bytes marked, up to the
    /// end of `tail`.
    shift: Option<Shift>,
    /// Comments end as SGML has it, with --strict-comments.
    strict: bool,
    /// A meta asks robots to follow nothing.
    pub closed: bool,
    /// The href of each base. One holds for the links up to the next.
    pub bases: Vec<(Vec<u8>, Mark)>,
    pub found: Vec<Box<[u8]>>,
    /// One for each of `found`.
    pub marks: Vec<Mark>,
}

fn same(name: &[u8], word: &str) -> bool {
    name.eq_ignore_ascii_case(word.as_bytes())
}
/// White space between the parts of a tag.
fn blank(b: &u8) -> bool {
    b.is_ascii_whitespace() || *b == 0x0b
}
/// Where the next byte stands that is none of a kind, if it is there yet.
fn skip(text: &[u8], at: usize, kind: impl Fn(&u8) -> bool) -> Option<usize> {
    Some(at + text.get(at..)?.iter().position(|b| !kind(b))?)
}

/// What a declaration is, from its `<!` on: names, strings, and comments between pairs of
/// `--`, up to a `>`. Anything else in it makes it none, and the page goes on behind that.
/// Without an end it is none either, and `ended` says that no more comes.
fn declaration(text: &[u8], ended: bool) -> Markup {
    let read = || -> Option<usize> {
        let part = |b: &u8| b.is_ascii_graphic() && !b"-/<=>".contains(b);
        let mut at = 2;
        loop {
            match text.get(at)? {
                b' ' | b'\t' | b'\r' | b'\n' => at += 1,
                b'>' => return Some(at + 1),
                b'-' if text.get(at + 1)? == &b'-' => {
                    at += 4 + position(&text[at + 2..], b"--")?;
                }
                quote @ (b'"' | b'\'') => at = skip(text, at + 1, |b| b != quote)? + 1,
                b if part(b) => at = skip(text, at, part)?,
                _ => return Some(at + 1),
            }
        }
    };
    match read() {
        Some(size) => Markup::Past(size),
        None if ended => Markup::Past(1),
        None => Markup::More,
    }
}

/// What a tag is, from its `<` on. A tag with something odd in it is none, and the page
/// goes on behind the `<`.
fn tag(text: &[u8]) -> Markup {
    const NONE: Option<Markup> = Some(Markup::Past(1));
    let named = |b: &u8| b.is_ascii_graphic() && !b"/<=>".contains(b);
    let read = || -> Option<Markup> {
        let end = *text.get(1)? == b'/';
        let start = 1 + usize::from(end);
        let mut at = skip(text, start, named)?;
        if at == start {
            return NONE;
        }
        loop {
            at = skip(text, at, blank)?;
            match &text[at] {
                b'>' if end => return Some(Markup::Past(at + 1)),
                b'<' if end => return Some(Markup::Past(at)),
                // The next tag ends one that has no end.
                b'<' | b'>' => return Some(Markup::Tag),
                b'/' if !end => {
                    at = skip(text, at + 1, blank)?;
                    return match text[at] {
                        b'<' | b'>' => Some(Markup::Tag),
                        _ => NONE,
                    };
                }
                b if named(b) && !end => at = skip(text, at, named)?,
                _ => return NONE,
            }
            at = skip(text, at, blank)?;
            if text[at] != b'=' {
                continue;
            }
            at = skip(text, at + 1, blank)?;
            let quote = text[at];
            if matches!(quote, b'<' | b'>') {
                return NONE;
            }
            if !matches!(quote, b'"' | b'\'') {
                at = skip(text, at, |b| !blank(b) && !b"<>".contains(b))?;
                continue;
            }
            // A value of several lines with a tag in it is one that lost its quote.
            let (mut line, mut angle) = (false, false);
            at += 1;
            while text.get(at)? != &quote {
                line |= text[at] == b'\n';
                angle |= matches!(text[at], b'<' | b'>');
                if line && angle {
                    return NONE;
                }
                at += 1;
            }
            at += 1;
        }
    };
    read().unwrap_or(Markup::More)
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
        self.ended = true;
        self.scan();
        if let Some(sheet) = self.sheet.take() {
            self.styles(sheet);
        }
    }
    /// Take the references of a style element.
    fn styles(&mut self, mut sheet: Box<Sheet>) {
        sheet.scan.finish();
        let closed = &sheet.closed;
        let Some(&(first, _)) = closed.first() else {
            return;
        };
        let inside = |mark: &Mark| {
            let next = closed.partition_point(|(_, end)| *end <= mark.start);
            let next = closed.get(next);
            next.is_some_and(|(from, _)| *from <= mark.start)
        };
        let from = self.marks.partition_point(|mark| mark.start < first);
        let bases = self.bases.partition_point(|(_, mark)| mark.start < first);
        let bases = self.bases[bases..].iter_mut().map(|(_, mark)| mark);
        for mark in self.marks[from..].iter_mut().chain(bases) {
            mark.script |= inside(mark);
        }
        let own = sheet.scan.found.into_iter().zip(sheet.scan.marks);
        let mut own: Vec<_> = own.filter(|(_, mark)| inside(mark)).collect();
        if own.is_empty() {
            return;
        }
        // Those of the tags between them are here already.
        let from = self
            .marks
            .partition_point(|mark| mark.start < own[0].1.start);
        let others = self.found.drain(from..).zip(self.marks.drain(from..));
        own.extend(others);
        own.sort_by_key(|(_, mark)| mark.start);
        let (found, marks): (Vec<_>, Vec<_>) = own.into_iter().unzip();
        self.found.extend(found);
        self.marks.extend(marks);
    }
    /// Which of the bases the link at `mark` starts from.
    pub fn base(&self, mark: &Mark) -> Option<usize> {
        let before = |base: &(Vec<u8>, Mark)| base.1.start < mark.start;
        self.bases.partition_point(before).checked_sub(1)
    }
    /// The URL of each base of a page. One that leads nowhere is the page itself.
    pub fn starts(&self, page: &Url, opt: &Options) -> Vec<Url> {
        let url = |(base, _): &(Vec<u8>, Mark)| web::resolve(page, base, opt).ok();
        let urls = self.bases.iter().map(url);
        urls.map(|url| url.unwrap_or_else(|| page.clone()))
            .collect()
    }

    fn feed(&mut self, data: &[u8]) {
        self.tail.extend_from_slice(data);
        self.scan();
    }
    fn scan(&mut self) {
        if self.tail.len() < self.wait && !self.ended {
            return;
        }
        let mut page = std::mem::take(&mut self.tail);
        let mut at = 0;
        while at < page.len() {
            // A meta can have named the encoding.
            if self.shift.is_none() && self.letters.shifts() {
                let shift = self.shift.insert(Shift::default());
                shift.mark(&mut page[at..], true);
            }
            let styled = self.sheet.is_some();
            let Some(used) = self.token(&page[at..]) else {
                break;
            };
            if let Some(sheet) = self.sheet.as_mut().filter(|_| styled) {
                sheet.scan.feed(&page[at..at + used]);
            }
            at += used;
            self.offset += used;
        }
        self.tail = page[at..].to_vec();
        // Each look at the start of the tail costs its length.
        self.wait = (2 * self.tail.len()).min(HELD);
    }

    /// Consume one token, or wait when later bytes could change it.
    fn token(&mut self, page: &[u8]) -> Option<usize> {
        let last = self.ended || page.len() >= HELD;
        match self.place {
            Place::Text => match page.iter().position(|b| *b == b'<') {
                Some(0) => self.markup(page),
                next => Some(next.unwrap_or(page.len())),
            },
            Place::Comment => {
                let next = page.iter().position(|b| *b == b'-').unwrap_or(page.len());
                if next > 0 {
                    return Some(next);
                }
                if page.len() < 3 && !last {
                    return None;
                }
                if !page.starts_with(b"-->") {
                    return Some(1);
                }
                self.place = Place::Text;
                Some(3)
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
        }
    }

    /// Note what a `<` starts, and return the bytes it takes.
    fn markup(&mut self, page: &[u8]) -> Option<usize> {
        let comment = !self.strict && page.starts_with(b"<!--");
        let found = match page.get(1) {
            _ if comment && self.endless => Markup::Past(4),
            _ if comment => match position(&page[4..], b"-->") {
                Some(at) => Markup::Past(at + 7),
                None if self.ended => {
                    self.endless = true;
                    Markup::Past(4)
                }
                None => Markup::More,
            },
            Some(b'!') if page.len() > 3 || self.ended => declaration(page, self.ended),
            Some(b'!') | None => Markup::More,
            Some(_) => tag(page),
        };
        match found {
            Markup::Past(used) => {
                let end = page.starts_with(b"</") && used > 1;
                let name = page[..used].trim_ascii_end().strip_suffix(b">");
                let name = name.unwrap_or(&page[..used])[1..].trim_ascii_end();
                if end && same(name, "/style") {
                    self.styled();
                }
                self.script &= !(end && same(name, "/script"));
                return Some(used);
            }
            Markup::Tag => {}
            // A tag that never ends takes the rest of the document with it.
            Markup::More if self.ended => return Some(page.len()),
            Markup::More if page.len() < HELD => return None,
            Markup::More if comment => {
                self.place = Place::Comment;
                return Some(4);
            }
            Markup::More if matches!(page[1], b'!' | b'/') => return Some(1),
            Markup::More => {}
        }
        let named = |b: &u8| b.is_ascii_graphic() && !b"/<=>".contains(b);
        // A name can be too long to hold, too.
        let end = skip(page, 1, named).unwrap_or(page.len());
        self.place = Place::Tag;
        self.tag = Tag {
            name: page[1..end].to_ascii_lowercase(),
            first: self.found.len(),
            ..Tag::default()
        };
        Some(end)
    }
    /// Note the end tag of a style, which starts at `offset`.
    fn styled(&mut self) {
        let Some(sheet) = &mut self.sheet else {
            return;
        };
        let Some(from) = sheet.open.pop() else {
            return;
        };
        // Those inside it are part of it.
        while sheet.closed.last().is_some_and(|last| last.0 >= from) {
            sheet.closed.pop();
        }
        sheet.closed.push((from, self.offset));
        if sheet.open.is_empty() {
            let sheet = self.sheet.take();
            sheet.into_iter().for_each(|sheet| self.styles(sheet));
        }
    }

    /// Take an attribute, or the end of the tag.
    fn attribute(&mut self, page: &[u8], last: bool) -> Option<usize> {
        if let b'<' | b'>' = page[0] {
            let used = usize::from(page[0] == b'>');
            self.end_tag(used);
            return Some(used);
        }
        let gap = |b: &&u8| blank(b) || b"/=".contains(b);
        let n = page.iter().take_while(gap).count();
        if n > 0 {
            self.tag.slash = page[n - 1] == b'/';
            return Some(n);
        }
        self.tag.slash = false;
        let ends = |b: &u8| blank(b) || b"/<=>".contains(b);
        let n = page.iter().position(ends);
        if n.is_none() && !last {
            return None;
        }
        let n = n.unwrap_or(page.len());
        let behind = |text: &'_ [u8]| text.iter().take_while(|b| blank(b)).count();
        let rest = &page[n + behind(&page[n..])..];
        if rest.is_empty() && !last {
            return None;
        }
        let Some(rest) = rest.strip_prefix(b"=") else {
            // One without a value has its name for it.
            (self.single, self.bare) = (false, true);
            self.value(&page[..n], &page[..n], 0, false);
            self.bare = false;
            return Some(n);
        };
        let mut rest = &rest[behind(rest)..];
        if rest.is_empty() && !last {
            return None;
        }
        let quote = rest.first().copied().filter(|b| matches!(b, b'\'' | b'"'));
        if quote.is_some() {
            rest = &rest[1..];
        }
        let end = rest.iter().position(|b| match quote {
            Some(quote) => *b == quote,
            None => blank(b) || b"<>".contains(b),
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
            // What looks like a tag in a script can go on behind its end.
            self.script = self.script && position(&rest[..end], b"</script").is_none();
        }
        Some(start + end + usize::from(quote.is_some() && end < rest.len()))
    }

    /// Look at an attribute of the current tag. `start` is the place of the
    /// value after `offset`.
    fn value(&mut self, name: &[u8], value: &[u8], start: usize, quoted: bool) {
        let at = self.offset + start;
        let once = ONCE.iter().position(|own| same(name, own));
        let once = once.filter(|n| *n > 0 || matches!(&self.tag.name[..], b"base" | b"link"));
        if let Some(n) = once {
            if self.tag.had & 1 << n != 0 {
                return;
            }
            self.tag.had |= 1 << n;
        }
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
            b"base" if same(name, "href") => {
                let mark = self.mark(value, at, quoted, "base", false);
                let base = self.text(value.trim_ascii());
                if !base.is_empty() {
                    self.bases.push((base, mark));
                }
            }
            b"meta" if same(name, "http-equiv") => {
                self.tag.header = value.trim_ascii().to_ascii_lowercase();
            }
            b"meta" if same(name, "name") => {
                self.tag.kind = value.trim_ascii().to_ascii_lowercase();
            }
            b"meta" if same(name, "content") => {
                let mark = self.mark(value, at, quoted, "meta", false);
                self.tag.content = Some((value.to_vec(), mark));
            }
            b"link" if same(name, "rel") => {
                let mut words = value.split(u8::is_ascii_whitespace);
                let needed = ["stylesheet", "icon", "manifest"];
                self.tag.needed = words.any(|word| needed.iter().any(|own| same(word, own)));
            }
            _ => {
                let place = PLACES.iter().find(|(element, names, _)| {
                    same(&tag, element) && names.iter().any(|own| same(name, own))
                });
                if let Some(&(element, _, inline)) = place {
                    if same(name, "srcset") {
                        self.set(value, at, element);
                    } else {
                        let mark = self.mark(value, at, quoted, element, inline);
                        self.reference(value, mark);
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
            script: self.script,
            bare: self.bare,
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
                // A size can have parentheses with a comma in them.
                let mut depth = 0u32;
                let rest = value[from..].iter().take_while(|b| {
                    match b {
                        b'(' => depth += 1,
                        b')' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    depth > 0 || **b != b','
                });
                from += rest.count();
            }
        }
    }
    /// Look at what the tag has as a whole. Its text starts after `used` bytes.
    fn end_tag(&mut self, used: usize) {
        let tag = std::mem::take(&mut self.tag);
        self.place = Place::Text;
        // In XHTML a slash at the end of the tag is the end of the element.
        self.script |= tag.name == b"script" && !tag.slash;
        if tag.name == b"style" {
            let from = self.offset + used;
            let sheet = self.sheet.get_or_insert_with(|| {
                let mut scan = Links::css();
                scan.offset = from;
                scan.script = self.script;
                scan.letters = self.letters;
                // The marks are there.
                scan.shift = Some(Shift::default());
                Box::new(Sheet {
                    scan,
                    open: Vec::new(),
                    closed: Vec::new(),
                })
            });
            sheet.open.push(from);
        }
        if tag.name == b"link" && tag.needed {
            for mark in &mut self.marks[tag.first..] {
                mark.inline = true;
            }
        }
        let Some((content, mark)) = tag.content else {
            return;
        };
        if tag.header == b"content-type" {
            self.letters.meta(&content);
        } else if tag.kind == b"robots" {
            let words = content.split(|b| *b == b',').map(<[u8]>::trim_ascii);
            for word in words {
                self.closed |= same(word, "nofollow") || same(word, "none");
            }
        } else if tag.header == b"refresh" {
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
                    let Some(end) = position(&page[2..], b"*/") else {
                        // Only a sheet of its own is read in parts.
                        if sheet && self.place == css {
                            self.place = Place::CssComment;
                            return Some(2);
                        }
                        return last.then_some(page.len());
                    };
                    return Some(end + 4);
                }
                Some(1)
            }
            b'<' if page.len() < 4 && !last => None,
            b'<' if page.starts_with(b"<!--") => Some(4),
            quote @ (b'"' | b'\'') => {
                let ends = |b: &u8| *b == quote || *b == b'\n';
                match before(&page[1..], ends) {
                    Some(end) => Some(end + 2),
                    None if last => Some(page.len()),
                    None => None,
                }
            }
            b'@' if page.len() < 8 && !last => None,
            b'@' if page.get(..7).is_some_and(|word| same(word, "@import")) => {
                let rest = page[7..].trim_ascii_start();
                if rest.is_empty() && !last {
                    return None;
                }
                match rest.first() {
                    Some(b'"' | b'\'') => self.string(page, page.len() - rest.len(), false, last),
                    // A url(...) comes next.
                    _ => Some(7),
                }
            }
            b'\\' if page.len() < 2 && !last => None,
            b'\\' if matches!(page.get(1), Some(b'\n' | b'\r' | 0x0c)) => Some(1),
            b'@'
            | b'#'
            | b'\\'
            | b'-'
            | b'_'
            | b'0'..=b'9'
            | b'a'..=b'z'
            | b'A'..=b'Z'
            | 0x80.. => {
                let mut n = usize::from(matches!(page[0], b'@' | b'#'));
                loop {
                    match page.get(n) {
                        None if !last => return None,
                        Some(b'\\') if page.len() < n + 9 && !last => return None,
                        Some(b'\\') if page.len() > n + 1 => n += 1 + escaped(&page[n + 1..]).1,
                        Some(b) if b.is_ascii_alphanumeric() || b"-_".contains(b) => n += 1,
                        Some(0x80..) => n += 1,
                        _ => break,
                    }
                }
                let n = n.max(1);
                if !same(&page[..n], "url") || page.get(n) != Some(&b'(') {
                    return Some(n);
                }
                let rest = page[n + 1..].trim_ascii_start();
                if rest.is_empty() && !last {
                    return None;
                }
                self.string(page, page.len() - rest.len(), true, last)
            }
            _ => Some(1),
        }
    }
    /// Take the reference at `start`, in quotes or in a url(...) with or without them. One
    /// that is not whole is none, and its word alone is used up.
    fn string(&mut self, page: &[u8], start: usize, url: bool, last: bool) -> Option<usize> {
        let word = if url { 3 } else { 7 };
        let quote = page.get(start).copied();
        let quote = quote.filter(|b| matches!(b, b'\'' | b'"'));
        let start = start + usize::from(quote.is_some());
        let rest = &page[start..];
        let ends = |b: &u8| match quote {
            Some(quote) => *b == quote || matches!(b, b'\n' | b'\r' | 0x0c),
            None => !matches!(b, b'!' | b'#'..=b'&' | b'*'..=b'~' | 0x80..),
        };
        let Some(end) = before(rest, ends) else {
            return last.then_some(word);
        };
        let whole = quote.is_none_or(|quote| rest[end] == quote);
        let behind = &rest[end + usize::from(quote.is_some())..];
        let next = behind.trim_ascii_start();
        if url && next.is_empty() && !last {
            return None;
        }
        if !whole || url && !next.starts_with(b")") {
            return Some(word);
        }
        let mut mark = self.mark(&rest[..end], self.offset + start, true, "", true);
        mark.css = self.tag.name.is_empty();
        self.reference(&rest[..end], mark);
        Some(page.len() - behind.len())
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
        // As in GNU wget, a NUL ends it.
        let value = value
            .split(|b| *b == 0)
            .next()
            .unwrap_or(value)
            .trim_ascii();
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
        self.scan();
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
    let wanted = ["a&b", "c", "e f", "g", "h", "i", "j,k", "l", "m", "#top"];
    assert_eq!(texts(&whole), wanted);
    let marked = whole.marks.iter().map(|m| &page[m.start..m.end]);
    let written = wanted.map(|link| match link {
        "a&b" => "a&amp;b",
        // A refresh is written anew with its time.
        "m" => "3; URL=m",
        _ => link,
    });
    assert!(marked.eq(written.map(str::as_bytes)));
    assert_eq!(whole.bases[0].0, b"/d/");
    let bytes = read(Links::default(), page, 1);
    assert_eq!(bytes.found, whole.found);
    assert_eq!(bytes.bases[0].0, b"/d/");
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
    // The name of an element.
    let mut links = Links::default();
    links.write_all(b"<").unwrap();
    for _ in 0..3 * 256 {
        links.write_all(&[b'x'; 4096]).unwrap();
        assert!(links.tail.len() <= HELD);
    }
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
            &["2", "3"],
        ),
        (
            "<!-- > -- -> <a href=1> --!><a href=2><!-- <a href=3>",
            &["1", "2", "3"],
        ),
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

/// As Debian's GNU wget 1.25.0 takes them.
#[test]
fn links_of_broken_pages() {
    for (page, expected) in [
        // A quote without its pair, and the next lines.
        ("<a href='1>x</a>\n<a href='2'>", &["2"] as &[&str]),
        ("<a href=\"1\n2\"><a href='3>4'>", &["12", "3>4"]),
        ("<a href=1 title='a<b><a href=2><a href=3>", &[]),
        // A tag ends where the next one starts, and at its end only.
        (
            "<a href=1<b><a href='2'<br><img src=3 <a href=4",
            &["1", "2", "3"],
        ),
        ("<a href=<a href=2>", &["2"]),
        // What cannot be in a tag.
        (
            "<a/href=1><a = href=2><a \u{e9} href=3><img src=4 / >",
            &["4"],
        ),
        (
            "<a b/ title='<a href=1>'></a title='<a href=2>'>",
            &["1", "2"],
        ),
        ("<a \"b\" @c=d [e] href=1><a href>x</a>", &["1", "href"]),
        // A declaration.
        (
            "<!a '> <a href=1>'><!a b'> <a href=2>'><!a--> <a href=3>-->.",
            &["2"],
        ),
        (
            "<![CDATA[ <a href=1> <a href=2> ]]><!a - <a href=3>>",
            &["2", "3"],
        ),
        // A style without its end is none, and has tags in it.
        ("<style>url(1)<a href=2>url(3)</style>", &["1", "2", "3"]),
        ("<style>url(1)<a href=2></style x>", &["2"]),
        ("<style>url(1)<style>url(2)</style>url(3)", &["2"]),
        (
            "<style>url(1)<style>url(2)</style>url(3)</style\n>",
            &["1", "2", "3"],
        ),
        ("<script>s='<a href=\"1\">'</script>", &["1"]),
        // An equals sign without a value.
        (
            "<img src=1 alt=><img src=2 alt= \n><img src=3 alt=/><a href=4 x=''>",
            &["3", "4"],
        ),
        // What comes twice.
        (
            "<link href=1 rel=icon HREF=2><a href=3 href=4 style=x:url(5) style=x:url(6)>",
            &["1", "3", "4", "5"],
        ),
        ("<img srcset=1 src=2 srcset=3 src=4>", &["1", "2", "4"]),
        // A reference of a style that is not whole.
        (
            "<style>url(1 2)url('3'4)url(5'6)url('7\n)#url(8)\\url(9)url( 'a' )@import'b",
            &[],
        ),
        (
            "<style>url(1 2)<!--url(3)/*/url(4)*/@importurl( '5' )</style>",
            &["3", "5"],
        ),
    ] {
        for size in [1, page.len()] {
            let links = read(Links::default(), page.as_bytes(), size);
            assert_eq!(texts(&links), expected, "{page}");
        }
    }
}

#[test]
fn a_base_holds_up_to_the_next() {
    let page = b"<a href=1><base href=/b/><a href=2><base href=/c/><a href=3>";
    let links = read(Links::default(), page, 1);
    let bases: Vec<_> = links.marks.iter().map(|mark| links.base(mark)).collect();
    assert_eq!(bases, [None, Some(0), Some(1)]);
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
