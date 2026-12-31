//! JSON as --json prints it: an array of objects, with four columns more for
//! each level.
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(i64),
    /// A number as it is printed: one with a fraction, or a big one.
    Raw(String),
    Str(Vec<u8>),
    Array(Vec<Json>),
    Object(Object),
}
macro_rules! numbers {
    ($($t:ty),*) => {$(
        impl From<$t> for Json {
            fn from(v: $t) -> Self {
                Self::Num(v.into())
            }
        }
    )*};
}
numbers!(u8, u16, u32, i32);
impl From<u64> for Json {
    fn from(v: u64) -> Self {
        Self::Raw(v.to_string())
    }
}
impl From<bool> for Json {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<&[u8]> for Json {
    fn from(v: &[u8]) -> Self {
        Self::Str(v.into())
    }
}
impl From<&str> for Json {
    fn from(v: &str) -> Self {
        Self::Str(v.into())
    }
}
impl From<String> for Json {
    fn from(v: String) -> Self {
        Self::Str(v.into())
    }
}
impl From<Object> for Json {
    fn from(v: Object) -> Self {
        Self::Object(v)
    }
}
impl<T: Into<Json>> FromIterator<T> for Json {
    fn from_iter<I: IntoIterator<Item = T>>(list: I) -> Self {
        Self::Array(list.into_iter().map(Into::into).collect())
    }
}
/// The fields of an object, in the order that they were put.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Object(pub Vec<(String, Json)>);
impl Object {
    pub fn new() -> Self {
        Self::default()
    }
    /// One that says which port it is about.
    pub fn of(dev: &[u8]) -> Self {
        let mut o = Self::default();
        o.put("ifname", dev);
        o
    }
    pub fn put(&mut self, key: impl Into<String>, value: impl Into<Json>) {
        self.0.push((key.into(), value.into()))
    }
}
impl Json {
    pub fn print(&self, out: &mut Vec<u8>, level: usize) {
        match self {
            Self::Null => out.extend(b"null"),
            Self::Bool(b) => out.extend(b.to_string().bytes()),
            Self::Num(n) => out.extend(n.to_string().bytes()),
            Self::Raw(n) => out.extend(n.bytes()),
            Self::Str(s) => quote(s, out),
            Self::Array(list) => {
                out.push(b'[');
                for (i, v) in list.iter().enumerate() {
                    out.push(if i == 0 { b' ' } else { b',' });
                    v.print(out, level + 1)
                }
                out.extend(b" ]")
            }
            Self::Object(Object(fields)) if fields.is_empty() => out.extend(b"{}"),
            Self::Object(Object(fields)) => {
                let line = |out: &mut Vec<u8>, level: usize| {
                    out.push(b'\n');
                    out.resize(out.len() + 4 * level, b' ')
                };
                out.push(b'{');
                for (i, (key, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(b',')
                    }
                    line(out, level + 1);
                    quote(key.as_bytes(), out);
                    out.extend(b": ");
                    v.print(out, level + 1)
                }
                line(out, level);
                out.push(b'}')
            }
        }
    }
}
/// A string with the escapes of RFC 8259. The bytes of a name stay as they are.
fn quote(text: &[u8], out: &mut Vec<u8>) {
    out.push(b'"');
    for &b in text {
        match b {
            b'"' | b'\\' => out.extend([b'\\', b]),
            b'\n' => out.extend(b"\\n"),
            b'\t' => out.extend(b"\\t"),
            0..=31 => {
                let mut code = String::new();
                let _ = write!(code, "\\u{b:04x}");
                out.extend(code.bytes())
            }
            _ => out.push(b),
        }
    }
    out.push(b'"')
}
