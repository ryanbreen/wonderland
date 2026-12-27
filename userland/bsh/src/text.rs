//! The bytes of the system as strings of JavaScript, and back.
//!
//! A byte that is no part of UTF-8 becomes a lone surrogate from U+DC80 to U+DCFF, which no text
//! has, so a file name or the output of a program comes back as it was.
use bu_js::JsStr;

pub type Bytes = Vec<u8>;

const ESCAPE: u16 = 0xDC00;

pub fn to_js(bytes: &[u8]) -> JsStr {
    if bytes.is_ascii() {
        return JsStr::from_latin1(bytes);
    }
    let mut units = Vec::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        units.extend(chunk.valid().encode_utf16());
        units.extend(chunk.invalid().iter().map(|&b| ESCAPE + u16::from(b)));
    }
    JsStr::from_units(&units)
}

pub fn from_js(text: &JsStr) -> Bytes {
    if let Some(ascii) = text.ascii() {
        return ascii.as_bytes().to_vec();
    }
    let mut out = Vec::with_capacity(text.len());
    let mut room = [0; 4];
    for point in text.code_points() {
        match char::from_u32(point) {
            Some(c) => out.extend(c.encode_utf8(&mut room).as_bytes()),
            None => match u8::try_from(point - u32::from(ESCAPE).min(point)) {
                Ok(b) if b >= 0x80 => out.push(b),
                _ => out.extend("\u{FFFD}".as_bytes()),
            },
        }
    }
    out
}

/// Bytes for a message, on one line.
pub fn shown(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_come_back() {
        for bytes in [
            &b"plain"[..],
            "caf\u{e9} \u{1F600}".as_bytes(),
            b"raw\xff\x80",
            b"\xe2\x82",
            b"\xed\xa0\x80\xed\xb2\x80",
            b"",
        ] {
            assert_eq!(from_js(&to_js(bytes)), bytes);
        }
        let lone = JsStr::from_units(&[0xD800, 0x61, 0xDC05]);
        assert_eq!(from_js(&lone), "\u{FFFD}a\u{FFFD}".as_bytes());
    }
}
