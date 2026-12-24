//! As much of JSON (RFC 8259) as `log.json` needs.

#[derive(Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    /// Bytes, since a file name need not be text.
    Text(Vec<u8>),
    List(Vec<Value>),
    Object(Vec<(Vec<u8>, Value)>),
}
impl Value {
    /// The last member of this name.
    pub fn get(&self, name: &str) -> Option<&Self> {
        let Self::Object(members) = self else {
            return None;
        };
        let named = members.iter().rev().find(|own| own.0 == name.as_bytes());
        named.map(|own| &own.1)
    }
    pub fn text(&self) -> Option<&[u8]> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }
    pub fn number(&self) -> Option<i64> {
        match self {
            Self::Number(number) => Some(*number as i64),
            _ => None,
        }
    }
    pub fn texts(&self) -> Option<Vec<Vec<u8>>> {
        let Self::List(list) = self else {
            return None;
        };
        let texts = list.iter().map(|own| own.text().map(<[u8]>::to_vec));
        texts.collect()
    }
}

/// A string in quotes.
pub fn quoted(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'"'];
    for &byte in text {
        let short = match byte {
            b'"' | b'\\' => byte,
            8 => b'b',
            9 => b't',
            10 => b'n',
            12 => b'f',
            13 => b'r',
            0..=31 | 127 => {
                out.extend(format!("\\u{byte:04x}").bytes());
                continue;
            }
            _ => {
                out.push(byte);
                continue;
            }
        };
        out.extend([b'\\', short]);
    }
    out.push(b'"');
    out
}

/// How deep lists and objects may be inside each other.
const DEPTH: u32 = 32;

/// Read a whole text. The error is the number of the line that is not right.
pub fn parse(text: &[u8]) -> Result<Value, usize> {
    let mut parser = Parser { text, at: 0 };
    let value = parser.value(0).filter(|_| parser.next().is_none());
    let line = |at: usize| 1 + text[..at].iter().filter(|b| **b == b'\n').count();
    value.ok_or_else(|| line(parser.at.min(text.len())))
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}
impl Parser<'_> {
    /// The next byte that is not blank, which stays there.
    fn next(&mut self) -> Option<u8> {
        while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
        self.text.get(self.at).copied()
    }
    fn take(&mut self, byte: u8) -> Option<()> {
        (self.next()? == byte).then(|| self.at += 1)
    }
    fn word(&mut self, word: &str, value: Value) -> Option<Value> {
        let there = self.text[self.at..].starts_with(word.as_bytes());
        there.then(|| {
            self.at += word.len();
            value
        })
    }
    /// The parts between two brackets, with commas between them.
    fn list<T>(
        &mut self,
        (open, close): (u8, u8),
        part: impl Fn(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        self.take(open)?;
        let mut out = Vec::new();
        if self.take(close).is_some() {
            return Some(out);
        }
        loop {
            out.push(part(self)?);
            if self.take(b',').is_none() {
                return self.take(close).map(|()| out);
            }
        }
    }
    fn value(&mut self, depth: u32) -> Option<Value> {
        if depth > DEPTH {
            return None;
        }
        match self.next()? {
            b'{' => {
                let member = |own: &mut Self| {
                    let name = own.string()?;
                    own.take(b':')?;
                    Some((name, own.value(depth + 1)?))
                };
                self.list((b'{', b'}'), member).map(Value::Object)
            }
            b'[' => {
                let value = |own: &mut Self| own.value(depth + 1);
                self.list((b'[', b']'), value).map(Value::List)
            }
            b'"' => self.string().map(Value::Text),
            b't' => self.word("true", Value::Bool(true)),
            b'f' => self.word("false", Value::Bool(false)),
            b'n' => self.word("null", Value::Null),
            _ => {
                let rest = &self.text[self.at..];
                let part = |b: &&u8| b.is_ascii_digit() || b"+-.eE".contains(b);
                let count = rest.iter().take_while(part).count();
                let number = std::str::from_utf8(&rest[..count]).ok()?.parse().ok()?;
                self.at += count;
                Some(Value::Number(number))
            }
        }
    }
    fn string(&mut self) -> Option<Vec<u8>> {
        self.take(b'"')?;
        let mut out = Vec::new();
        loop {
            let byte = *self.text.get(self.at)?;
            self.at += 1;
            match byte {
                b'"' => return Some(out),
                b'\\' => {
                    let byte = *self.text.get(self.at)?;
                    self.at += 1;
                    out.push(match byte {
                        b'"' | b'\\' | b'/' => byte,
                        b'b' => 8,
                        b't' => 9,
                        b'n' => 10,
                        b'f' => 12,
                        b'r' => 13,
                        b'u' => {
                            let c = self.escape()?;
                            out.extend(c.encode_utf8(&mut [0; 4]).bytes());
                            continue;
                        }
                        _ => return None,
                    });
                }
                _ => out.push(byte),
            }
        }
    }
    /// The character behind `\u`, which can take two of them.
    fn escape(&mut self) -> Option<char> {
        let first = self.unit()?;
        let mut units = vec![first];
        if (0xd800..0xdc00).contains(&first) {
            for byte in b"\\u" {
                (self.text.get(self.at) == Some(byte)).then(|| self.at += 1)?;
            }
            units.push(self.unit()?);
        }
        char::decode_utf16(units).next()?.ok()
    }
    fn unit(&mut self) -> Option<u16> {
        let digits = self.text.get(self.at..self.at + 4)?;
        let digits = std::str::from_utf8(digits).ok()?;
        let unit = u16::from_str_radix(digits, 16).ok();
        self.at += 4;
        unit.filter(|_| !digits.starts_with('+'))
    }
}

#[test]
fn values() {
    let text = br#"{ "a": [1, -2.5e1, true, null, {}], "b": "x\n\u0041\ud83d\ude00\/", "a": [] }"#;
    let value = parse(text).unwrap();
    assert_eq!(value.get("a"), Some(&Value::List(vec![])));
    let b = value.get("b").and_then(Value::text).unwrap();
    assert_eq!(b, "x\nA\u{1f600}/".as_bytes());
    let bytes = b"a\"\\\x08\x1b\x7f\n\xff\xc3\xa9";
    assert_eq!(quoted(bytes), b"\"a\\\"\\\\\\b\\u001b\\u007f\\n\xff\xc3\xa9\"");
    assert_eq!(parse(&quoted(bytes)), Ok(Value::Text(bytes.to_vec())));
    for (bad, line) in [("", 1), ("{\n\"a\" 1}", 2), ("[1,\n\n]", 3), ("1 2", 1), ("\"\\ud800\"", 1)] {
        assert_eq!(parse(bad.as_bytes()), Err(line), "{bad}");
    }
    assert!(parse(&b"[".repeat(100_000)).is_err());
}
