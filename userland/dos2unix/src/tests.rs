use crate::convert::*;
use std::io::{self, Read};

const DOS2UNIX: How = How {
    from: Break::Dos,
    to: Break::Unix,
    force: false,
    keep_mark: false,
    add_mark: false,
    double: false,
    add_eol: false,
    keep_wide: false,
    assume: None,
    high: High::Keep,
};

/// Gives its text in pieces of one size.
struct Pieces<'a>(&'a [u8], usize);
impl Read for Pieces<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let size = self.1.min(self.0.len()).min(buffer.len());
        buffer[..size].copy_from_slice(&self.0[..size]);
        self.0 = &self.0[size..];
        Ok(size)
    }
}

fn wide(text: &str) -> Vec<u8> {
    let units = "\u{feff}".encode_utf16().chain(text.encode_utf16());
    units.flat_map(u16::to_le_bytes).collect()
}

#[test]
fn pieces_of_any_size_make_one_result() {
    let long = "a line of more than thirty-two bytes, and a tab\t";
    let text = format!("one\r\n\r\n{long}\r\n\r\r\nemoji \u{1f600}\r{long}\n\r\n\r");
    let unix = text.replace("\r\n", "\n");
    let mac = "one\r\n\r\nx\ry\n\r";
    for size in [1, 2, 3, 5, 1000] {
        let run = |how: &How, input: &[u8]| {
            let mut out = Vec::new();
            let (report, result) = convert(how, Pieces(input, size), &mut out);
            result.unwrap();
            (out, report)
        };
        let (out, report) = run(&DOS2UNIX, text.as_bytes());
        assert_eq!(out, unix.as_bytes(), "{size}");
        assert_eq!((report.dos, report.unix, report.mac), (5, 1, 3));
        assert_eq!(run(&DOS2UNIX, &wide(&text)).0, unix.as_bytes());
        let keep = How {
            keep_wide: true,
            keep_mark: true,
            ..DOS2UNIX
        };
        assert_eq!(run(&keep, &wide(&text)).0, wide(&unix));
        let from_mac = How {
            from: Break::Mac,
            ..DOS2UNIX
        };
        assert_eq!(run(&from_mac, mac.as_bytes()).0, b"one\r\n\r\nx\ny\n\n");
    }
}

/// A character cut by the end of the input is an error, which the original drops.
#[test]
fn a_cut_character_is_no_text() {
    for (input, line) in [
        (&b"\xff\xfea\0\n\0b"[..], 2),
        (b"\xff\xfea\0\n\0\n\0\x3d\xd8", 3),
    ] {
        for size in [1, 100] {
            let mut out = Vec::new();
            let (_, result) = convert(&DOS2UNIX, Pieces(input, size), &mut out);
            assert!(matches!(result, Err(Stop::Wide(_, at)) if at == line));
        }
    }
    let keep = How {
        keep_wide: true,
        ..DOS2UNIX
    };
    for size in [1, 100] {
        let input = Pieces(b"\xff\xfea\0\r\0\n\0b", size);
        let (_, result) = convert(&keep, input, &mut Vec::new());
        assert!(matches!(result, Err(Stop::Wide(_, 2))));
    }
}
