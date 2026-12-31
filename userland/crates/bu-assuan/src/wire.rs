//! Lines on their way: at most 1000 bytes with their end, and bytes that a line cannot have as they
//! are stand there as `%` and two digits.
//! gpg-agent of Debian takes lines of 1002 bytes with their end, and so does this. It also has a zero
//! in front of some answers at a socket.
use bu_secret::Secret;
use std::io::{self, ErrorKind, Read, Write};

/// The longest line that we send, with its end.
pub const LINE: usize = 1000;
/// The longest one that we take.
pub const LONGEST: usize = LINE + 2;
/// How much data an answer may have.
pub const MOST: usize = 1 << 20;

/// The lines that somebody sends. What was in them does not stay in memory.
pub struct Lines<R> {
    from: R,
    /// Room that never grows, with what came and was not taken from `start` on.
    room: Secret,
    start: usize,
    end: usize,
}
impl<R: Read> Lines<R> {
    pub fn new(from: R) -> Self {
        Self {
            from,
            room: Secret(vec![0; 2 * LINE]),
            start: 0,
            end: 0,
        }
    }
    pub fn from(&self) -> &R {
        &self.from
    }
    pub fn into_from(self) -> R {
        self.from
    }
    /// Whether a whole line is here already, for which nobody has to wait.
    pub fn has_line(&self) -> bool {
        self.room[self.start..self.end].contains(&b'\n')
    }
    /// The next line without its end. None where there are no more, and an error for one that is
    /// too long or not whole.
    pub fn next(&mut self) -> io::Result<Option<&[u8]>> {
        let mut looked = self.start;
        let end = loop {
            let new = &self.room[looked..self.end];
            if let Some(at) = new.iter().position(|b| *b == b'\n') {
                break looked + at;
            }
            if self.end - self.start >= LONGEST {
                return Err(io::Error::new(ErrorKind::InvalidData, "line too long"));
            }
            self.room.0.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
            looked = self.end;
            match self.from.read(&mut self.room.0[self.end..]) {
                Ok(0) if self.end == 0 => return Ok(None),
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(count) => self.end += count,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        };
        let line = self.start..end;
        self.start = end + 1;
        if line.len() >= LONGEST {
            return Err(io::Error::new(ErrorKind::InvalidData, "line too long"));
        }
        let line = &self.room[line];
        let front = line.iter().take_while(|b| **b == 0).count();
        let line = &line[front..];
        Ok(Some(line.strip_suffix(b"\r").unwrap_or(line)))
    }
}

fn digit(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|own| own as u8)
}
/// Add what a line stands for. A `%` without two digits is one.
pub fn plain(raw: &[u8], out: &mut Vec<u8>) {
    let mut rest = raw;
    while let Some((first, after)) = rest.split_first() {
        let digits = after.get(..2).filter(|_| *first == b'%');
        let own = digits.and_then(|own| Some(digit(own[0])? << 4 | digit(own[1])?));
        out.push(own.unwrap_or(*first));
        rest = if own.is_some() { &after[2..] } else { after };
    }
}
/// The same for a word, in which a `+` is a space.
pub fn word(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for (at, part) in raw.split(|b| *b == b'+').enumerate() {
        out.extend(&b" "[..usize::from(at > 0)]);
        plain(part, &mut out);
    }
    out
}
/// A text within a line of its own, or as a word with `+` for each space.
pub fn escaped(raw: &[u8], as_word: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw {
        match b {
            b' ' if as_word => out.push('+'),
            b'+' | b'"' if as_word => out.push_str(&format!("%{b:02X}")),
            b'%' | 0..=31 | 127 => out.push_str(&format!("%{b:02X}")),
            // It is text, or else its bytes stand for themselves.
            _ => out.push(char::from(*b)),
        }
    }
    // Back to the bytes that were characters.
    match out.is_ascii() {
        true => out,
        false => String::from_utf8_lossy(&out.chars().map(|c| c as u8).collect::<Vec<_>>()).into(),
    }
}
/// Send bytes as D lines.
pub fn data(to: &mut impl Write, raw: &[u8]) -> io::Result<()> {
    let mut line = Secret(Vec::with_capacity(LINE));
    let mut send = |line: &mut Secret| {
        line.0.push(b'\n');
        let done = to.write_all(line);
        bu_sys::wipe(&mut line.0);
        line.0.clear();
        done
    };
    for b in raw {
        if line.is_empty() {
            line.0.extend(b"D ");
        }
        match b {
            b'%' | b'\r' | b'\n' => {
                let digits = [b >> 4, b & 15].map(|own| b"0123456789ABCDEF"[usize::from(own)]);
                line.0.push(b'%');
                line.0.extend(digits);
            }
            b => line.0.push(*b),
        }
        if line.len() > LINE - 4 {
            send(&mut line)?;
        }
    }
    match line.is_empty() {
        true => Ok(()),
        false => send(&mut line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_goes_through_lines() {
        let raw: Vec<u8> = (0..6000).map(|at| (at % 256) as u8).collect();
        let mut sent = Vec::new();
        data(&mut sent, &raw).unwrap();
        let mut lines = Lines::new(&sent[..]);
        let mut again = Vec::new();
        while let Some(line) = lines.next().unwrap() {
            plain(line.strip_prefix(b"D ").unwrap(), &mut again);
        }
        assert_eq!(again, raw);
    }
    #[test]
    fn a_line_has_an_end() {
        let long = [b'x'; LONGEST];
        assert!(Lines::new(&long[..]).next().is_err());
        assert!(Lines::new(&[&long[..], b"\n"].concat()[..]).next().is_err());
        assert!(Lines::new(&b"half"[..]).next().is_err());
        let whole = [&long[1..], b"\n\0next\r\n"].concat();
        let mut lines = Lines::new(&whole[..]);
        assert_eq!(lines.next().unwrap().unwrap().len(), LONGEST - 1);
        assert_eq!(lines.next().unwrap(), Some(&b"next"[..]));
        assert!(lines.next().unwrap().is_none());
    }
    #[test]
    fn words_have_no_spaces() {
        assert_eq!(word(b"a+b%2B%0a%zz%4"), b"a b+\n%zz%4");
        assert_eq!(escaped("ü +\n%".as_bytes(), true), "ü+%2B%0A%25");
        assert_eq!(escaped(b"a b", false), "a b");
        assert_eq!(
            word(escaped("ü +\n%".as_bytes(), true).as_bytes()),
            "ü +\n%".as_bytes()
        );
    }
}
