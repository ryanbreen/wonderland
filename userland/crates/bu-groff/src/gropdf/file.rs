//! The objects of a PDF file, ISO 32000: how they are numbered and written.
use bu_flate::Packer;
use std::{fmt::Write as _, io};

/// The numbered objects of a file. Number 1 is the first.
#[derive(Debug, Default)]
pub(super) struct Objects(Vec<Vec<u8>>);

impl Objects {
    /// A number for an object that is written later.
    pub(super) fn reserve(&mut self) -> usize {
        self.0.push(Vec::new());
        self.0.len()
    }

    pub(super) fn set(&mut self, number: usize, body: impl Into<Vec<u8>>) {
        self.0[number - 1] = body.into();
    }

    pub(super) fn add(&mut self, body: impl Into<Vec<u8>>) -> usize {
        self.0.push(body.into());
        self.0.len()
    }

    /// Add a stream, whose dictionary has `entries` too.
    pub(super) fn stream(&mut self, entries: &str, data: &[u8], plain: bool) -> usize {
        let mut packed = None;
        if !plain {
            packed = pack(data).ok().filter(|p| p.len() < data.len());
        }
        let filter = if packed.is_some() {
            "/Filter/FlateDecode"
        } else {
            ""
        };
        let data = packed.as_deref().unwrap_or(data);
        let mut body =
            format!("<<{entries}{filter}/Length {}>>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        self.add(body)
    }

    /// The whole file. `root` and `info` are the numbers of the catalog and of what is
    /// known about the document.
    pub(super) fn file(self, root: usize, info: usize) -> Vec<u8> {
        // Four bytes above 127 say that the file is not text.
        let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", self.0.len() + 1);
        for (at, body) in self.0.iter().enumerate() {
            let _ = writeln!(table, "{:010} 00000 n ", out.len());
            out.extend_from_slice(format!("{} 0 obj\n", at + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let start = out.len();
        let size = self.0.len() + 1;
        let _ = write!(
            table,
            "trailer\n<</Size {size}/Root {root} 0 R/Info {info} 0 R>>\nstartxref\n{start}\n%%EOF\n"
        );
        out.extend_from_slice(table.as_bytes());
        out
    }
}

/// Data as a zlib stream.
fn pack(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Packer::new().pack(data)?;
    // The last block, which is empty, and the checksum.
    out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    let (mut a, mut b) = (1_u32, 0_u32);
    for part in data.chunks(5000) {
        for byte in part {
            a += u32::from(*byte);
            b += a;
        }
        (a, b) = (a % 65521, b % 65521);
    }
    out.extend_from_slice(&(b << 16 | a).to_be_bytes());
    Ok(out)
}

/// A string of characters that stand for the bytes of PDF's own encoding, which has the
/// characters of Latin-1 at their places.
pub(super) fn quoted(text: &[u8]) -> String {
    let mut out = String::from("(");
    for &byte in text {
        match byte {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(char::from(byte));
            }
            b' '..=b'~' => out.push(char::from(byte)),
            _ => {
                let _ = write!(out, "\\{byte:03o}");
            }
        }
    }
    out.push(')');
    out
}

/// A name. What would end one, or stand for another character in it, has a number.
pub(super) fn name(text: &str) -> String {
    let mut out = String::from("/");
    for &byte in text.as_bytes() {
        match byte {
            b'!'..=b'~' if !b"#()<>[]{}/%".contains(&byte) => out.push(char::from(byte)),
            0 => (),
            _ => {
                let _ = write!(out, "#{byte:02X}");
            }
        }
    }
    out
}

/// A string for people to read.
pub(super) fn text(text: &str) -> String {
    let latin = |c: char| matches!(c, ' '..='~' | '\u{a1}'..='\u{ff}');
    if text.chars().all(latin) {
        return quoted(&text.chars().map(|c| c as u8).collect::<Vec<_>>());
    }
    let mut out = String::from("<FEFF");
    for unit in text.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out.push('>');
    out
}
