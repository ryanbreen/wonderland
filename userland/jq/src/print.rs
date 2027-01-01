//! JSON text for values: in one line or in many, and with colors.
use crate::number;
use crate::value::{Kind, Value};
use bu_json::text::{quote, Escapes};

/// What a color begins and ends with.
const RESET: &[u8] = b"\x1b[0m";

/// The colors of the kinds of values, and of the names in objects.
#[derive(Clone)]
pub struct Colors {
    null: Vec<u8>,
    no: Vec<u8>,
    yes: Vec<u8>,
    number: Vec<u8>,
    string: Vec<u8>,
    array: Vec<u8>,
    object: Vec<u8>,
    name: Vec<u8>,
}
impl Default for Colors {
    fn default() -> Self {
        let color = |code: &str| format!("\x1b[{code}m").into_bytes();
        Self {
            null: color("0;90"),
            no: color("0;39"),
            yes: color("0;39"),
            number: color("0;39"),
            string: color("0;32"),
            array: color("1;39"),
            object: color("1;39"),
            name: color("1;34"),
        }
    }
}
impl Colors {
    /// The colors of `JQ_COLORS`, whose fields end with colons, or nothing if one is none.
    pub fn read(text: &[u8]) -> Option<Self> {
        let mut colors = Self::default();
        let places = [
            &mut colors.null,
            &mut colors.no,
            &mut colors.yes,
            &mut colors.number,
            &mut colors.string,
            &mut colors.array,
            &mut colors.object,
            &mut colors.name,
        ];
        let text = text.strip_suffix(b":").unwrap_or(text);
        if text.is_empty() {
            return Some(Self::default());
        }
        for (place, code) in places.into_iter().zip(text.split(|byte| *byte == b':')) {
            if !code.iter().all(|byte| matches!(byte, b'0'..=b'9' | b';')) {
                return None;
            }
            *place = [b"\x1b[", code, b"m"].concat();
        }
        Some(colors)
    }
}

/// How values are written.
#[derive(Clone, Default)]
pub struct Style {
    /// What each level begins with, if values take many lines.
    pub indent: Option<Vec<u8>>,
    pub colors: Option<Colors>,
    pub sorted: bool,
    pub ascii: bool,
}

impl Style {
    fn quote(&self, out: &mut Vec<u8>, text: &str) {
        quote(text, out, if self.ascii { Escapes::Ascii } else { Escapes::Delete });
    }

    pub fn write(&self, out: &mut Vec<u8>, value: &Value) {
        match &self.colors {
            None => self.plain(out, value, 0),
            Some(colors) => self.colored(out, value, 0, colors),
        }
    }

    #[inline]
    fn line(&self, out: &mut Vec<u8>, level: usize) {
        if let Some(indent) = &self.indent {
            out.push(b'\n');
            for _ in 0..level {
                out.extend_from_slice(indent);
            }
        }
    }

    fn scalar(&self, out: &mut Vec<u8>, value: &Value) {
        match value {
            Value::Null => out.extend_from_slice(b"null"),
            Value::Bool(true) => out.extend_from_slice(b"true"),
            Value::Bool(false) => out.extend_from_slice(b"false"),
            Value::Number(number) => number::write(out, *number),
            _ => match (value.digits(), value.text()) {
                (Some(digits), _) => out.extend_from_slice(digits),
                (_, Some(text)) => self.quote(out, text),
                _ => {}
            },
        }
    }

    /// Without colors.
    pub fn plain(&self, out: &mut Vec<u8>, value: &Value, level: usize) {
        match value {
            Value::Array(array) => {
                out.push(b'[');
                for (at, item) in array.as_slice().iter().enumerate() {
                    if at > 0 {
                        out.push(b',');
                    }
                    self.line(out, level + 1);
                    self.plain(out, item, level + 1);
                }
                if !array.as_slice().is_empty() {
                    self.line(out, level);
                }
                out.push(b']');
            }
            Value::Object(object) => {
                out.push(b'{');
                let member = |out: &mut Vec<u8>, at, name: &str, value: &Value| {
                    if at > 0 {
                        out.push(b',');
                    }
                    self.line(out, level + 1);
                    self.quote(out, name);
                    out.push(b':');
                    if self.indent.is_some() {
                        out.push(b' ');
                    }
                    self.plain(out, value, level + 1);
                };
                if self.sorted {
                    for (at, (name, value)) in object.sorted().into_iter().enumerate() {
                        member(out, at, name.as_str(), value);
                    }
                } else {
                    for (at, (name, value)) in object.iter().enumerate() {
                        member(out, at, name.as_str(), value);
                    }
                }
                if object.len() > 0 {
                    self.line(out, level);
                }
                out.push(b'}');
            }
            _ => self.scalar(out, value),
        }
    }

    fn colored(&self, out: &mut Vec<u8>, value: &Value, level: usize, colors: &Colors) {
        let color = match (value.kind(), value.is_true()) {
            (Kind::Null, _) => &colors.null,
            (Kind::Boolean, false) => &colors.no,
            (Kind::Boolean, true) => &colors.yes,
            (Kind::Number, _) => &colors.number,
            (Kind::String, _) => &colors.string,
            (Kind::Array, _) => &colors.array,
            (Kind::Object, _) => &colors.object,
        };
        out.extend_from_slice(color);
        match value {
            Value::Array(array) => {
                out.push(b'[');
                for (at, item) in array.as_slice().iter().enumerate() {
                    if at > 0 {
                        out.extend_from_slice(color);
                        out.push(b',');
                    }
                    self.line(out, level + 1);
                    self.colored(out, item, level + 1, colors);
                }
                if !array.as_slice().is_empty() {
                    out.extend_from_slice(color);
                    self.line(out, level);
                    out.extend_from_slice(color);
                }
                out.push(b']');
            }
            Value::Object(object) => {
                out.push(b'{');
                let entries = match self.sorted {
                    true => object.sorted(),
                    false => object.iter().collect(),
                };
                for (at, (name, value)) in entries.iter().enumerate() {
                    if at > 0 {
                        out.extend_from_slice(color);
                        out.push(b',');
                    }
                    self.line(out, level + 1);
                    out.extend_from_slice(RESET);
                    out.extend_from_slice(&colors.name);
                    self.quote(out, name.as_str());
                    out.extend_from_slice(RESET);
                    out.extend_from_slice(color);
                    out.push(b':');
                    if self.indent.is_some() {
                        out.push(b' ');
                    }
                    out.extend_from_slice(RESET);
                    self.colored(out, value, level + 1, colors);
                }
                if !entries.is_empty() {
                    out.extend_from_slice(color);
                    self.line(out, level);
                    out.extend_from_slice(color);
                }
                out.push(b'}');
            }
            // No JSON text has this number, and what stands for it has its own color.
            Value::Number(number) if number.is_nan() => {
                out.extend_from_slice(&colors.null);
                self.scalar(out, value);
                out.extend_from_slice(RESET);
            }
            _ => self.scalar(out, value),
        }
        out.extend_from_slice(RESET);
    }
}
