//! ngx_http_charset_module: text in another character set than the one that it came in.
use crate::{conf::Level, serve::Exchange, value::Value};
use std::{collections::HashMap, rc::Rc};

/// What charset_map says of two character sets. The first one has a byte for each character.
pub struct Table {
    pub from: Vec<u8>,
    pub to: Vec<u8>,
    /// What a byte of the first set becomes, and nothing for one that has no counterpart.
    forth: Vec<Option<Vec<u8>>>,
    back: HashMap<Vec<u8>, u8>,
}
/// How a table is used.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// A byte becomes another.
    Byte {
        is_back: bool,
    },
    /// A byte becomes a character of UTF-8, or the other way.
    Wide,
    Narrow,
}

pub fn is_utf8(name: &[u8]) -> bool {
    name.eq_ignore_ascii_case(b"utf-8")
}

impl Table {
    pub fn new(from: &[u8], to: &[u8]) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            forth: vec![None; 256],
            back: HashMap::new(),
        }
    }
    pub fn add(&mut self, byte: u8, to: Vec<u8>) {
        self.back.insert(to.clone(), byte);
        self.forth[usize::from(byte)] = Some(to);
    }
    /// Whether it is for these two sets, and whether the other way around.
    pub fn joins(&self, one: &[u8], other: &[u8]) -> Option<bool> {
        let is = |own: &[u8], name: &[u8]| own.eq_ignore_ascii_case(name);
        match () {
            () if is(&self.from, one) && is(&self.to, other) => Some(false),
            () if is(&self.from, other) && is(&self.to, one) => Some(true),
            () => None,
        }
    }
}

/// The body of an answer on its way to another character set.
pub struct Recoder {
    way: Way,
    /// Each byte, where one becomes another.
    bytes: [u8; 256],
    table: Rc<Vec<Table>>,
    number: usize,
    /// The start of a character whose end is in the next part.
    rest: Vec<u8>,
}
impl Recoder {
    /// The way from one set to another, if there is a table for it.
    fn new(tables: &Rc<Vec<Table>>, from: &[u8], to: &[u8]) -> Option<Self> {
        let mut joined = tables.iter().map(|table| table.joins(from, to)).enumerate();
        let (number, is_back) = joined.find_map(|(number, way)| Some((number, way?)))?;
        let table = &tables[number];
        let way = match (is_utf8(&table.to), is_back) {
            (true, false) => Way::Wide,
            (true, true) => Way::Narrow,
            (false, is_back) => Way::Byte { is_back },
        };
        let mut bytes = std::array::from_fn(|byte| if byte < 0x80 { byte as u8 } else { b'?' });
        if let Way::Byte { is_back } = way {
            for (byte, to) in table.forth.iter().enumerate() {
                match to.as_deref() {
                    Some(&[to]) if is_back => bytes[usize::from(to)] = byte as u8,
                    Some(&[to]) => bytes[byte] = to,
                    _ => (),
                }
            }
        }
        Some(Self {
            way,
            bytes,
            table: Rc::clone(tables),
            number,
            rest: Vec::new(),
        })
    }
    /// Whether a body keeps its size, and each of its parts its place.
    pub fn keeps_size(&self) -> bool {
        matches!(self.way, Way::Byte { .. })
    }
    pub fn go(&mut self, mut block: Vec<u8>, is_last: bool) -> Vec<u8> {
        let table = &self.table[self.number];
        match self.way {
            Way::Byte { .. } => {
                for byte in &mut block {
                    *byte = self.bytes[usize::from(*byte)];
                }
                block
            }
            Way::Wide => {
                let mut out = Vec::with_capacity(block.len() + block.len() / 2);
                for byte in block {
                    match &table.forth[usize::from(byte)] {
                        Some(to) => out.extend(to),
                        None => out.push(self.bytes[usize::from(byte)]),
                    }
                }
                out
            }
            Way::Narrow => {
                self.rest.append(&mut block);
                let (mut out, mut text) = (Vec::with_capacity(self.rest.len()), &self.rest[..]);
                while !text.is_empty() {
                    let (known, size) = match std::str::from_utf8(text) {
                        Ok(known) => (known, 0),
                        Err(error) => {
                            let known = &text[..error.valid_up_to()];
                            // Nothing means that the end of the character is not here.
                            let size = error.error_len().unwrap_or(usize::MAX);
                            (std::str::from_utf8(known).unwrap_or_default(), size)
                        }
                    };
                    for one in known.chars() {
                        let mut room = [0; 4];
                        match table.back.get(one.encode_utf8(&mut room).as_bytes()) {
                            Some(byte) => out.push(*byte),
                            None if one.is_ascii() => out.push(one as u8),
                            None => out.extend(format!("&#{};", one as u32).as_bytes()),
                        }
                    }
                    text = &text[known.len()..];
                    match size {
                        0 => break,
                        usize::MAX => break,
                        size => {
                            out.push(b'?');
                            text = &text[size..];
                        }
                    }
                }
                self.rest = if is_last { Vec::new() } else { text.to_vec() };
                out
            }
        }
    }
}

impl Exchange {
    /// The type of an answer with the character set that the client gets, and what makes the
    /// body so, if it is in another one. A body that is FIXED cannot become another, and one that is
    /// the SAME in all of them does not have to.
    pub fn recoded(
        &mut self,
        kind: &[u8],
        is_fixed: bool,
        is_same: bool,
    ) -> (Vec<u8>, Option<Recoder>) {
        let settings = self.settings();
        let name = |x: &mut Self, value: &Option<Value>| {
            let name = value.as_ref().map(|value| x.expand(value));
            name.filter(|name| !name.is_empty())
        };
        let labeled = |kind: &[u8], name: &[u8]| [kind, b"; charset=", name].concat();
        let place = kind
            .windows(8)
            .position(|part| part.eq_ignore_ascii_case(b"charset="));
        let (bare, source, to) = match (place, self.charset.clone()) {
            (_, Some(charset)) => (kind, name(self, &settings.source_charset), Some(charset)),
            _ if !settings.charset_types.has(kind) => return (kind.into(), None),
            (None, None) => (
                kind,
                name(self, &settings.source_charset),
                name(self, &settings.charset),
            ),
            (Some(_), None) if !settings.override_charset => return (kind.into(), None),
            (Some(place), None) => {
                let own = kind[place + 8..].split(|byte| b"; ".contains(byte)).next();
                let own = own.unwrap_or_default().trim_ascii();
                let own = own.strip_prefix(b"\"").unwrap_or(own);
                let own = own.strip_suffix(b"\"").unwrap_or(own);
                let bare = kind[..place].trim_ascii_end();
                let bare = bare.strip_suffix(b";").unwrap_or(bare);
                (bare, Some(own.to_vec()), name(self, &settings.charset))
            }
        };
        let Some(to) = to else {
            return (kind.into(), None);
        };
        let other = source.filter(|source| !source.eq_ignore_ascii_case(&to));
        let Some(source) = other.filter(|_| is_fixed || !is_same) else {
            return (labeled(bare, &to), None);
        };
        if is_fixed {
            return (kind.into(), None);
        }
        let recoder = Recoder::new(&self.config.charsets, &source, &to);
        if recoder.is_none() {
            let (source, to) = (crate::log::shown(&source), crate::log::shown(&to));
            let text = format!("no \"charset_map\" between the charsets \"{source}\" and \"{to}\"");
            self.log(Level::Error, &(text + " while sending response to client"));
            return (kind.into(), None);
        }
        (labeled(bare, &to), recoder)
    }
}

#[test]
fn text_becomes_another() {
    let mut wide = Table::new(b"koi8-r", b"utf-8");
    let mut byte = Table::new(b"koi8-r", b"windows-1251");
    for (from, to, other) in [(0xc0, "ю", 0xfe), (0xc1, "а", 0xe0), (0xc2, "€", 0xe1)] {
        wide.add(from, to.into());
        byte.add(from, vec![other]);
    }
    let tables = Rc::new(vec![wide, byte]);
    let go = |from: &str, to: &str, parts: &[&[u8]]| {
        let mut own = Recoder::new(&tables, from.as_bytes(), to.as_bytes()).unwrap();
        let last = parts.len() - 1;
        let parts = parts.iter().enumerate();
        let parts = parts.map(|(at, part)| own.go(part.to_vec(), at == last));
        parts.collect::<Vec<_>>().concat()
    };
    let text = b"a\xc0b\xc1\xc2\xd0z";
    assert_eq!(go("koi8-r", "UTF-8", &[text]), "aюbа€?z".as_bytes());
    let narrow = "юа€Жz😀".as_bytes();
    for at in 0..narrow.len() {
        let (one, other) = narrow.split_at(at);
        assert_eq!(
            go("utf-8", "KOI8-R", &[one, other]),
            b"\xc0\xc1\xc2&#1046;z&#128512;"
        );
    }
    assert_eq!(go("utf-8", "koi8-r", &[b"\xff\xfez", b"ok\xd1"]), b"??zok");
    assert_eq!(go("koi8-r", "windows-1251", &[text]), b"a\xfeb\xe0\xe1?z");
    assert_eq!(
        go("windows-1251", "koi8-r", &[b"\xfe\xe0\xe1\xe2"]),
        b"\xc0\xc1\xc2?"
    );
    assert!(Recoder::new(&tables, b"utf-8", b"windows-1251").is_none());
}
