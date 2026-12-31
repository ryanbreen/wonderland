//! Values and messages as bytes: the sections "Type System", "Marshaling (Wire Format)", and
//! "Message Protocol" of the D-Bus Specification.
use std::fmt;

/// The most bytes of a message, and of an array in one.
pub const MESSAGE: usize = 1 << 27;
pub const ARRAY: usize = 1 << 26;
/// The most values in one message that this takes. The specification has no such limit, but an array
/// of a message can hold values that need far more memory here than they have bytes there.
const VALUES: usize = 1 << 21;
/// The most containers in each other.
const DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    Path(String),
    Signature(String),
    /// The number of a file descriptor beside the message.
    Descriptor(u32),
    /// An array of bytes.
    Bytes(Vec<u8>),
    /// The signature of one element, and all of them.
    Array(String, Vec<Value>),
    Struct(Vec<Value>),
    /// A key and its value, only in an array.
    Entry(Box<(Value, Value)>),
    Variant(Box<Value>),
}

/// Why bytes are no message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wrong(pub &'static str);

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a D-Bus message is damaged: {}", self.0)
    }
}

type Result<T> = std::result::Result<T, Wrong>;

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Str(text.into())
    }
}
impl From<u32> for Value {
    fn from(number: u32) -> Self {
        Self::U32(number)
    }
}
impl From<u64> for Value {
    fn from(number: u64) -> Self {
        Self::U64(number)
    }
}
impl From<i32> for Value {
    fn from(number: i32) -> Self {
        Self::I32(number)
    }
}
impl From<i64> for Value {
    fn from(number: i64) -> Self {
        Self::I64(number)
    }
}
impl From<bool> for Value {
    fn from(yes: bool) -> Self {
        Self::Bool(yes)
    }
}

impl Value {
    /// An array of strings.
    pub fn strings<T: AsRef<str>>(words: impl IntoIterator<Item = T>) -> Self {
        let words = words.into_iter().map(|w| Self::Str(w.as_ref().into()));
        Self::Array("s".into(), words.collect())
    }

    pub fn variant(self) -> Self {
        Self::Variant(Box::new(self))
    }

    /// What is in a variant, however many are around it.
    pub fn plain(&self) -> &Self {
        match self {
            Self::Variant(inner) => inner.plain(),
            other => other,
        }
    }

    /// A string, a path, or a signature.
    pub fn text(&self) -> Option<&str> {
        match self.plain() {
            Self::Str(text) | Self::Path(text) | Self::Signature(text) => Some(text),
            _ => None,
        }
    }

    /// A number without a sign, of any size.
    pub fn number(&self) -> Option<u64> {
        match *self.plain() {
            Self::Byte(n) => Some(n.into()),
            Self::U16(n) => Some(n.into()),
            Self::U32(n) | Self::Descriptor(n) => Some(n.into()),
            Self::U64(n) => Some(n),
            _ => None,
        }
    }

    pub fn signed(&self) -> Option<i64> {
        match *self.plain() {
            Self::I16(n) => Some(n.into()),
            Self::I32(n) => Some(n.into()),
            Self::I64(n) => Some(n),
            _ => None,
        }
    }

    pub fn truth(&self) -> Option<bool> {
        match *self.plain() {
            Self::Bool(yes) => Some(yes),
            _ => None,
        }
    }

    /// The values of an array or of a struct.
    pub fn items(&self) -> &[Self] {
        match self.plain() {
            Self::Array(_, items) | Self::Struct(items) => items,
            _ => &[],
        }
    }

    pub fn words(&self) -> Vec<&str> {
        self.items().iter().filter_map(Self::text).collect()
    }

    /// The keys that are strings, with their values.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Self)> {
        self.items().iter().filter_map(|item| match item {
            Self::Entry(pair) => Some((pair.0.text()?, pair.1.plain())),
            _ => None,
        })
    }

    pub fn signature(&self) -> String {
        match self {
            Self::Byte(_) => "y".into(),
            Self::Bool(_) => "b".into(),
            Self::I16(_) => "n".into(),
            Self::U16(_) => "q".into(),
            Self::I32(_) => "i".into(),
            Self::U32(_) => "u".into(),
            Self::I64(_) => "x".into(),
            Self::U64(_) => "t".into(),
            Self::F64(_) => "d".into(),
            Self::Str(_) => "s".into(),
            Self::Path(_) => "o".into(),
            Self::Signature(_) => "g".into(),
            Self::Descriptor(_) => "h".into(),
            Self::Bytes(_) => "ay".into(),
            Self::Array(of, _) => format!("a{of}"),
            Self::Struct(items) => format!("({})", signature(items)),
            Self::Entry(pair) => format!("{{{}{}}}", pair.0.signature(), pair.1.signature()),
            Self::Variant(_) => "v".into(),
        }
    }
}

pub fn signature(values: &[Value]) -> String {
    values.iter().map(Value::signature).collect()
}

/// The end of the single complete type at the start of a signature, with the limits of depth.
fn complete(s: &[u8], arrays: usize, structs: usize) -> Result<usize> {
    const BAD: Wrong = Wrong("its signature is wrong");
    if arrays > 32 || structs > 32 {
        return Err(Wrong("its types are too deep"));
    }
    match s.first().ok_or(BAD)? {
        b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g'
        | b'h' | b'v' => Ok(1),
        b'a' if s.get(1) == Some(&b'{') => {
            if arrays == 32 || structs == 32 {
                return Err(Wrong("its types are too deep"));
            }
            let key = s.get(2).ok_or(BAD)?;
            if !b"ybnqiuxtdsogh".contains(key) {
                return Err(BAD);
            }
            let end = 3 + complete(&s[3..], arrays + 1, structs + 1)?;
            (s.get(end) == Some(&b'}')).then_some(end + 1).ok_or(BAD)
        }
        b'a' => Ok(1 + complete(&s[1..], arrays + 1, structs)?),
        b'(' => {
            let mut at = 1;
            while s.get(at).ok_or(BAD)? != &b')' {
                at += complete(&s[at..], arrays, structs + 1)?;
            }
            if at == 1 {
                return Err(BAD);
            }
            Ok(at + 1)
        }
        _ => Err(BAD),
    }
}

/// Whether a text is a list of single complete types.
pub fn valid_signature(text: &str) -> Result<()> {
    if text.len() > 255 {
        return Err(Wrong("its signature is too long"));
    }
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        rest = &rest[complete(rest, 0, 0)?..];
    }
    Ok(())
}

pub fn valid_path(path: &str) -> bool {
    let good = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    path == "/"
        || path.strip_prefix('/').is_some_and(|rest| {
            rest.split('/')
                .all(|part| !part.is_empty() && part.bytes().all(good))
        })
}

fn alignment(kind: u8) -> usize {
    match kind {
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b's' | b'o' | b'a' | b'h' => 4,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => 1,
    }
}

/// Bytes of a message, little-endian. Places are counted from the start of the message.
#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn pad(&mut self, to: usize) {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
    }

    fn word(&mut self, n: u32) {
        self.pad(4);
        self.0.extend(n.to_le_bytes());
    }

    fn short(&mut self, text: &str) -> Result<()> {
        valid_signature(text)?;
        self.0.push(text.len() as u8);
        self.0.extend(text.as_bytes());
        self.0.push(0);
        Ok(())
    }

    fn string(&mut self, text: &str) -> Result<()> {
        if text.contains('\0') {
            return Err(Wrong("a string has a zero byte"));
        }
        let length = text.len();
        self.word(u32::try_from(length).map_err(|_| Wrong("a string is too long"))?);
        self.0.extend(text.as_bytes());
        self.0.push(0);
        Ok(())
    }

    fn array(&mut self, of: u8, write: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.word(0);
        let length = self.0.len() - 4;
        self.pad(alignment(of));
        let start = self.0.len();
        write(self)?;
        let bytes = self.0.len() - start;
        if bytes > ARRAY {
            return Err(Wrong("an array is too long"));
        }
        self.0[length..length + 4].copy_from_slice(&(bytes as u32).to_le_bytes());
        Ok(())
    }

    fn value(&mut self, value: &Value, depth: usize) -> Result<()> {
        if depth > DEPTH {
            return Err(Wrong("its values are too deep"));
        }
        match value {
            Value::Byte(n) => self.0.push(*n),
            Value::Bool(yes) => self.word(u32::from(*yes)),
            Value::I16(n) => {
                self.pad(2);
                self.0.extend(n.to_le_bytes());
            }
            Value::U16(n) => {
                self.pad(2);
                self.0.extend(n.to_le_bytes());
            }
            Value::I32(n) => self.word(*n as u32),
            Value::U32(n) | Value::Descriptor(n) => self.word(*n),
            Value::I64(n) => {
                self.pad(8);
                self.0.extend(n.to_le_bytes());
            }
            Value::U64(n) => {
                self.pad(8);
                self.0.extend(n.to_le_bytes());
            }
            Value::F64(n) => {
                self.pad(8);
                self.0.extend(n.to_le_bytes());
            }
            Value::Str(text) => self.string(text)?,
            Value::Path(path) if valid_path(path) => self.string(path)?,
            Value::Path(_) => return Err(Wrong("a path is wrong")),
            Value::Signature(text) => self.short(text)?,
            Value::Bytes(bytes) => self.array(b'y', |to| {
                to.0.extend(bytes);
                Ok(())
            })?,
            Value::Array(of, items) => {
                let first = *of.as_bytes().first().ok_or(Wrong("an array has no type"))?;
                if items.iter().any(|item| item.signature() != *of) {
                    return Err(Wrong("an array has values of another type"));
                }
                self.array(first, |to| {
                    items.iter().try_for_each(|item| to.value(item, depth + 1))
                })?;
            }
            Value::Struct(items) => {
                self.pad(8);
                items
                    .iter()
                    .try_for_each(|item| self.value(item, depth + 1))?;
            }
            Value::Entry(pair) => {
                self.pad(8);
                self.value(&pair.0, depth + 1)?;
                self.value(&pair.1, depth + 1)?;
            }
            Value::Variant(inner) => {
                self.short(&inner.signature())?;
                self.value(inner, depth + 1)?;
            }
        }
        Ok(())
    }
}

/// The bytes of a message, or of its body, whose first byte is at a multiple of 8.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    big: bool,
    values: usize,
}

const SHORT: Wrong = Wrong("it ends too early");

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(count).ok_or(SHORT)?;
        let bytes = self.bytes.get(self.at..end).ok_or(SHORT)?;
        self.at = end;
        Ok(bytes)
    }

    fn pad(&mut self, to: usize) -> Result<()> {
        let padding = self.at.next_multiple_of(to) - self.at;
        if self.take(padding)?.iter().any(|&b| b != 0) {
            return Err(Wrong("its padding is not zero"));
        }
        Ok(())
    }

    fn number<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.pad(N)?;
        let mut bytes: [u8; N] = self.take(N)?.try_into().map_err(|_| SHORT)?;
        if self.big {
            bytes.reverse();
        }
        Ok(bytes)
    }

    fn word(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.number()?))
    }

    fn string(&mut self, length: usize) -> Result<String> {
        let bytes = self.take(length)?;
        if self.take(1)? != [0] || bytes.contains(&0) {
            return Err(Wrong("a string has no end, or a zero byte"));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Wrong("a string is not UTF-8"))?;
        Ok(text.into())
    }

    fn signature(&mut self) -> Result<String> {
        let length = self.take(1)?[0];
        let text = self.string(length.into())?;
        valid_signature(&text)?;
        Ok(text)
    }

    /// The value of the single complete type that a signature is.
    fn value(&mut self, kind: &str, depth: usize) -> Result<Value> {
        self.values += 1;
        if self.values > VALUES {
            return Err(Wrong("it has too many values"));
        }
        if depth > DEPTH {
            return Err(Wrong("its values are too deep"));
        }
        Ok(match kind.as_bytes()[0] {
            b'y' => Value::Byte(self.take(1)?[0]),
            b'b' => match self.word()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return Err(Wrong("a truth value is neither 0 nor 1")),
            },
            b'n' => Value::I16(i16::from_le_bytes(self.number()?)),
            b'q' => Value::U16(u16::from_le_bytes(self.number()?)),
            b'i' => Value::I32(self.word()? as i32),
            b'u' => Value::U32(self.word()?),
            b'h' => Value::Descriptor(self.word()?),
            b'x' => Value::I64(i64::from_le_bytes(self.number()?)),
            b't' => Value::U64(u64::from_le_bytes(self.number()?)),
            b'd' => Value::F64(f64::from_le_bytes(self.number()?)),
            b's' => {
                let length = self.word()?;
                Value::Str(self.string(length as usize)?)
            }
            b'o' => {
                let length = self.word()?;
                let path = self.string(length as usize)?;
                if !valid_path(&path) {
                    return Err(Wrong("a path is wrong"));
                }
                Value::Path(path)
            }
            b'g' => Value::Signature(self.signature()?),
            b'v' => {
                let kind = self.signature()?;
                if complete(kind.as_bytes(), 0, 0)? != kind.len() {
                    return Err(Wrong("a variant has more than one value"));
                }
                Value::Variant(Box::new(self.value(&kind, depth + 1)?))
            }
            b'a' => {
                let length = self.word()? as usize;
                if length > ARRAY {
                    return Err(Wrong("an array is too long"));
                }
                let of = &kind[1..];
                self.pad(alignment(of.as_bytes()[0]))?;
                if of == "y" {
                    return Ok(Value::Bytes(self.take(length)?.into()));
                }
                let end = self.at.checked_add(length).ok_or(SHORT)?;
                if end > self.bytes.len() {
                    return Err(SHORT);
                }
                let mut items = Vec::new();
                while self.at < end {
                    items.push(self.value(of, depth + 1)?);
                }
                if self.at != end {
                    return Err(Wrong("the length of an array is wrong"));
                }
                Value::Array(of.into(), items)
            }
            b'{' => {
                self.pad(8)?;
                let inner = &kind[1..kind.len() - 1];
                let key = self.value(&inner[..1], depth + 1)?;
                Value::Entry(Box::new((key, self.value(&inner[1..], depth + 1)?)))
            }
            // valid_signature() has left nothing but a struct.
            _ => {
                self.pad(8)?;
                Value::Struct(self.values(&kind[1..kind.len() - 1], depth + 1)?)
            }
        })
    }

    /// The values of a signature that is valid.
    fn values(&mut self, mut kinds: &str, depth: usize) -> Result<Vec<Value>> {
        let mut values = Vec::new();
        while !kinds.is_empty() {
            let end = complete(kinds.as_bytes(), 0, 0)?;
            values.push(self.value(&kinds[..end], depth)?);
            kinds = &kinds[end..];
        }
        Ok(values)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Call,
    Return,
    Error,
    Signal,
    /// A type that is not known has to be ignored.
    Other(u8),
}

/// The caller will wait while a person is asked for a password.
pub const INTERACTIVE: u8 = 4;
/// No program is started to answer.
pub const NO_START: u8 = 2;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub kind: Kind,
    pub flags: u8,
    pub serial: u32,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error: Option<String>,
    pub reply: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub body: Vec<Value>,
}

/// The bytes at the start of a message that tell how long it is.
pub const START: usize = 16;

/// The length of the message that starts so.
pub fn length(start: &[u8; START]) -> Result<usize> {
    let mut from = Reader {
        bytes: start,
        at: 4,
        big: big(start[0])?,
        values: 0,
    };
    if start[3] != 1 {
        return Err(Wrong("it is of another version of the protocol"));
    }
    let body = from.word()? as usize;
    from.word()?;
    let fields = from.word()? as usize;
    if fields > ARRAY {
        return Err(Wrong("its header is too long"));
    }
    let whole = (START + fields).next_multiple_of(8).saturating_add(body);
    (whole <= MESSAGE)
        .then_some(whole)
        .ok_or(Wrong("it is too long"))
}

fn big(flag: u8) -> Result<bool> {
    match flag {
        b'l' => Ok(false),
        b'B' => Ok(true),
        _ => Err(Wrong("its byte order is unknown")),
    }
}

impl Message {
    pub fn write(&self) -> Result<Vec<u8>> {
        let mut body = Writer::default();
        self.body
            .iter()
            .try_for_each(|value| body.value(value, 1))?;
        let kind = match self.kind {
            Kind::Call => 1,
            Kind::Return => 2,
            Kind::Error => 3,
            Kind::Signal => 4,
            Kind::Other(kind) => kind,
        };
        let mut out = Writer(vec![b'l', kind, self.flags, 1]);
        out.word(u32::try_from(body.0.len()).map_err(|_| Wrong("it is too long"))?);
        out.word(self.serial);
        let text = |text: &Option<String>| text.clone().map(Value::Str);
        let signature = signature(&self.body);
        let fields = [
            (1, self.path.clone().map(Value::Path)),
            (2, text(&self.interface)),
            (3, text(&self.member)),
            (4, text(&self.error)),
            (5, self.reply.map(Value::U32)),
            (6, text(&self.destination)),
            (7, text(&self.sender)),
            (
                8,
                (!signature.is_empty()).then_some(Value::Signature(signature)),
            ),
        ];
        let field = |(code, value): (u8, Option<Value>)| {
            Some(Value::Struct(vec![Value::Byte(code), value?.variant()]))
        };
        let fields = fields.into_iter().filter_map(field).collect();
        out.value(&Value::Array("(yv)".into(), fields), 1)?;
        out.pad(8);
        out.0.extend(body.0);
        if out.0.len() > MESSAGE {
            return Err(Wrong("it is too long"));
        }
        Ok(out.0)
    }

    pub fn read(bytes: &[u8]) -> Result<Self> {
        let start: &[u8; START] = bytes.first_chunk().ok_or(SHORT)?;
        if length(start)? != bytes.len() {
            return Err(Wrong("its length is wrong"));
        }
        let mut from = Reader {
            bytes,
            at: 4,
            big: big(bytes[0])?,
            values: 0,
        };
        let body = from.word()? as usize;
        let mut message = Self {
            kind: match bytes[1] {
                0 => return Err(Wrong("its type is wrong")),
                1 => Kind::Call,
                2 => Kind::Return,
                3 => Kind::Error,
                4 => Kind::Signal,
                kind => Kind::Other(kind),
            },
            flags: bytes[2],
            serial: from.word()?,
            ..Self::default()
        };
        if message.serial == 0 {
            return Err(Wrong("its number is 0"));
        }
        let mut signature = String::new();
        for field in from.value("a(yv)", 1)?.items() {
            let [Value::Byte(code), Value::Variant(value)] = field.items() else {
                return Err(Wrong("a field of its header is wrong"));
            };
            let place = match (code, &**value) {
                (1, Value::Path(path)) => {
                    message.path = Some(path.clone());
                    continue;
                }
                (5, Value::U32(serial)) => {
                    message.reply = Some(*serial);
                    continue;
                }
                (8, Value::Signature(text)) => {
                    signature = text.clone();
                    continue;
                }
                (9, Value::U32(_)) | (10.., _) => continue,
                (2, Value::Str(_)) => &mut message.interface,
                (3, Value::Str(_)) => &mut message.member,
                (4, Value::Str(_)) => &mut message.error,
                (6, Value::Str(_)) => &mut message.destination,
                (7, Value::Str(_)) => &mut message.sender,
                _ => return Err(Wrong("a field of its header has another type")),
            };
            *place = value.text().map(str::to_owned);
        }
        from.pad(8)?;
        if from.at + body != bytes.len() {
            return Err(Wrong("its length is wrong"));
        }
        message.body = from.values(&signature, 1)?;
        if from.at != bytes.len() {
            return Err(Wrong("its body is longer than its signature"));
        }
        let whole = match message.kind {
            Kind::Call => message.path.is_some() && message.member.is_some(),
            Kind::Return => message.reply.is_some(),
            Kind::Error => message.reply.is_some() && message.error.is_some(),
            Kind::Signal => {
                message.path.is_some() && message.interface.is_some() && message.member.is_some()
            }
            Kind::Other(_) => true,
        };
        whole
            .then_some(message)
            .ok_or(Wrong("a field of its header is missing"))
    }
}
