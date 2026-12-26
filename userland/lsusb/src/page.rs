//! The text of one device, and a reader over the bytes of a descriptor.
//! Column widths and wording come from usbutils 018 (suite/README.md).
use std::fmt::Write as _;
use std::io::Write as _;

/// Text under construction. Strings of a device may hold any byte.
#[derive(Default)]
pub struct Page {
    pub out: Vec<u8>,
}

/// One line of a page. Writing to a vector cannot fail.
macro_rules! say {
    ($page:expr, $($arg:tt)*) => {{
        let _ = std::io::Write::write_fmt(&mut $page.out, format_args!("{}\n", format_args!($($arg)*)));
    }};
}
pub(crate) use say;

/// Sets of named bits, each a bit number and its name.
pub type Bits = [(u8, &'static str)];

impl Page {
    /// A decimal value that ends `width` columns after the indent.
    pub fn wide(&mut self, indent: usize, width: usize, label: &str, value: u32) {
        let value = format!("{value:5}");
        let label_width = width - value.len();
        say!(self, "{:indent$}{label:label_width$}{value}", "");
    }

    pub fn num(&mut self, indent: usize, label: &str, value: impl Into<u32>) {
        self.wide(indent, 25, label, value.into());
    }

    /// A decimal value and what it means.
    pub fn named(&mut self, indent: usize, label: &str, value: impl Into<u32>, name: &str) {
        self.named_wide(indent, 25, label, value.into(), name);
    }

    pub fn named_wide(&mut self, indent: usize, width: usize, label: &str, value: u32, name: &str) {
        let value = format!("{value:5}");
        let label_width = width - value.len();
        say!(self, "{:indent$}{label:label_width$}{value} {name}", "");
    }

    /// The number of a string descriptor and the string itself.
    pub fn string(&mut self, indent: usize, width: usize, label: &str, index: u8, text: &[u8]) {
        let label_width = width - 5;
        let _ = write!(self.out, "{:indent$}{label:label_width$}{index:5} ", "");
        self.out.extend(shown(text));
        self.out.push(b'\n');
    }

    /// Hexadecimal digits that start `column` columns after the indent.
    pub fn hex(&mut self, indent: usize, column: usize, label: &str, digits: usize, value: u64) {
        say!(self, "{:indent$}{label:column$}0x{value:0digits$x}", "");
    }

    /// A release number in binary-coded decimal, as in `2.00`.
    pub fn bcd(&mut self, indent: usize, width: usize, label: &str, value: u16) {
        let label_width = width - 5;
        let (high, low) = (value >> 8, value & 0xff);
        say!(
            self,
            "{:indent$}{label:label_width$}{high:2x}.{low:02x}",
            ""
        );
    }

    /// The name of each set bit on its own line.
    pub fn bits(&mut self, indent: usize, value: u64, names: &Bits) {
        for (bit, name) in names {
            if value >> bit & 1 != 0 {
                say!(self, "{:indent$}{name}", "");
            }
        }
    }

    /// A label and the bytes after it, for what has no decoder.
    pub fn raw(&mut self, indent: usize, label: &str, bytes: &[u8]) {
        say!(self, "{:indent$}{label}{}", "", hex_list(bytes));
    }

    pub fn unrecognized(&mut self, indent: usize, bytes: &[u8]) {
        self.raw(indent, "** UNRECOGNIZED: ", bytes);
    }

    /// Bytes that a descriptor has after its last field.
    pub fn junk(&mut self, indent: usize, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.raw(indent, "junk at descriptor end:", bytes);
        }
    }

    pub fn too_short(&mut self) {
        say!(self, "      Warning: Descriptor too short");
    }
}

/// Text that a device chose for itself, with a question mark for each control
/// character and for what is not UTF-8. A device must not move the cursor or
/// add lines of its own.
pub fn shown(text: &[u8]) -> Vec<u8> {
    let mark = |c: char| {
        if c.is_control() || c == char::REPLACEMENT_CHARACTER {
            '?'
        } else {
            c
        }
    };
    let text: String = String::from_utf8_lossy(text).chars().map(mark).collect();
    text.into_bytes()
}

/// Each byte as a space and two digits.
pub fn hex_list(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, " {b:02x}");
        s
    })
}

/// A 16-byte identifier. The first three groups are little endian.
pub fn guid(b: &[u8; 16]) -> String {
    let mut s = String::from("{");
    for (i, at) in [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15]
        .into_iter()
        .enumerate()
    {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        let _ = write!(s, "{:02x}", b[at]);
    }
    s + "}"
}

/// The fields of a descriptor in order. Every multi-byte field on the bus is
/// little endian. A read past the end is `None`.
#[derive(Clone, Copy)]
pub struct Fields<'a>(pub &'a [u8]);

impl<'a> Fields<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }

    /// An unsigned number of `n` bytes, eight at most.
    pub fn int(&mut self, n: usize) -> Option<u64> {
        Some(
            self.take(n)?
                .iter()
                .rev()
                .fold(0, |v, b| v << 8 | u64::from(*b)),
        )
    }

    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        Some(self.int(2)? as u16)
    }

    pub fn u32(&mut self) -> Option<u32> {
        Some(self.int(4)? as u32)
    }

    pub fn guid(&mut self) -> Option<String> {
        self.take(16)?.try_into().ok().map(guid)
    }
}
