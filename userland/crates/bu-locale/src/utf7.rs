//! UTF-7 (RFC 2152), and the form of it for the names of mailboxes (RFC 3501 section
//! 5.1.3). What is not written as itself is UTF-16 in Base64, between a sign that begins
//! it and a dash.
use super::charset::Error;

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// What has been read or written of a run in Base64.
#[derive(Clone, Copy, Debug, Default)]
pub struct Run {
    is_open: bool,
    bits: u32,
    /// How many of the bits are still to be read or written.
    count: u32,
    /// The first half of a character above U+FFFF.
    high: Option<u16>,
}

fn sign(mailbox: bool) -> u8 {
    if mailbox {
        b'&'
    } else {
        b'+'
    }
}
fn digit(mailbox: bool, byte: u8) -> Option<u32> {
    let byte = match byte {
        b',' if mailbox => b'/',
        b'/' if mailbox => return None,
        byte => byte,
    };
    DIGITS.iter().position(|&b| b == byte).map(|n| n as u32)
}

impl Run {
    /// Whether a run could not end here: a character is not complete, or the bits that
    /// are left are not the padding of the last one.
    pub fn is_cut(&self) -> bool {
        let rest = self.bits & ((1 << self.count) - 1);
        self.high.is_some() || self.count >= 6 || rest != 0
    }

    /// The next character and how many bytes it takes. What is no character ends a run.
    pub fn next(&mut self, mailbox: bool, input: &[u8]) -> Result<(Option<char>, usize), Error> {
        let found = self.read(mailbox, input);
        if matches!(found, Err(Error::Invalid(_))) {
            *self = Self::default();
        }
        found
    }

    fn read(&mut self, mailbox: bool, input: &[u8]) -> Result<(Option<char>, usize), Error> {
        let first = *input.first().ok_or(Error::Short)?;
        if self.is_open {
            if let Some(digit) = digit(mailbox, first) {
                return self.more(digit).map(|c| (c, 1));
            }
            if self.is_cut() || first != b'-' && mailbox {
                return Err(Error::Invalid(1));
            }
            *self = Self::default();
            if first == b'-' {
                return Ok((None, 1));
            }
        }
        if first == sign(mailbox) {
            if *input.get(1).ok_or(Error::Short)? == b'-' {
                return Ok((Some(char::from(first)), 2));
            }
            self.is_open = true;
            return Ok((None, 1));
        }
        let is_direct = match first {
            _ if mailbox => matches!(first, b' '..=b'~'),
            b'\\' | b'~' => false,
            _ => matches!(first, b' '..=b'~' | b'\t' | b'\n' | b'\r'),
        };
        let c = is_direct.then_some(char::from(first));
        c.map(|c| (Some(c), 1)).ok_or(Error::Invalid(1))
    }

    fn more(&mut self, digit: u32) -> Result<Option<char>, Error> {
        let bits = self.bits << 6 | digit;
        let count = self.count + 6;
        if count < 16 {
            (self.bits, self.count) = (bits, count);
            return Ok(None);
        }
        let unit = (bits >> (count - 16)) as u16;
        let mut found = None;
        let mut high = None;
        match (self.high, unit) {
            (None, 0xd800..=0xdbff) => high = Some(unit),
            (Some(first), 0xdc00..=0xdfff) => {
                found = char::decode_utf16([first, unit])
                    .next()
                    .and_then(Result::ok);
            }
            (None, _) => found = Some(char::from_u32(unit.into()).ok_or(Error::Invalid(1))?),
            _ => return Err(Error::Invalid(1)),
        }
        (self.bits, self.count, self.high) = (bits, count - 16, high);
        Ok(found)
    }

    pub fn push(&mut self, mailbox: bool, c: char, out: &mut Vec<u8>) {
        let sign = sign(mailbox);
        let own = u8::try_from(c).ok().filter(|&byte| match byte {
            _ if mailbox => matches!(byte, b' '..=b'~'),
            _ if byte == sign => !self.is_open,
            _ => byte.is_ascii_alphanumeric() || b" \t\r\n'(),-./:?".contains(&byte),
        });
        if let Some(byte) = own {
            self.close(mailbox, Some(byte), out);
            out.push(byte);
            if byte == sign {
                out.push(b'-');
            }
            return;
        }
        if !self.is_open {
            out.push(sign);
            self.is_open = true;
        }
        for &mut unit in c.encode_utf16(&mut [0; 2]) {
            self.bits = self.bits << 16 | u32::from(unit);
            self.count += 16;
            while self.count >= 6 {
                self.count -= 6;
                self.digit(mailbox, self.bits >> self.count, out);
            }
        }
    }

    fn digit(&self, mailbox: bool, bits: u32, out: &mut Vec<u8>) {
        out.push(match DIGITS[bits as usize & 63] {
            b'/' if mailbox => b',',
            digit => digit,
        });
    }

    /// End a run before a byte, or at the end of the text. The dash is not needed
    /// before a byte that cannot be one of the run.
    pub fn close(&mut self, mailbox: bool, before: Option<u8>, out: &mut Vec<u8>) {
        if !self.is_open {
            return;
        }
        if self.count > 0 {
            self.digit(mailbox, self.bits << (6 - self.count), out);
        }
        let is_plain = |byte| byte != b'-' && digit(mailbox, byte).is_none();
        if mailbox || !before.is_some_and(is_plain) {
            out.push(b'-');
        }
        *self = Self::default();
    }
}
