//! The text of a packet, written as bytes. A file with millions of packets makes gigabytes of
//! text, so numbers are put down here directly and not through `core::fmt`.
use std::fmt;

/// Text on its way to standard output.
#[derive(Default)]
pub struct Out(pub Vec<u8>);

const HEX: &[u8; 16] = b"0123456789abcdef";

/// `out!(self, "seq {}", n)`: the slow way, for lines that are rare.
#[macro_export]
macro_rules! say {
    ($show:expr, $($arg:tt)*) => { $show.o.fmt(format_args!($($arg)*)) };
}

impl Out {
    pub fn fmt(&mut self, args: fmt::Arguments<'_>) {
        let _ = fmt::Write::write_fmt(self, args);
    }
    #[inline]
    pub fn s(&mut self, text: &str) {
        self.0.extend_from_slice(text.as_bytes());
    }
    #[inline]
    pub fn b(&mut self, text: &[u8]) {
        self.0.extend_from_slice(text);
    }
    #[inline]
    pub fn c(&mut self, byte: u8) {
        self.0.push(byte);
    }
    pub fn dec(&mut self, n: impl Into<u64>) {
        let mut n = n.into();
        let mut text = [0; 20];
        let mut at = text.len();
        loop {
            at -= 1;
            text[at] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.b(&text[at..]);
    }
    /// A number with zeros in front, `width` digits at least.
    pub fn padded(&mut self, n: u64, width: usize) {
        let digits = n.checked_ilog10().unwrap_or(0) as usize + 1;
        for _ in digits..width {
            self.c(b'0');
        }
        self.dec(n);
    }
    pub fn hex2(&mut self, byte: u8) {
        self.b(&[HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]);
    }
    pub fn hex4(&mut self, n: u16) {
        self.hex2((n >> 8) as u8);
        self.hex2(n as u8);
    }
    /// Without zeros in front.
    pub fn hex(&mut self, n: impl Into<u64>) {
        let n = n.into();
        let digits = (67 - (n | 1).leading_zeros()) / 4;
        for digit in (0..digits).rev() {
            self.c(HEX[(n >> (4 * digit) & 15) as usize]);
        }
    }
    pub fn hexes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.hex2(byte);
        }
    }
    /// Bytes in hex with a colon between them, as a hardware address has.
    pub fn colons(&mut self, bytes: &[u8]) {
        for (i, &byte) in bytes.iter().enumerate() {
            if i > 0 {
                self.c(b':');
            }
            self.hex2(byte);
        }
    }
    /// One byte of text from a packet: a terminal must not act on it.
    pub fn safe(&mut self, byte: u8) {
        let mut low = byte;
        if low >= 128 {
            self.s("M-");
            low &= 127;
        }
        if (32..127).contains(&low) {
            self.c(low);
        } else {
            self.b(&[b'^', low ^ 64]);
        }
    }
    pub fn text(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.safe(byte);
        }
    }
    pub fn ip4(&mut self, address: [u8; 4]) {
        for (i, part) in address.into_iter().enumerate() {
            if i > 0 {
                self.c(b'.');
            }
            self.dec(part);
        }
    }
    /// RFC 5952, with IPv4 parts where glibc has them.
    pub fn ip6(&mut self, address: &[u8; 16]) {
        let group = |i: usize| u16::from_be_bytes([address[2 * i], address[2 * i + 1]]);
        let (mut start, mut run) = (0, 1);
        let mut i = 0;
        while i < 8 {
            let n = (i..8).take_while(|&k| group(k) == 0).count();
            if n > run {
                (start, run) = (i, n);
            }
            i += n.max(1);
        }
        let mixed = start == 0 && (run == 6 || run == 5 && group(5) == 0xffff);
        if run < 2 {
            start = 9;
        }
        let mut i = 0;
        while i < 8 {
            if i == start {
                self.s("::");
                i += run;
                continue;
            }
            if i > 0 && i != start.wrapping_add(run) {
                self.c(b':');
            }
            if mixed && i == 6 {
                return self.ip4([address[12], address[13], address[14], address[15]]);
            }
            self.hex(group(i));
            i += 1;
        }
    }
}

impl fmt::Write for Out {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.s(text);
        Ok(())
    }
}

#[test]
fn addresses_are_written_as_the_standard_library_writes_them() {
    let six = [
        "::",
        "::1",
        "1::",
        "2001:db8::1",
        "2001:db8:0:1:0:0:0:1",
        "1:2:3:4:5:6:7:8",
        "1:0:2:0:3:0:4:0",
        "fe80::1:0:0:1",
        "::ffff:1.2.3.4",
        "0:0:1::",
        "1:0:0:2::",
        "64:ff9b::102:304",
        "0:1:2:3:4:5:6:7",
        "1:2:3:4:5:6:0:0",
        "0:0:3:4:5:6:7:8",
    ];
    for text in six {
        let address: std::net::Ipv6Addr = text.parse().unwrap();
        let mut out = Out::default();
        out.ip6(&address.octets());
        assert_eq!(String::from_utf8(out.0).unwrap(), address.to_string());
    }
}

#[test]
fn numbers_have_all_their_digits() {
    let mut out = Out::default();
    for n in [0, 9, 10, 0xff, 0x100, u64::MAX] {
        out.dec(n);
        out.c(b' ');
        out.hex(n);
        out.c(b' ');
        out.padded(n, 3);
        out.c(b'\n');
    }
    let expected = "0 0 000\n9 9 009\n10 a 010\n255 ff 255\n256 100 256\n\
                    18446744073709551615 ffffffffffffffff 18446744073709551615\n";
    assert_eq!(String::from_utf8(out.0).unwrap(), expected);
}
