//! S-expressions, the lists that hold a private key in its file (RFC 9804): the canonical form,
//! which digests and ciphers work on, and the one with words and hexadecimal numbers for a file.
use bu_secret::Secret;

/// A list, or bytes that may be a secret.
pub enum Item {
    Atom(Secret),
    List(Vec<Item>),
}
/// Lists in lists beyond this are no key.
const DEEPEST: usize = 16;

pub fn atom(own: impl AsRef<[u8]>) -> Item {
    Item::Atom(Secret(own.as_ref().to_vec()))
}
/// A word with a value, which most of the lists are.
pub fn pair(name: &str, value: impl AsRef<[u8]>) -> Item {
    Item::List(vec![atom(name), atom(value)])
}
impl Item {
    pub fn list(&self) -> Option<&[Self]> {
        match self {
            Self::List(own) => Some(own),
            Self::Atom(_) => None,
        }
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Atom(own) => Some(own),
            Self::List(_) => None,
        }
    }
    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(self.bytes()?).ok()
    }
    /// The word that a list begins with.
    pub fn name(&self) -> &[u8] {
        let first = self.list().and_then(<[Self]>::first);
        first.and_then(Self::bytes).unwrap_or_default()
    }
    /// The list with this name within a list.
    pub fn find(&self, name: &str) -> Option<&Self> {
        let mut all = self.list()?.iter();
        all.find(|own| own.name() == name.as_bytes())
    }
    /// The value of the list with this name.
    pub fn value(&self, name: &str) -> Option<&[u8]> {
        self.find(name)?.list()?.get(1)?.bytes()
    }
    pub fn canonical(&self, out: &mut Vec<u8>) {
        match self {
            Self::Atom(own) => {
                out.extend(format!("{}:", own.len()).bytes());
                out.extend(&own[..]);
            }
            Self::List(all) => {
                out.push(b'(');
                all.iter().for_each(|own| own.canonical(out));
                out.push(b')');
            }
        }
    }
    /// How many bytes `canonical` gives at most, so that no copy of a secret stays behind.
    pub fn size(&self) -> usize {
        match self {
            Self::Atom(own) => own.len() + 21,
            Self::List(all) => 2 + all.iter().map(Self::size).sum::<usize>(),
        }
    }
    /// The form with words. Each line but the first begins with a space, as a file has it.
    pub fn told(&self, out: &mut Vec<u8>) {
        match self {
            Self::Atom(own) => {
                let is_word = |b: &u8| b.is_ascii_alphanumeric() || b"-./_:*+=".contains(b);
                let first = own.first().is_some_and(|b| !b.is_ascii_digit());
                if first && own.iter().all(is_word) {
                    return out.extend(&own[..]);
                }
                if !own.is_empty() && own.len() < 24 && own.iter().all(is_word) {
                    out.push(b'"');
                    out.extend(&own[..]);
                    return out.push(b'"');
                }
                out.push(b'#');
                for (at, b) in own.iter().enumerate() {
                    if at > 0 && at % 34 == 0 {
                        out.extend(b"\n  ");
                    }
                    out.extend([b >> 4, b & 15].map(|own| b"0123456789ABCDEF"[usize::from(own)]));
                }
                out.push(b'#');
            }
            Self::List(all) => {
                out.push(b'(');
                for (at, own) in all.iter().enumerate() {
                    let long = own.bytes().is_some_and(|own| own.len() > 23);
                    if at > 0 {
                        out.extend(match own.list() {
                            Some(_) => &b"\n "[..],
                            None if long => b"\n  ",
                            None => b" ",
                        });
                    }
                    own.told(out);
                }
                out.push(b')');
            }
        }
    }
    /// One of any form, with nothing but white space behind it.
    pub fn read(raw: &[u8]) -> Option<Self> {
        let mut rest = raw;
        let own = item(&mut rest, 0)?;
        rest.iter()
            .all(|b| b.is_ascii_whitespace() || *b == 0)
            .then_some(own)
    }
}
fn item(rest: &mut &[u8], depth: usize) -> Option<Item> {
    *rest = rest.trim_ascii_start();
    let (first, after) = rest.split_first()?;
    let until = |end: u8| after.iter().position(|b| *b == end);
    match first {
        b'(' if depth < DEEPEST => {
            *rest = after;
            let mut all = Vec::new();
            loop {
                *rest = rest.trim_ascii_start();
                if let Some(after) = rest.strip_prefix(b")") {
                    *rest = after;
                    return Some(Item::List(all));
                }
                all.push(item(rest, depth + 1)?);
            }
        }
        b'#' => {
            let end = until(b'#')?;
            let digits = after[..end].iter().filter(|b| !b.is_ascii_whitespace());
            let mut own = Secret(Vec::with_capacity(end / 2 + 1));
            let mut half = None;
            for b in digits {
                let digit = char::from(*b).to_digit(16)? as u8;
                match half.take() {
                    Some(high) => own.0.push(high << 4 | digit),
                    None => half = Some(digit),
                }
            }
            *rest = &after[end + 1..];
            half.is_none().then_some(Item::Atom(own))
        }
        b'"' => {
            let mut own = Secret(Vec::with_capacity(until(b'"')?));
            let mut left = after.iter();
            loop {
                let b = match *left.next()? {
                    b'"' => break,
                    b'\\' => escape(&mut left)?,
                    b => b,
                };
                own.0.push(b);
            }
            *rest = left.as_slice();
            Some(Item::Atom(own))
        }
        b'0'..=b'9' => {
            let end = rest.iter().position(|b| !b.is_ascii_digit())?;
            let size: usize = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
            let own = rest[end..].strip_prefix(b":")?;
            let (own, after) = own.split_at_checked(size)?;
            *rest = after;
            Some(atom(own))
        }
        _ => {
            let is_word = |b: &u8| b.is_ascii_alphanumeric() || b"-./_:*+=".contains(b);
            let end = rest.iter().position(|b| !is_word(b)).unwrap_or(rest.len());
            let (own, after) = rest.split_at(end);
            *rest = after;
            (end > 0).then(|| atom(own))
        }
    }
}

/// The byte that stands behind a backslash in a quoted text (RFC 9804, 4.3).
fn escape(left: &mut std::slice::Iter<'_, u8>) -> Option<u8> {
    let b = *left.next()?;
    let mut digits = |first: u32, base: u32| {
        let two = [left.next()?, left.next()?];
        two.iter().try_fold(first, |own, b| {
            Some(own * base + char::from(**b).to_digit(base)?)
        })
    };
    Some(match b {
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'v' => 11,
        b'b' => 8,
        b'f' => 12,
        b'"' | b'\'' | b'\\' => b,
        b'x' => digits(0, 16)? as u8,
        b'0'..=b'3' => digits(u32::from(b - b'0'), 8)? as u8,
        _ => return None,
    })
}

#[test]
fn any_form_is_the_same_list() {
    let raw = b"(a (b #00 FF\n 0 1#)(c \"12\") 3:x y)";
    let own = Item::read(raw).unwrap();
    let mut canonical = Vec::new();
    own.canonical(&mut canonical);
    assert_eq!(canonical, b"(1:a(1:b3:\x00\xff\x01)(1:c2:12)3:x y)");
    assert_eq!(own.value("b"), Some(&b"\x00\xff\x01"[..]));
    let mut told = Vec::new();
    own.told(&mut told);
    for form in [&told, &canonical] {
        let mut again = Vec::new();
        Item::read(form).unwrap().canonical(&mut again);
        assert_eq!(again, canonical);
    }
    let text = Item::read(br#""a\"\x41\101\n""#).unwrap();
    assert_eq!(text.bytes(), Some(&b"a\"AA\n"[..]));
    let all = [&b"(a"[..], b"(#1#)", b"(9:a)", b"()x", b"", &[b'('; 99]];
    for bad in all.into_iter().chain([&br#""\"#[..], br#""\q""#]) {
        assert!(Item::read(bad).is_none());
    }
}
