//! The part of CBOR (RFC 8949) that CTAP uses (section 8 of its specification): no fractions, no
//! tags, and nothing without a length in front.

/// How deep lists and maps go. CTAP has four levels, and the statement of a maker can have more.
const DEEP: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Number(i64),
    Bytes(Vec<u8>),
    Text(String),
    List(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Flag(bool),
    /// Null, or undefined.
    Nothing,
}
use Value::*;

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Text(text.into())
    }
}
impl From<&[u8]> for Value {
    fn from(bytes: &[u8]) -> Self {
        Bytes(bytes.into())
    }
}
impl From<i64> for Value {
    fn from(number: i64) -> Self {
        Number(number)
    }
}
impl From<bool> for Value {
    fn from(flag: bool) -> Self {
        Flag(flag)
    }
}

/// Take an unsigned number, or a size, of this many digits.
fn digits<'a>(bytes: &'a [u8], size: usize) -> Option<(u64, &'a [u8])> {
    let (own, rest) = bytes.split_at_checked(size)?;
    let number = own.iter().fold(0, |all, b| all << 8 | u64::from(*b));
    Some((number, rest))
}
fn head(out: &mut Vec<u8>, kind: u8, number: u64) {
    let bytes = number.to_be_bytes();
    let (mark, size) = match number {
        0..24 => return out.push(kind << 5 | number as u8),
        24..0x100 => (24, 1),
        0x100..0x1_0000 => (25, 2),
        0x1_0000..0x1_0000_0000 => (26, 4),
        _ => (27, 8),
    };
    out.push(kind << 5 | mark);
    out.extend(&bytes[8 - size..]);
}

impl Value {
    /// A map with these numbers as its keys.
    pub fn numbered(parts: Vec<(i64, Value)>) -> Self {
        Map(parts
            .into_iter()
            .map(|(key, own)| (key.into(), own))
            .collect())
    }
    /// A map with these texts as its keys.
    pub fn named(parts: Vec<(&str, Value)>) -> Self {
        Map(parts
            .into_iter()
            .map(|(key, own)| (key.into(), own))
            .collect())
    }
    /// The first value of these bytes, and what is behind it.
    pub fn read(bytes: &[u8]) -> Option<(Self, &[u8])> {
        Self::within(bytes, DEEP)
    }
    fn within(bytes: &[u8], deep: usize) -> Option<(Self, &[u8])> {
        let (first, rest) = bytes.split_first()?;
        let (kind, mark) = (first >> 5, first & 31);
        if kind == 7 {
            let own = match mark {
                20 | 21 => Flag(mark == 21),
                22 | 23 => Nothing,
                _ => return None,
            };
            return Some((own, rest));
        }
        let (number, mut rest) = match mark {
            0..24 => (mark.into(), rest),
            24..28 => digits(rest, 1 << (mark - 24))?,
            _ => return None,
        };
        let size = usize::try_from(number).ok();
        let own = match kind {
            0 => Number(i64::try_from(number).ok()?),
            1 => Number(-1 - i64::try_from(number).ok()?),
            2 | 3 => {
                let (own, behind) = rest.split_at_checked(size?)?;
                rest = behind;
                match kind {
                    2 => own.into(),
                    _ => std::str::from_utf8(own).ok()?.into(),
                }
            }
            4 | 5 if deep > 0 => {
                let mut next = || {
                    let (own, behind) = Self::within(rest, deep - 1)?;
                    rest = behind;
                    Some(own)
                };
                // Each part takes a byte at least, so a size that is no such count ends soon.
                let (mut list, mut map) = (Vec::new(), Vec::new());
                for _ in 0..size? {
                    match kind {
                        4 => list.push(next()?),
                        _ => map.push((next()?, next()?)),
                    }
                }
                if kind == 4 {
                    List(list)
                } else {
                    Map(map)
                }
            }
            _ => return None,
        };
        Some((own, rest))
    }
    /// The bytes in the one form that CTAP allows: each head as short as can be, and the parts of a
    /// map in the order of their keys, the shorter ones first.
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Number(own) if *own < 0 => head(&mut out, 1, (-1 - *own) as u64),
            Number(own) => head(&mut out, 0, *own as u64),
            Bytes(own) => {
                head(&mut out, 2, own.len() as u64);
                out.extend(own);
            }
            Text(own) => {
                head(&mut out, 3, own.len() as u64);
                out.extend(own.as_bytes());
            }
            List(own) => {
                head(&mut out, 4, own.len() as u64);
                own.iter().for_each(|one| out.extend(one.write()));
            }
            Map(own) => {
                head(&mut out, 5, own.len() as u64);
                let parts = own.iter().map(|(key, one)| (key.write(), one.write()));
                let mut parts: Vec<_> = parts.collect();
                parts.sort_by(|(a, _), (b, _)| {
                    (a[0] >> 5, a.len(), a).cmp(&(b[0] >> 5, b.len(), b))
                });
                parts.iter().for_each(|(key, one)| {
                    out.extend(key);
                    out.extend(one);
                });
            }
            Flag(own) => out.push(0xf4 + u8::from(*own)),
            Nothing => out.push(0xf6),
        }
        out
    }
    fn part(&self, fits: impl Fn(&Value) -> bool) -> Option<&Value> {
        match self {
            Map(own) => own.iter().find(|(key, _)| fits(key)).map(|(_, one)| one),
            _ => None,
        }
    }
    /// The part of a map with this number as its key.
    pub fn at(&self, key: i64) -> Option<&Value> {
        self.part(|own| own.number() == Some(key))
    }
    /// The part of a map with this text as its key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.part(|own| own.text() == Some(key))
    }
    pub fn number(&self) -> Option<i64> {
        match self {
            Number(own) => Some(*own),
            _ => None,
        }
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            Bytes(own) => Some(own),
            _ => None,
        }
    }
    pub fn text(&self) -> Option<&str> {
        match self {
            Text(own) => Some(own),
            _ => None,
        }
    }
    pub fn list(&self) -> &[Value] {
        match self {
            List(own) => own,
            _ => &[],
        }
    }
    pub fn flag(&self) -> Option<bool> {
        match self {
            Flag(own) => Some(*own),
            _ => None,
        }
    }
}

/// Examples of RFC 8949, appendix A, and the key of section 6.5.1.1 of WebAuthn.
#[test]
fn examples_of_the_standards() {
    let read = |hex: &str| {
        let bytes = super::bytes(hex);
        let read = Value::read(&bytes).map(|(own, rest)| (own, rest.len()));
        read.map(|(own, rest)| {
            assert_eq!(rest, 0, "{hex}");
            assert_eq!(own.write(), bytes, "{hex}");
            own
        })
    };
    for (hex, own) in [
        ("00", 0),
        ("17", 23),
        ("1818", 24),
        ("1903e8", 1000),
        ("1a000f4240", 1_000_000),
        ("1b000000e8d4a51000", 1_000_000_000_000),
        ("20", -1),
        ("3863", -100),
        ("3903e7", -1000),
        ("3b7fffffffffffffff", i64::MIN),
    ] {
        assert_eq!(read(hex), Some(Number(own)), "{hex}");
    }
    assert_eq!(read("4401020304"), Some(Bytes(vec![1, 2, 3, 4])));
    assert_eq!(read("62c3bc"), Some("ü".into()));
    assert_eq!(read("f5"), Some(Flag(true)));
    let own = read("a26161016162820203").unwrap();
    assert_eq!(own.get("a"), Some(&Number(1)));
    assert_eq!(own.get("b").unwrap().list(), [Number(2), Number(3)]);
    let key = "a5010203262001215820\
        65eda5a12577c2bae829437fe338701a10aaa375e1bb5b5de108de439c08551d2258201e52ed75701163f7\
        f9e40ddf9f341b3dc9ba860af7e0ca7ca7e9eecd0084d19c";
    assert_eq!(read(key).unwrap().at(3), Some(&Number(-7)));
    // Too short, a text that is none, no length, a tag, a fraction, and a size that nothing has.
    for hex in [
        "",
        "19",
        "61ff",
        "9fff",
        "c001",
        "f90000",
        "9bffffffffffffffff",
        "8201",
    ] {
        assert_eq!(Value::read(&super::bytes(hex)), None, "{hex}");
    }
    assert_eq!(Value::read(&[0x81; 5000]), None);
    // The order of the keys: numbers, then texts, the short ones first.
    let own = Map(vec![
        ("aa".into(), Flag(false)),
        ("b".into(), Flag(false)),
        (Number(-1), Flag(false)),
        (Number(9), Flag(false)),
    ]);
    assert_eq!(own.write(), super::bytes("a409f420f46162f4626161f4"));
}
#[test]
fn damaged_values() {
    let good = Value::numbered(vec![
        (1, List(vec![Number(300), Flag(true), Nothing])),
        (
            2,
            Value::named(vec![("id", Bytes(vec![7; 40])), ("type", "key".into())]),
        ),
    ]);
    bu_damage::run("values", 40_000, 20_000, &[good.write()], |bytes| {
        if let Some((own, _)) = Value::read(bytes) {
            let again = own.write();
            assert_eq!(Value::read(&again).map(|(own, _)| own.write()), Some(again));
        }
    });
}
