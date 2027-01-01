//! A reader of XML 1.0 (fifth edition) with Namespaces in XML 1.0. It checks that a document is
//! well-formed, takes the entities and the defaults of attributes from the declarations inside
//! it, and does not read what these name outside.
use crate::{names::*, tree::*, Fault, Meter};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    rc::Rc,
};

#[derive(Clone, Debug)]
struct Entity {
    /// Nothing for one that is somewhere else.
    text: Option<Rc<str>>,
    /// Where it is, for one that is no XML.
    unparsed: Option<Box<str>>,
}
#[derive(Debug)]
struct Declared {
    name: Box<str>,
    /// Not CDATA, so that spaces at the ends of a value go, and others become one.
    is_words: bool,
    is_id: bool,
    default: Option<Rc<str>>,
}
/// What the declarations of a document, or of a file with entities, say.
#[derive(Debug, Default)]
pub struct Entities {
    general: HashMap<Box<str>, Entity>,
    parameter: HashMap<Box<str>, Entity>,
    lists: HashMap<Box<str>, Vec<Declared>>,
}
impl Entities {
    /// Read a file that declares entities.
    pub fn new(bytes: &[u8]) -> Result<Self, Fault> {
        let text = decode(bytes)?;
        let meter = Meter::new(&crate::Limits {
            memory: 1 << 26,
            depth: 100,
            time: std::time::Duration::from_secs(10),
        });
        let mut reader = Reader::new(text, &meter);
        reader.skip_declaration("version")?;
        reader.declarations(true)?;
        Ok(reader.own)
    }
}

/// Bytes as text, by the mark at their start or by what the declaration says. The ends of lines
/// are single, and there is no character that XML does not have.
fn decode(bytes: &[u8]) -> Result<Rc<str>, Fault> {
    let wide = |bytes: &[u8], pair: fn([u8; 2]) -> u16| {
        let units = bytes.chunks_exact(2).map(|two| pair([two[0], two[1]]));
        let text: Result<String, _> = char::decode_utf16(units).collect();
        let text = text.map_err(|_| Fault::new("the text is no UTF-16"))?;
        match bytes.len() % 2 {
            0 => Ok(text),
            _ => Err(Fault::new("the text is no UTF-16")),
        }
    };
    let plain = |bytes| std::str::from_utf8(bytes).map(Cow::Borrowed);
    let bad = |error: std::str::Utf8Error| {
        let before = &bytes[..error.valid_up_to().min(bytes.len())];
        let line = 1 + before.iter().filter(|byte| **byte == b'\n').count();
        Fault(format!("line {line}: the text is no UTF-8"))
    };
    let text: Cow<'_, str> = match bytes {
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes)?.into(),
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes)?.into(),
        [0, b'<', 0, b'?', ..] => wide(bytes, u16::from_be_bytes)?.into(),
        [b'<', 0, b'?', 0, ..] => wide(bytes, u16::from_le_bytes)?.into(),
        [0xef, 0xbb, 0xbf, rest @ ..] => plain(rest).map_err(bad)?,
        _ => match declared_encoding(bytes).as_deref() {
            None | Some("utf-8" | "utf8") => plain(bytes).map_err(bad)?,
            Some("us-ascii" | "ascii") if bytes.is_ascii() => plain(bytes).map_err(bad)?,
            Some("iso-8859-1" | "latin1" | "iso_8859-1" | "l1") => {
                bytes.iter().map(|byte| char::from(*byte)).collect()
            }
            Some("windows-1252" | "cp1252") => bytes.iter().map(|byte| western(*byte)).collect(),
            Some(name) => return Err(Fault(format!("the encoding \"{name}\" is not known"))),
        },
    };
    let is_wrong = |c: char| match c {
        '\t' | '\n' | '\r' => false,
        c => c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}'),
    };
    if let Some(at) = text.find(is_wrong) {
        let line = 1 + text[..at].matches('\n').count();
        return Err(Fault(format!(
            "line {line}: a character that XML does not have"
        )));
    }
    if text.contains('\r') {
        return Ok(text.replace("\r\n", "\n").replace('\r', "\n").into());
    }
    Ok(text.into())
}
/// Windows-1252, as the WHATWG's table has it.
fn western(byte: u8) -> char {
    const HIGH: [u16; 32] = [
        0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
        0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
        0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
    ];
    match byte {
        0x80..=0x9f => char::from_u32(HIGH[usize::from(byte - 0x80)].into()).unwrap_or(' '),
        _ => char::from(byte),
    }
}
/// The name of the encoding in an XML declaration, in small letters.
fn declared_encoding(bytes: &[u8]) -> Option<String> {
    let head = bytes.strip_prefix(b"<?xml")?;
    let end = head.windows(2).take(400).position(|two| two == b"?>")?;
    let head = std::str::from_utf8(&head[..end]).ok()?;
    let value = head.split_once("encoding")?.1.trim_start();
    let value = value.strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let name = value[1..].split(quote).next()?;
    Some(name.to_ascii_lowercase())
}

/// One text that is being read: the document, or an entity in it.
struct Input {
    text: Rc<str>,
    at: usize,
    /// How many elements were open at its start.
    depth: usize,
    name: Rc<str>,
}
struct Reader<'a> {
    input: Input,
    outer: Vec<Input>,
    own: Entities,
    meter: &'a Meter,
    /// How many bytes entities have brought, and may bring.
    brought: usize,
    most: usize,
    /// Declarations that are not here might say more.
    is_partial: bool,
    /// How many bytes of names the meter knows.
    named: usize,
    /// How far the lines are counted, for one who wants to know them.
    counted: Option<(usize, u32)>,
}

const SPACE: [char; 3] = [' ', '\n', '\t'];
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\n' | b'\t' | b'\r')
}
/// Without spaces at the ends, and with single ones in between.
fn words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split(' ').filter(|word| !word.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

impl<'a> Reader<'a> {
    fn new(text: Rc<str>, meter: &'a Meter) -> Self {
        Self {
            most: 1_000_000 + 10 * text.len(),
            input: Input {
                text,
                at: 0,
                depth: 0,
                name: "".into(),
            },
            outer: Vec::new(),
            own: Entities::default(),
            meter,
            brought: 0,
            is_partial: false,
            named: 0,
            counted: None,
        }
    }
    fn bad<T>(&self, why: impl std::fmt::Display) -> Result<T, Fault> {
        let first = self.outer.first().unwrap_or(&self.input);
        let line = 1 + first.text.as_bytes()[..first.at]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count();
        Err(Fault(format!("line {line}: {why}")))
    }
    fn rest(&self) -> &str {
        &self.input.text[self.input.at..]
    }
    fn peek(&self) -> Option<u8> {
        self.input.text.as_bytes().get(self.input.at).copied()
    }
    fn takes(&mut self, text: &str) -> bool {
        let is_here = self.input.text.as_bytes()[self.input.at..].starts_with(text.as_bytes());
        self.input.at += if is_here { text.len() } else { 0 };
        is_here
    }
    fn expect(&mut self, text: &str) -> Result<(), Fault> {
        match self.takes(text) {
            true => Ok(()),
            false => self.bad(format!("\"{text}\" is missing")),
        }
    }
    fn space(&mut self) -> bool {
        let bytes = self.input.text.as_bytes();
        let from = self.input.at;
        while bytes.get(self.input.at).is_some_and(|byte| is_space(*byte)) {
            self.input.at += 1;
        }
        self.input.at > from
    }
    fn need_space(&mut self) -> Result<(), Fault> {
        match self.space() {
            true => Ok(()),
            false => self.bad("a space is missing"),
        }
    }
    /// A name, as a range of the text that is being read.
    fn name(&mut self) -> Result<std::ops::Range<usize>, Fault> {
        let from = self.input.at;
        let bytes = self.input.text.as_bytes();
        let mut at = from;
        // Most names have only these.
        let is_usual = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_uppercase();
        while bytes.get(at).is_some_and(is_usual) {
            at += 1;
        }
        let is_over = match bytes.get(at) {
            Some(byte) => matches!(byte, b' ' | b'>' | b'=' | b'/' | b';' | b'\n'),
            None => true,
        };
        if at == from || !is_over {
            at = from + name_length(self.rest());
        }
        if at == from {
            return self.bad("a name is missing");
        }
        self.input.at = at;
        Ok(from..at)
    }
    fn named(&mut self) -> Result<Box<str>, Fault> {
        let range = self.name()?;
        Ok(self.input.text[range].into())
    }
    fn quoted(&mut self) -> Result<std::ops::Range<usize>, Fault> {
        let quote = match self.peek() {
            Some(quote @ (b'"' | b'\'')) => quote,
            _ => return self.bad("a quote is missing"),
        };
        let from = self.input.at + 1;
        let bytes = &self.input.text.as_bytes()[from..];
        let Some(length) = bytes.iter().position(|byte| *byte == quote) else {
            return self.bad("a quote has no end");
        };
        self.input.at = from + length + 1;
        Ok(from..from + length)
    }
    /// What is up to a mark, and go on behind the mark.
    fn up_to(&mut self, mark: &str, what: &str) -> Result<std::ops::Range<usize>, Fault> {
        let from = self.input.at;
        let Some(length) = self.rest().find(mark) else {
            return self.bad(format!("{what} has no end"));
        };
        self.input.at = from + length + mark.len();
        Ok(from..from + length)
    }
    /// The declaration at the start of a document, or of a file with entities.
    fn skip_declaration(&mut self, first: &str) -> Result<(), Fault> {
        let text = self.input.text.clone();
        if !text.starts_with("<?xml") || !text[5..].starts_with(SPACE) {
            return Ok(());
        }
        self.input.at = 5;
        let range = self.up_to("?>", "the declaration")?;
        let mut rest = text[range].trim_matches(SPACE);
        let mut order = ["version", "encoding", "standalone"].into_iter();
        let mut is_first = true;
        while !rest.is_empty() {
            let (name, value) = rest.split_once('=').unwrap_or((rest, ""));
            let (name, value) = (
                name.trim_end_matches(SPACE),
                value.trim_start_matches(SPACE),
            );
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
            let value = quote.and_then(|quote| value[1..].split_once(quote));
            let is_known = order.any(|own| own == name);
            let is_right = value.is_some_and(|(value, _)| match name {
                "version" => value.strip_prefix("1.").is_some_and(|minor| {
                    !minor.is_empty() && minor.bytes().all(|byte| byte.is_ascii_digit())
                }),
                "standalone" => matches!(value, "yes" | "no"),
                _ => value.starts_with(|c: char| c.is_ascii_alphabetic()),
            });
            if !is_known || !is_right || is_first && first == "version" && name == "standalone" {
                return self.bad("the declaration of XML is wrong");
            }
            is_first = false;
            let behind = value.map_or("", |(_, rest)| rest);
            rest = behind.trim_start_matches(SPACE);
            if !rest.is_empty() && rest.len() == behind.len() {
                return self.bad("the declaration of XML is wrong");
            }
        }
        Ok(())
    }
    /// What &#...; stands for. The start is behind the "&#".
    fn number(&mut self) -> Result<char, Fault> {
        let is_hex = self.takes("x");
        let range = self.up_to(";", "a reference")?;
        let digits = &self.input.text[range];
        let base = if is_hex { 16 } else { 10 };
        let is_right = !digits.is_empty() && digits.chars().all(|c| c.is_digit(base));
        let number = u32::from_str_radix(digits, base).ok().filter(|_| is_right);
        let found = number.and_then(char::from_u32);
        let is_xml = |c: &char| match *c {
            '\t' | '\n' | '\r' => true,
            c => c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'),
        };
        match found.filter(is_xml) {
            Some(c) => Ok(c),
            None => self.bad("a reference to a character that XML does not have"),
        }
    }
    /// Read an entity next, and what is behind its name once it is over.
    fn enter(&mut self, name: &str, text: Rc<str>, depth: usize) -> Result<(), Fault> {
        let is_open = |input: &Input| &*input.name == name;
        if self.outer.iter().any(is_open) || is_open(&self.input) {
            return self.bad(format!("the entity \"{name}\" has itself in it"));
        }
        self.brought += text.len() + 16;
        if self.brought > self.most || self.outer.len() > 40 {
            return self.bad("the entities bring too much");
        }
        let input = Input {
            text,
            at: 0,
            depth,
            name: name.into(),
        };
        self.outer.push(std::mem::replace(&mut self.input, input));
        Ok(())
    }

    /// Declarations up to the end of the text, or to the bracket behind those in a document.
    fn declarations(&mut self, is_file: bool) -> Result<(), Fault> {
        let mut included = 0;
        loop {
            self.meter.step()?;
            self.space();
            if self.peek().is_none() {
                match self.outer.pop() {
                    Some(outer) => {
                        self.input = outer;
                        continue;
                    }
                    None if is_file && included == 0 => return Ok(()),
                    None => return self.bad("the declarations have no end"),
                }
            }
            if self.outer.is_empty() && !is_file && self.takes("]") {
                return Ok(());
            }
            if self.takes("%") {
                let name = self.named()?;
                self.expect(";")?;
                match self.own.parameter.get(&name).map(|own| own.text.clone()) {
                    Some(Some(text)) => self.enter(&format!("%{name}"), text, 0)?,
                    _ => self.is_partial = true,
                }
            } else if self.takes("<!--") {
                self.comment()?;
            } else if self.takes("<?") {
                self.instruction()?;
            } else if self.takes("<!ENTITY") {
                self.entity()?;
            } else if self.takes("<!ATTLIST") {
                self.list()?;
            } else if self.takes("<!ELEMENT") || self.takes("<!NOTATION") {
                self.need_space()?;
                self.name()?;
                self.skip_to_end()?;
            } else if is_file && self.takes("<![") {
                self.space();
                let kind = self.named()?;
                self.space();
                self.expect("[")?;
                match &*kind {
                    "INCLUDE" => included += 1,
                    "IGNORE" => self.ignore()?,
                    _ => return self.bad("a section is neither INCLUDE nor IGNORE"),
                }
            } else if included > 0 && self.takes("]]>") {
                included -= 1;
            } else {
                return self.bad("a declaration is wrong");
            }
        }
    }
    fn ignore(&mut self) -> Result<(), Fault> {
        let mut open = 1;
        while open > 0 {
            let Some(length) = self.rest().find(['<', ']']) else {
                return self.bad("a section has no end");
            };
            self.input.at += length;
            if self.takes("<![") {
                open += 1;
            } else if self.takes("]]>") {
                open -= 1;
            } else {
                self.input.at += 1;
            }
        }
        Ok(())
    }
    /// The end of a declaration that says nothing that counts here.
    fn skip_to_end(&mut self) -> Result<(), Fault> {
        loop {
            match self.peek() {
                Some(b'"' | b'\'') => drop(self.quoted()?),
                Some(b'>') => {
                    self.input.at += 1;
                    return Ok(());
                }
                None | Some(b'<') => return self.bad("a declaration has no end"),
                _ => self.input.at += 1,
            }
        }
    }
    /// SYSTEM or PUBLIC with what is behind it, as the address.
    fn outside(&mut self) -> Result<Option<Box<str>>, Fault> {
        if self.takes("PUBLIC") {
            self.need_space()?;
            self.quoted()?;
        } else if !self.takes("SYSTEM") {
            return Ok(None);
        }
        self.need_space()?;
        let range = self.quoted()?;
        Ok(Some(self.input.text[range].into()))
    }
    fn entity(&mut self) -> Result<(), Fault> {
        self.need_space()?;
        let is_parameter = self.takes("%");
        if is_parameter {
            self.need_space()?;
        }
        let name = self.named()?;
        if name.contains(':') {
            return self.bad("the name of an entity has a colon");
        }
        self.need_space()?;
        let mut unparsed = None;
        let text = match self.outside()? {
            Some(address) => {
                let has_space = self.space();
                if self.takes("NDATA") {
                    self.need_space()?;
                    self.name()?;
                    unparsed = Some(address);
                    if !has_space || is_parameter {
                        return self.bad("a declaration is wrong");
                    }
                }
                None
            }
            None => {
                let range = self.quoted()?;
                let text = self.input.text.clone();
                let mut value = String::new();
                self.value_of_entity(&text[range], 0, &mut value)?;
                Some(value.into())
            }
        };
        self.space();
        self.expect(">")?;
        let entity = Entity { text, unparsed };
        self.meter
            .take(entity.text.as_ref().map_or(0, |text| text.len()) + 100)?;
        let list = match is_parameter {
            true => &mut self.own.parameter,
            false => &mut self.own.general,
        };
        // The first declaration counts.
        list.entry(name).or_insert(entity);
        Ok(())
    }
    /// The text of an entity: numbers of characters and entities for declarations are replaced
    /// at once, and other entities where they are used.
    fn value_of_entity(&mut self, text: &str, depth: usize, out: &mut String) -> Result<(), Fault> {
        if depth > 40 {
            return self.bad("the entities bring too much");
        }
        let mut rest = text;
        while let Some(at) = rest.find(['&', '%']) {
            out.push_str(&rest[..at]);
            let reference = &rest[at..];
            let Some(end) = reference.find(';') else {
                return self.bad("a reference has no end");
            };
            if reference.starts_with("&#") {
                let input = Input {
                    text: reference[2..=end].into(),
                    at: 0,
                    depth: 0,
                    name: "".into(),
                };
                let before = std::mem::replace(&mut self.input, input);
                let c = self.number();
                self.input = before;
                match c {
                    Ok(c) => out.push(c),
                    Err(_) => return self.bad("a reference to a character that XML does not have"),
                }
            } else if reference.starts_with('&') {
                if split(&reference[1..end]).is_none() {
                    return self.bad("a reference is wrong");
                }
                out.push_str(&reference[..=end]);
            } else {
                let found = self.own.parameter.get(&reference[1..end]);
                let Some(text) = found.and_then(|own| own.text.clone()) else {
                    return self.bad(format!("the entity \"{}\" is not here", &reference[..end]));
                };
                self.brought += text.len() + 16;
                if self.brought > self.most {
                    return self.bad("the entities bring too much");
                }
                self.value_of_entity(&text, depth + 1, out)?;
            }
            rest = &reference[end + 1..];
        }
        out.push_str(rest);
        Ok(())
    }
    /// The attributes of an element: their types and their defaults.
    fn list(&mut self) -> Result<(), Fault> {
        self.need_space()?;
        let element = self.named()?;
        loop {
            let has_space = self.space();
            if self.takes(">") {
                return Ok(());
            }
            if !has_space {
                return self.bad("a space is missing");
            }
            let name = self.named()?;
            self.need_space()?;
            let (mut is_words, mut is_id) = (true, false);
            if self.takes("(") || self.takes("NOTATION") {
                self.up_to(")", "a list")?;
            } else {
                match &*self.named()? {
                    "CDATA" => is_words = false,
                    "ID" => is_id = true,
                    "IDREF" | "IDREFS" | "ENTITY" | "ENTITIES" | "NMTOKEN" | "NMTOKENS" => (),
                    _ => return self.bad("the type of an attribute is wrong"),
                }
            }
            self.need_space()?;
            let is_fixed = self.takes("#FIXED");
            if is_fixed {
                self.need_space()?;
            }
            let has_none = !is_fixed && (self.takes("#REQUIRED") || self.takes("#IMPLIED"));
            let default = if has_none {
                None
            } else {
                let range = self.quoted()?;
                let text = self.input.text.clone();
                let mut value = String::new();
                self.value(&text[range], &mut Vec::new(), &mut value)?;
                Some(if is_words { words(&value) } else { value })
            };
            let size = default.as_ref().map_or(0, String::len);
            self.meter.take(size + name.len() + 64)?;
            let list = self.own.lists.entry(element.clone()).or_default();
            if list.len() > 1000 {
                return self.bad("an element has too many attributes");
            }
            if !list.iter().any(|own| own.name == name) {
                list.push(Declared {
                    name,
                    is_words,
                    is_id,
                    default: default.map(Into::into),
                });
            }
        }
    }
    fn comment(&mut self) -> Result<std::ops::Range<usize>, Fault> {
        let range = self.up_to("--", "a comment")?;
        self.expect(">")?;
        Ok(range)
    }
    /// The name of an instruction, and what it says.
    fn instruction(&mut self) -> Result<(std::ops::Range<usize>, std::ops::Range<usize>), Fault> {
        let name = self.name()?;
        let text = &self.input.text[name.clone()];
        if text.eq_ignore_ascii_case("xml") || text.contains(':') {
            return self.bad("the name of an instruction is wrong");
        }
        if !self.space() && !self.rest().starts_with("?>") {
            return self.bad("a space is missing");
        }
        Ok((name, self.up_to("?>", "an instruction")?))
    }
    fn predefined(name: &str) -> Option<char> {
        Some(match name {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => return None,
        })
    }
    /// The text of an entity in a document.
    fn general(&self, name: &str, more: Option<&Entities>) -> Result<Rc<str>, Fault> {
        let own = self.own.general.get(name);
        let own = own.or_else(|| more.and_then(|more| more.general.get(name)));
        match own {
            None => self.bad(format!("the entity \"{name}\" is not declared")),
            Some(Entity { text: None, .. }) => {
                self.bad(format!("the entity \"{name}\" is outside, and not read"))
            }
            Some(Entity {
                text: Some(text), ..
            }) => Ok(text.clone()),
        }
    }
    /// The value of an attribute, with what its references stand for.
    fn value(
        &mut self,
        text: &str,
        open: &mut Vec<Rc<str>>,
        out: &mut String,
    ) -> Result<(), Fault> {
        self.value_with(text, None, open, out)
    }
    fn value_with(
        &mut self,
        text: &str,
        more: Option<&Entities>,
        open: &mut Vec<Rc<str>>,
        out: &mut String,
    ) -> Result<(), Fault> {
        let mut rest = text;
        while let Some(at) = rest.find(['&', '<', '\n', '\t']) {
            out.push_str(&rest[..at]);
            match rest.as_bytes()[at] {
                b'<' => return self.bad("the value of an attribute has a <"),
                b'&' => (),
                _ => {
                    out.push(' ');
                    rest = &rest[at + 1..];
                    continue;
                }
            }
            let reference = &rest[at..];
            let Some(end) = reference.find(';') else {
                return self.bad("a reference has no end");
            };
            let name = &reference[1..end];
            rest = &reference[end + 1..];
            if let Some(digits) = name.strip_prefix('#') {
                let input = Input {
                    text: format!("{digits};").into(),
                    at: 0,
                    depth: 0,
                    name: "".into(),
                };
                let before = std::mem::replace(&mut self.input, input);
                let c = self.number();
                self.input = before;
                match c {
                    Ok(c) => out.push(c),
                    Err(_) => return self.bad("a reference to a character that XML does not have"),
                }
            } else if let Some(c) = Self::predefined(name) {
                out.push(c);
            } else {
                if name.is_empty() || name_length(name) != name.len() {
                    return self.bad("a reference is wrong");
                }
                let text = self.general(name, more)?;
                if open.iter().any(|own| **own == *name) {
                    return self.bad(format!("the entity \"{name}\" has itself in it"));
                }
                self.brought += text.len() + 16;
                if self.brought > self.most || open.len() > 40 {
                    return self.bad("the entities bring too much");
                }
                open.push(name.into());
                self.value_with(&text, more, open, out)?;
                open.pop();
            }
        }
        out.push_str(rest);
        Ok(())
    }
}

/// One attribute of a start tag.
struct Own {
    name: std::ops::Range<usize>,
    /// Its value, where that is not as it stands in the text.
    changed: Option<String>,
    plain: std::ops::Range<usize>,
}

/// Read a document. MORE has entities for one that names declarations outside.
pub fn read(
    bytes: &[u8],
    names: &mut Names,
    meter: &Meter,
    more: Option<&Entities>,
    from: &str,
) -> Result<(Tree, usize), Fault> {
    read_as(bytes, names, meter, more, from, None)
}
/// Read a document, and keep the lines of its elements.
pub fn read_with_lines(
    bytes: &[u8],
    names: &mut Names,
    meter: &Meter,
    from: &str,
) -> Result<(Tree, usize), Fault> {
    read_as(bytes, names, meter, None, from, Some((0, 1)))
}
fn read_as(
    bytes: &[u8],
    names: &mut Names,
    meter: &Meter,
    more: Option<&Entities>,
    from: &str,
    counted: Option<(usize, u32)>,
) -> Result<(Tree, usize), Fault> {
    let text = decode(bytes)?;
    meter.take(text.len())?;
    let length = text.len();
    let mut reader = Reader::new(text, meter);
    let mut out = Builder::new(from.into());
    reader.named = names.size;
    reader.counted = counted;
    reader.skip_declaration("version")?;
    reader.document(names, more, &mut out)?;
    for (name, entity) in &reader.own.general {
        if let Some(address) = &entity.unparsed {
            out.tree.unparsed.insert(name.clone(), address.clone());
        }
    }
    meter.take(names.size - reader.named)?;
    meter.give(length);
    Ok(out.finish())
}

impl Reader<'_> {
    fn document(
        &mut self,
        names: &mut Names,
        more: Option<&Entities>,
        out: &mut Builder,
    ) -> Result<(), Fault> {
        let (mut has_element, mut has_type) = (false, false);
        // What is outside counts once the document says that there is something.
        let mut more = (None, more);
        loop {
            self.space();
            if self.peek().is_none() {
                return match has_element {
                    true => Ok(()),
                    false => self.bad("the document has no element"),
                };
            }
            if self.takes("<!--") {
                let range = self.comment()?;
                out.other(Kind::Comment, 0, &self.input.text[range], self.meter)?;
            } else if self.takes("<?") {
                self.put_instruction(names, out)?;
            } else if !has_type && !has_element && self.takes("<!DOCTYPE") {
                has_type = true;
                self.need_space()?;
                self.name()?;
                self.space();
                if self.outside()?.is_some() {
                    // The file with entities stands for what is outside.
                    more.0 = more.1;
                    self.is_partial = true;
                }
                self.space();
                if self.takes("[") {
                    self.declarations(false)?;
                    if self.is_partial {
                        more.0 = more.1;
                    }
                    self.space();
                }
                self.expect(">")?;
            } else if !has_element && self.peek() == Some(b'<') {
                has_element = true;
                self.content(names, more.0, out)?;
            } else {
                return self.bad(match has_element {
                    true => "there is something behind the document",
                    false => "the document does not begin with an element",
                });
            }
        }
    }
    fn put_instruction(&mut self, names: &mut Names, out: &mut Builder) -> Result<(), Fault> {
        let (name, range) = self.instruction()?;
        let name = names.of("", &self.input.text[name]);
        out.other(Kind::Instruction, name, &self.input.text[range], self.meter)
    }
    /// The first element, with all that is in it.
    fn content(
        &mut self,
        names: &mut Names,
        more: Option<&Entities>,
        out: &mut Builder,
    ) -> Result<(), Fault> {
        // The names of the elements that are open, as they stand in the text.
        let mut open: Vec<(Name, Word)> = Vec::new();
        let mut list = Vec::new();
        loop {
            self.meter.step()?;
            let text = self.input.text.clone();
            let bytes = text.as_bytes();
            let from = self.input.at;
            // Text up to the next mark.
            let mut at = from;
            while at < bytes.len() && !matches!(bytes[at], b'<' | b'&') {
                if bytes[at] == b'>' && at >= from + 2 && &bytes[at - 2..at] == b"]]" {
                    return self.bad("the text has a ]]>");
                }
                at += 1;
            }
            self.input.at = at;
            if at > from {
                out.text(&text[from..at], false, self.meter)?;
            }
            let Some(mark) = bytes.get(at) else {
                if open.len() != self.input.depth {
                    return self.bad("an element has no end");
                }
                match self.outer.pop() {
                    Some(outer) => self.input = outer,
                    None => return self.bad("an element has no end"),
                }
                continue;
            };
            if *mark == b'&' {
                self.input.at += 1;
                if self.takes("#") {
                    let c = self.number()?;
                    out.text(c.encode_utf8(&mut [0; 4]), false, self.meter)?;
                    continue;
                }
                let name = self.name()?;
                self.expect(";")?;
                let name = &text[name];
                match Self::predefined(name) {
                    Some(c) => out.text(c.encode_utf8(&mut [0; 4]), false, self.meter)?,
                    None => {
                        let entity = self.general(name, more)?;
                        self.enter(name, entity, open.len())?;
                    }
                }
                continue;
            }
            match bytes.get(at + 1) {
                Some(b'/') => {
                    self.input.at += 2;
                    let name = self.name()?;
                    self.space();
                    self.expect(">")?;
                    let name = &text[name];
                    let is_right = open.pop().is_some_and(|(own, prefix)| {
                        let (prefix, local) = (names.text(prefix), names.local(own));
                        match prefix {
                            "" => name == local,
                            _ => name
                                .strip_prefix(prefix)
                                .is_some_and(|rest| rest.strip_prefix(':') == Some(local)),
                        }
                    });
                    if !is_right || open.len() < self.input.depth {
                        return self.bad(format!("</{name}> does not end what is open"));
                    }
                    out.end();
                    if open.is_empty() {
                        return Ok(());
                    }
                }
                Some(b'!') => {
                    if self.takes("<!--") {
                        let range = self.comment()?;
                        out.other(Kind::Comment, 0, &text[range], self.meter)?;
                    } else if self.takes("<![CDATA[") {
                        let range = self.up_to("]]>", "a CDATA section")?;
                        out.text(&text[range], false, self.meter)?;
                    } else {
                        return self.bad("a < is wrong");
                    }
                }
                Some(b'?') => {
                    self.input.at += 2;
                    self.put_instruction(names, out)?;
                }
                _ => {
                    self.input.at += 1;
                    let name = self.element(&text, names, more, out, &mut list)?;
                    if self.takes("/>") {
                        out.end();
                        if open.is_empty() {
                            return Ok(());
                        }
                    } else {
                        self.expect(">")?;
                        open.push(name);
                    }
                }
            }
        }
    }
    /// A start tag, up to its end.
    fn element(
        &mut self,
        text: &Rc<str>,
        names: &mut Names,
        more: Option<&Entities>,
        out: &mut Builder,
        list: &mut Vec<Own>,
    ) -> Result<(Name, Word), Fault> {
        list.clear();
        let element = self.name()?;
        loop {
            let has_space = self.space();
            if matches!(self.peek(), Some(b'>' | b'/') | None) {
                break;
            }
            if !has_space {
                return self.bad("a space is missing");
            }
            self.meter.step()?;
            let name = self.name()?;
            self.space();
            self.expect("=")?;
            self.space();
            let plain = self.quoted()?;
            let value = &text[plain.clone()];
            let is_plain = !value
                .bytes()
                .any(|byte| matches!(byte, b'&' | b'<' | b'\n' | b'\t'));
            let changed = if is_plain {
                None
            } else {
                let mut changed = String::new();
                self.value_with(value, more, &mut Vec::new(), &mut changed)?;
                Some(changed)
            };
            list.push(Own {
                name,
                changed,
                plain,
            });
        }
        let is_twice = if list.len() < 12 {
            let names = |at: usize| &text[list[at].name.clone()];
            (1..list.len()).any(|at| (0..at).any(|before| names(before) == names(at)))
        } else {
            let mut seen = HashSet::new();
            !list.iter().all(|own| seen.insert(&text[own.name.clone()]))
        };
        if is_twice {
            return self.bad("an attribute is there twice");
        }
        let element = &text[element];
        let Some((prefix, local)) = split(element) else {
            return self.bad(format!("the name \"{element}\" is wrong"));
        };
        let prefix = names.word(prefix);
        let local = names.word(local);
        out.start(0, prefix, self.meter)?;
        if let Some((at, line)) = self.counted {
            let first = self.outer.first().unwrap_or(&self.input);
            let new = &first.text.as_bytes()[at..first.at];
            let line = line + new.iter().filter(|byte| **byte == b'\n').count() as u32;
            self.counted = Some((first.at, line));
            out.tree.lines.push((out.open, line));
        }
        // The types and the defaults that the declarations have, of both files.
        let own = std::mem::take(&mut self.own.lists);
        let lists = [
            own.get(element),
            more.and_then(|more| more.lists.get(element)),
        ];
        let declared = || lists.iter().flatten().flat_map(|list| list.iter());
        let result = self.attributes(text, names, out, list, declared);
        self.own.lists = own;
        result?;
        let Some(space) = out.tree.uri(out.tree.item(out.open).scope, prefix) else {
            return self.bad(format!("the prefix of \"{element}\" is not declared"));
        };
        let name = names.name(space, local);
        if names.size > self.named + 4096 {
            self.meter.take(names.size - self.named)?;
            self.named = names.size;
        }
        out.tree.items[out.open as usize].name = name;
        Ok((name, prefix))
    }
    fn attributes<'d, D: Iterator<Item = &'d Declared>>(
        &mut self,
        text: &Rc<str>,
        names: &mut Names,
        out: &mut Builder,
        list: &[Own],
        declared: impl Fn() -> D,
    ) -> Result<(), Fault> {
        let types = declared().count();
        let has_types = types > 0;
        // Each one is looked for among the others.
        self.meter.work(types * (types + list.len()) / 16)?;
        let mut all: Vec<(&str, Cow<'_, str>, bool)> = Vec::with_capacity(list.len());
        for own in list {
            let name = &text[own.name.clone()];
            let mut value = match &own.changed {
                Some(changed) => Cow::Borrowed(&changed[..]),
                None => Cow::Borrowed(&text[own.plain.clone()]),
            };
            let mut is_id = name == "xml:id";
            if let Some(kind) = declared().find(|kind| &*kind.name == name) {
                is_id |= kind.is_id;
                if kind.is_words {
                    value = words(&value).into();
                }
            }
            all.push((name, value, is_id));
        }
        if has_types {
            for kind in declared() {
                let Some(default) = &kind.default else {
                    continue;
                };
                if !all.iter().any(|(name, ..)| *name == &*kind.name) {
                    all.push((&kind.name, Cow::Borrowed(default), kind.is_id));
                }
            }
        }
        // The namespaces first, since they count for the names beside them.
        let mut others = 0;
        for (name, value, _) in &all {
            let prefix = match name.strip_prefix("xmlns") {
                Some("") => "",
                Some(rest) if rest.starts_with(':') => &rest[1..],
                _ => {
                    others += 1;
                    continue;
                }
            };
            let is_xml = prefix == "xml";
            let is_wrong = prefix == "xmlns"
                || !prefix.is_empty() && value.is_empty()
                || name.len() > 5 && !is_simple(prefix)
                || is_xml != (*value == XML_URI)
                || *value == "http://www.w3.org/2000/xmlns/";
            if is_wrong {
                return self.bad(format!("the namespace in \"{name}\" is wrong"));
            }
            if !is_xml {
                let (prefix, uri) = (names.word(prefix), names.word(value));
                if !out.declare(prefix, uri) {
                    return self.bad("there are too many namespaces");
                }
            }
        }
        if others == 0 {
            return Ok(());
        }
        let first = out.tree.items.len();
        let scope = out.tree.item(out.open).scope;
        for (name, value, is_id) in &all {
            if name.starts_with("xmlns") && matches!(name.as_bytes().get(5), None | Some(b':')) {
                continue;
            }
            let Some((prefix, local)) = split(name) else {
                return self.bad(format!("the name \"{name}\" is wrong"));
            };
            let (prefix, local) = (names.word(prefix), names.word(local));
            let space = match prefix {
                EMPTY => Some(EMPTY),
                _ => out.tree.uri(scope, prefix),
            };
            let Some(space) = space else {
                return self.bad(format!("the prefix of \"{name}\" is not declared"));
            };
            let known = names.name(space, local);
            out.new_attribute(known, prefix, value);
            if *is_id {
                let open = out.open;
                out.tree.ids.entry((**value).into()).or_insert(open);
                self.meter.take(value.len() + 48)?;
            }
        }
        // Two prefixes can stand for one namespace.
        let own = &out.tree.items[first..];
        let is_twice = if own.len() < 12 {
            (1..own.len()).any(|at| own[..at].iter().any(|before| before.name == own[at].name))
        } else {
            let mut seen = HashSet::new();
            !own.iter().all(|item| seen.insert(item.name))
        };
        match is_twice {
            true => self.bad("an attribute is there twice"),
            false => Ok(()),
        }
    }
}
