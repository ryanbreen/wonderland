//! The formats that begin with `@`.
use crate::operate::{fail, text_of, told, Result};
use crate::print::Style;
use crate::utf8;
use crate::value::Value;

fn json(value: &Value) -> String {
    let mut out = Vec::new();
    Style::default().write(&mut out, value);
    String::from_utf8(out).unwrap_or_default()
}

/// Add a value to a text in a format, or as `tostring` writes it.
pub fn add(out: &mut String, format: Option<&str>, value: Value) -> Result<()> {
    let format = match format {
        None | Some("text") => {
            match value.text() {
                Some(text) => out.push_str(text),
                None => out.push_str(&json(&value)),
            }
            return Ok(());
        }
        Some(format) => format,
    };
    match format {
        "json" => out.push_str(&json(&value)),
        "csv" | "tsv" => return row(out, format == "csv", &value),
        "html" => {
            for c in text_of(value).as_str().chars() {
                match c {
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    '&' => out.push_str("&amp;"),
                    '\'' => out.push_str("&apos;"),
                    '"' => out.push_str("&quot;"),
                    '\0' => out.push_str("\\0"),
                    c => out.push(c),
                }
            }
        }
        "uri" => {
            for byte in text_of(value).as_bytes() {
                if byte.is_ascii_alphanumeric() || b"-_.~".contains(byte) {
                    out.push(char::from(*byte));
                } else {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
        }
        "sh" => return shell(out, &value),
        "base64" => encode(out, text_of(value).as_bytes()),
        "base64d" => {
            let text = text_of(value);
            match decode(text.as_bytes()) {
                Ok(bytes) => out.push_str(&utf8::lossy(&bytes)),
                Err(reason) => return fail(format!("{} {reason}", told(&text.into()))),
            }
        }
        _ => return fail(format!("{format} is not a valid format")),
    }
    Ok(())
}

fn row(out: &mut String, commas: bool, value: &Value) -> Result<()> {
    let Some(items) = value.array() else {
        let kind = if commas { "csv" } else { "tsv" };
        return fail(format!("{} cannot be {kind}-formatted, only array", told(value)));
    };
    for (at, item) in items.iter().enumerate() {
        if at > 0 {
            out.push(if commas { ',' } else { '\t' });
        }
        match (item, item.text()) {
            (Value::Null, _) => {}
            (Value::Array(_) | Value::Object(_), _) => {
                return fail(format!("{} is not valid in a csv row", told(item)));
            }
            (_, Some(text)) if commas => {
                out.push('"');
                out.push_str(&text.replace('"', "\"\"").replace('\0', "\\0"));
                out.push('"');
            }
            (_, Some(text)) => {
                for c in text.chars() {
                    match c {
                        '\\' => out.push_str("\\\\"),
                        '\t' => out.push_str("\\t"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\0' => out.push_str("\\0"),
                        c => out.push(c),
                    }
                }
            }
            _ => match item.number() {
                Some(number) if number.is_nan() => {}
                _ => out.push_str(&json(item)),
            },
        }
    }
    Ok(())
}

fn shell(out: &mut String, value: &Value) -> Result<()> {
    let items = value.array().unwrap_or(std::slice::from_ref(value));
    for (at, item) in items.iter().enumerate() {
        if at > 0 {
            out.push(' ');
        }
        match (item, item.text()) {
            (Value::Array(_) | Value::Object(_), _) => {
                return fail(format!("{} can not be escaped for shell", told(item)));
            }
            (_, Some(text)) => {
                out.push('\'');
                // A shell drops the character NUL, which would make another word.
                out.push_str(&text.replace('\'', "'\\''").replace('\0', "\\0"));
                out.push('\'');
            }
            _ => out.push_str(&json(item)),
        }
    }
    Ok(())
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode(out: &mut String, bytes: &[u8]) {
    for chunk in bytes.chunks(3) {
        let mut bits = [0; 4];
        bits[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(bits);
        for at in 0..4 {
            let digit = DIGITS[(bits >> (18 - 6 * at) & 63) as usize];
            out.push(if at <= chunk.len() { char::from(digit) } else { '=' });
        }
    }
}
/// What comes after the first equals sign is not looked at.
fn decode(text: &[u8]) -> std::result::Result<Vec<u8>, &'static str> {
    let end = text.iter().position(|byte| *byte == b'=').unwrap_or(text.len());
    let mut out = Vec::with_capacity(end / 4 * 3 + 2);
    for chunk in text[..end].chunks(4) {
        let mut bits = 0;
        for byte in chunk {
            let Some(digit) = DIGITS.iter().position(|digit| digit == byte) else {
                return Err("is not valid base64 data");
            };
            bits = bits << 6 | digit as u32;
        }
        if chunk.len() == 1 {
            return Err("trailing base64 byte found");
        }
        bits <<= 6 * (4 - chunk.len());
        out.extend_from_slice(&bits.to_be_bytes()[1..chunk.len()]);
    }
    Ok(out)
}
