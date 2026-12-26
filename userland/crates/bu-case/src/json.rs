//! JSON as RFC 8259 defines it, and no more: what a suite says has to mean the same to
//! this reader, to Python, and to every other one.
use std::collections::BTreeMap;
use std::fmt::{self, Display, Write};

#[derive(Debug, Clone)]
pub enum Json {
    Null,
    Bool(bool),
    /// The number as it was written, since each user needs another type.
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

/// How many arrays and objects can be around a value. Each takes stack to read.
const DEEPEST: usize = 31;

impl Json {
    /// Read one value, with nothing but white space around it. An error begins with the
    /// line and the column.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut reader = Reader { text, at: 0 };
        reader
            .value(0)
            .and_then(|value| {
                reader.space();
                match reader.peek() {
                    None => Ok(value),
                    Some(_) => Err("text after the end of the value".into()),
                }
            })
            .map_err(|reason: String| {
                let read = &text[..reader.at];
                let start = read.rfind('\n').map_or(0, |newline| newline + 1);
                let line = read.matches('\n').count() + 1;
                let column = read[start..].chars().count() + 1;
                format!("line {line}, column {column}: {reason}")
            })
    }

    pub fn object<const N: usize>(fields: [(&str, Json); N]) -> Self {
        Self::Object(fields.map(|(name, value)| (name.into(), value)).into())
    }

    /// A number from anything that prints as one.
    pub fn number(value: impl Display) -> Self {
        Self::Number(value.to_string())
    }
}

impl From<&str> for Json {
    fn from(text: &str) -> Self {
        Self::String(text.into())
    }
}

impl From<String> for Json {
    fn from(text: String) -> Self {
        Self::String(text)
    }
}

/// One line without spaces. `Json::parse` reads the same value from it.
impl Display for Json {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => out.write_str("null"),
            Self::Bool(value) => write!(out, "{value}"),
            Self::Number(digits) => out.write_str(digits),
            Self::String(text) => quote(text, out),
            Self::Array(items) => {
                out.write_char('[')?;
                for (index, item) in items.iter().enumerate() {
                    separate(index, out)?;
                    write!(out, "{item}")?;
                }
                out.write_char(']')
            }
            Self::Object(fields) => {
                out.write_char('{')?;
                for (index, (name, value)) in fields.iter().enumerate() {
                    separate(index, out)?;
                    quote(name, out)?;
                    write!(out, ":{value}")?;
                }
                out.write_char('}')
            }
        }
    }
}

fn separate(index: usize, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    if index > 0 {
        out.write_char(',')?;
    }
    Ok(())
}

/// The escapes of one letter (RFC 8259, section 7), without `\/`, which only a reader
/// needs.
const LETTERS: [(char, char); 7] = [
    ('"', '"'),
    ('\\', '\\'),
    ('b', '\u{8}'),
    ('f', '\u{c}'),
    ('n', '\n'),
    ('r', '\r'),
    ('t', '\t'),
];

fn quote(text: &str, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    out.write_char('"')?;
    for c in text.chars() {
        match LETTERS.iter().find(|(_, meaning)| *meaning == c) {
            Some((letter, _)) => write!(out, "\\{letter}")?,
            None if c < ' ' => write!(out, "\\u{:04x}", u32::from(c))?,
            None => out.write_char(c)?,
        }
    }
    out.write_char('"')
}

struct Reader<'a> {
    text: &'a str,
    /// The byte to read next, or after an error the place of it.
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Go over the byte if it is next.
    fn take(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    /// The value that comes next, inside `depth` arrays and objects.
    fn value(&mut self, depth: usize) -> Result<Json, String> {
        self.space();
        if depth > DEEPEST {
            return Err(format!("more than {DEEPEST} arrays and objects in one another"));
        }
        match self.peek() {
            Some(b'"') => self.string().map(Json::String),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b'[') => {
                let mut items = Vec::new();
                self.list(b']', |reader| {
                    items.push(reader.value(depth + 1)?);
                    Ok(())
                })?;
                Ok(Json::Array(items))
            }
            Some(b'{') => {
                let mut fields = BTreeMap::new();
                self.list(b'}', |reader| {
                    let start = reader.at;
                    if reader.peek() != Some(b'"') {
                        return Err("expected a name in quotes".into());
                    }
                    let name = reader.string()?;
                    if fields.contains_key(&name) {
                        reader.at = start;
                        return Err(format!("the name {name:?} is twice in one object"));
                    }
                    reader.space();
                    if !reader.take(b':') {
                        return Err(format!("expected a colon after {name:?}"));
                    }
                    fields.insert(name, reader.value(depth + 1)?);
                    Ok(())
                })?;
                Ok(Json::Object(fields))
            }
            _ => {
                let words = [("null", Json::Null), ("true", Json::Bool(true)), ("false", Json::Bool(false))];
                for (word, value) in words {
                    if self.text[self.at..].starts_with(word) {
                        self.at += word.len();
                        return Ok(value);
                    }
                }
                Err("expected a value".into())
            }
        }
    }

    /// The items of an array or an object, from its first bracket to its last.
    fn list(
        &mut self,
        end: u8,
        mut item: impl FnMut(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.at += 1;
        self.space();
        if self.take(end) {
            return Ok(());
        }
        loop {
            self.space();
            item(self)?;
            self.space();
            if self.take(end) {
                return Ok(());
            }
            if !self.take(b',') {
                return Err(format!("expected a comma or {:?}", char::from(end)));
            }
        }
    }

    fn digits(&mut self) -> Result<(), String> {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        if self.at == start {
            return Err("expected a digit".into());
        }
        Ok(())
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.at;
        self.take(b'-');
        // A zero ends the whole part, so that 012 is an error at the 1.
        if !self.take(b'0') {
            self.digits()?;
        } else if matches!(self.peek(), Some(b'0'..=b'9')) {
            return Err("a number cannot begin with 0".into());
        }
        if self.take(b'.') {
            self.digits()?;
        }
        if self.take(b'e') || self.take(b'E') {
            if !self.take(b'+') {
                self.take(b'-');
            }
            self.digits()?;
        }
        Ok(Json::Number(self.text[start..self.at].into()))
    }

    fn string(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            // Quotes, backslashes, and control characters are one byte in UTF-8, and no
            // part of another character, so the text can be cut at them.
            let rest = &self.text[self.at..];
            let plain = rest
                .bytes()
                .position(|b| matches!(b, b'"' | b'\\' | 0..=0x1f))
                .unwrap_or(rest.len());
            out.push_str(&rest[..plain]);
            self.at += plain;
            if self.take(b'"') {
                return Ok(out);
            }
            match self.peek() {
                None => return Err("a string without its last quote".into()),
                Some(b'\\') => out.push(self.escape()?),
                Some(_) => return Err("a control character in a string needs an escape".into()),
            }
        }
    }

    fn escape(&mut self) -> Result<char, String> {
        let start = self.at;
        let escaped = self.escaped();
        if escaped.is_err() {
            self.at = start;
        }
        escaped
    }

    fn escaped(&mut self) -> Result<char, String> {
        self.at += 1;
        if self.take(b'/') {
            return Ok('/');
        }
        for (letter, meaning) in LETTERS {
            if self.take(letter as u8) {
                return Ok(meaning);
            }
        }
        if !self.take(b'u') {
            return Err("no such escape".into());
        }
        let unit = self.unit()?;
        // A character past U+FFFF is a pair of UTF-16 units, each with its own escape.
        let mut units = vec![unit];
        if (0xd800..0xdc00).contains(&unit) && self.take(b'\\') && self.take(b'u') {
            units.push(self.unit()?);
        }
        let mut decoded = char::decode_utf16(units);
        match (decoded.next(), decoded.next()) {
            (Some(Ok(c)), None) => Ok(c),
            _ => Err("half of a surrogate pair".into()),
        }
    }

    fn unit(&mut self) -> Result<u16, String> {
        let digits = self.text.as_bytes().get(self.at..self.at + 4);
        let digits = digits.filter(|digits| digits.iter().all(u8::is_ascii_hexdigit));
        let digits = digits.ok_or("expected 4 hexadecimal digits after \\u")?;
        self.at += 4;
        Ok(digits.iter().fold(0, |unit, &digit| {
            unit << 4 | char::from(digit).to_digit(16).unwrap_or(0) as u16
        }))
    }
}

#[test]
fn values_come_back_from_their_text() {
    let text = r#" {"z":[1,-0.50e+3,true,null],"a":"\u00e9\ud83d\ude00\"\\\/\b\f\n\r\t\u0001é","":{}} "#;
    let value = Json::parse(text).unwrap();
    let written = value.to_string();
    assert_eq!(
        written,
        r#"{"":{},"a":"é😀\"\\/\b\f\n\r\t\u0001é","z":[1,-0.50e+3,true,null]}"#
    );
    assert_eq!(Json::parse(&written).unwrap().to_string(), written);
}

#[test]
fn only_the_grammar_is_read() {
    for bad in [
        "", " ", "[1] 2", "[1,]", "[,1]", "[1 2]", "{\"a\":1,}", "{\"a\" 1}", "{a:1}", "{1:1}",
        "{\"a\":1,\"\\u0061\":2}", "[", "{", "nul", "True", "01", "-", "-01", "+1", ".5", "1.", "1e",
        "1e+", "0x1", "NaN", "\"a", "\"\n\"", "\"\t\"", "'a'", r#""\x""#, r#""\u12g4""#, r#""\u123"#,
        r#""\ud800""#, r#""\udc00""#, r#""\ud800\u0041""#, r#""\ud800\ud800""#, r#""\ud800x""#,
        "\u{feff}1", "\u{a0}1", "1\0",
    ] {
        assert!(Json::parse(bad).is_err(), "{bad:?}");
    }
    let nested = |depth: usize| "[".repeat(depth) + "0" + &"]".repeat(depth);
    assert!(Json::parse(&nested(31)).is_ok());
    assert!(Json::parse(&nested(32)).is_err());
    assert!(Json::parse(&"[{\"a\":".repeat(1_000_000)).is_err());
}

#[test]
fn an_error_has_its_place() {
    for (text, place) in [
        ("{\"é\": 1,\n \"é\": tru}", "line 2, column 2: "),
        ("[\n\n  \"é\\q\"]", "line 3, column 5: "),
        ("[1", "line 1, column 3: "),
    ] {
        let error = Json::parse(text).unwrap_err();
        assert!(error.starts_with(place), "{error}");
    }
}
