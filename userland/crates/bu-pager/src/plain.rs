//! What a line looks like: without the sequences that -R acts on, and without
//! the characters under others. Searches and the arithmetic of columns use it.
use super::{
    glyph::Overstrike,
    options::{Options, Processing},
};
use bu_bytes::{ByteSlice, Unit};

/// LESSANSIMIDCHARS and LESSANSIENDCHARS: what a sequence consists of between
/// Escape and its end, and the ends that make -R send it to the terminal.
#[derive(Clone)]
pub struct Sequences {
    pub middle: Vec<u8>,
    pub end: Vec<u8>,
}
impl Default for Sequences {
    fn default() -> Self {
        Self {
            middle: b"0123456789:;[?!\"'#%()*+ ".to_vec(),
            end: Vec::new(),
        }
    }
}

/// A sequence at the start of `s`, and what -R does with it.
#[derive(Debug, PartialEq, Eq)]
pub enum Sequence {
    /// A color, a font, or a link, and what LESSANSIENDCHARS adds.
    Sent(usize),
    /// Any other, which could move the cursor or erase text.
    LeftOut(usize),
}
impl Sequence {
    pub fn len(&self) -> usize {
        let (Self::Sent(len) | Self::LeftOut(len)) = *self;
        len
    }
}

impl Sequences {
    pub fn at(&self, s: &[u8]) -> Sequence {
        if let Some(len) = color(s) {
            return Sequence::Sent(len);
        }
        if let Some(title) = s.strip_prefix(b"\x1b]") {
            let end = title.iter().position(u8::is_ascii_control);
            // Without its end it is text.
            let len = end.map_or(0, |at| match &title[at..] {
                [7, ..] => at + 1,
                [27, b'\\', ..] => at + 2,
                _ => 0,
            });
            return Sequence::LeftOut(2 + len);
        }
        let middle = s[1..].iter().take_while(|c| self.middle.contains(c));
        let len = (middle.count() + 2).min(s.len());
        if len > 2 && self.end.contains(&s[len - 1]) {
            Sequence::Sent(len)
        } else {
            Sequence::LeftOut(len)
        }
    }
}

/// The start or the end of a link.
pub struct LinkSequence<'a> {
    pub len: usize,
    pub parameters: &'a [u8],
    /// Where it leads. The end of a link has nothing here.
    pub uri: &'a [u8],
}

/// Read `ESC ] 8 ; PARAMETERS ; URI`, up to BEL or ESC \.
pub fn link(s: &[u8]) -> Option<LinkSequence<'_>> {
    let body = s.strip_prefix(b"\x1b]8;")?;
    let len = color(s)?;
    let end = body.iter().position(u8::is_ascii_control)?;
    let split = body[..end].iter().position(|&c| c == b';')?;
    Some(LinkSequence {
        len,
        parameters: &body[..split],
        uri: &body[split + 1..end],
    })
}

// Accept ECMA-48 SGR and exclude cursor movement.
// OSC 8 hyperlink delimiters follow XTerm Control Sequences and less(1) -R.
fn color(s: &[u8]) -> Option<usize> {
    if let Some(body) = s.strip_prefix(b"\x1b[") {
        let n = body
            .iter()
            .take_while(|&&c| c.is_ascii_digit() || matches!(c, b';' | b':'))
            .count();
        return (body.get(n) == Some(&b'm')).then_some(n + 3);
    }
    let body = s.strip_prefix(b"\x1b]8;")?;
    let n = body.iter().position(u8::is_ascii_control)?;
    // Some terminals act on U+0080 to U+009F, which could end the link here.
    let acts = |unit| {
        matches!(
            unit,
            Unit::Scalar('\u{80}'..='\u{9f}') | Unit::Invalid(0x80..=0x9f)
        )
    };
    if body[..n].units().any(acts) {
        return None;
    }
    let tail = &body[n..];
    if tail.starts_with(b"\x1b\\") {
        Some(n + 6)
    } else if tail[0] == 7 {
        Some(n + 5)
    } else {
        None
    }
}

/// What the options say about the looks of a line.
pub struct Plain {
    sequences: Option<Sequences>,
    overstrikes: bool,
}

/// A line as it looks, with the place in the line of each of its bytes.
pub struct Seen {
    pub text: Vec<u8>,
    pub starts: Vec<usize>,
    pub ends: Vec<usize>,
}

impl Plain {
    pub fn new(opt: &Options) -> Self {
        let bs = opt.bs.unwrap_or(opt.special);
        Self {
            sequences: opt.ansi.then(|| opt.sequences.clone()),
            overstrikes: !opt.more && bs == Processing::Normal,
        }
    }

    /// Nothing if the line looks as it is.
    pub fn of(&self, line: &[u8]) -> Option<Seen> {
        let bs = self.overstrikes && line.contains(&8);
        let sequences = self.sequences.as_ref().filter(|_| line.contains(&27));
        if !bs && sequences.is_none() {
            return None;
        }
        let mut seen = Seen {
            text: Vec::new(),
            starts: Vec::new(),
            ends: Vec::new(),
        };
        let mut at = 0;
        while let Some(unit) = line[at..].units().next() {
            let tail = &line[at..];
            if let Some(sequences) = sequences.filter(|_| tail[0] == 27) {
                at += sequences.at(tail).len();
                continue;
            }
            let mut shown = &tail[..unit.width()];
            let mut len = shown.len();
            if bs && tail.get(len) == Some(&8) && tail.len() > len + 1 {
                let width = |next: &[u8]| match next.units().next() {
                    Some(Unit::Scalar(c)) if !c.is_control() => Some(c.len_utf8()),
                    _ => None,
                };
                let Some(over) = Overstrike::read(tail, len, width) else {
                    at += len + 1;
                    continue;
                };
                len = over.consumed;
                shown = &tail[over.shown];
            }
            seen.text.extend_from_slice(shown);
            seen.starts.extend(shown.iter().map(|_| at));
            seen.ends.extend(shown.iter().map(|_| at + len));
            at += len;
        }
        seen.starts.push(at);
        Some(seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_that_are_no_color_are_left_out() {
        let sequences = Sequences::default();
        for (text, len) in [
            ("\x1b[2Kx", 4),
            ("\x1b(Bx", 3),
            ("\x1b7gx", 3),
            ("\x1bZk", 2),
        ] {
            assert_eq!(
                sequences.at(text.as_bytes()),
                Sequence::LeftOut(len),
                "{text:?}"
            );
        }
        assert_eq!(sequences.at(b"\x1b"), Sequence::LeftOut(1));
        assert_eq!(sequences.at(b"\x1b[?25"), Sequence::LeftOut(5));
        assert_eq!(sequences.at(b"\x1b]0;a title\x07b"), Sequence::LeftOut(12));
        assert_eq!(sequences.at(b"\x1b]0;no end"), Sequence::LeftOut(2));
        assert_eq!(sequences.at(b"\x1b[1;31mx"), Sequence::Sent(7));
        assert_eq!(sequences.at(b"\x1b]8;;http://x\x07y"), Sequence::Sent(14));
        let ends_early = "\x1b]8;;x\u{9c}\u{9b}2J\x07y";
        assert_eq!(sequences.at(ends_early.as_bytes()), Sequence::LeftOut(13));
        let more = Sequences {
            end: b"mK".to_vec(),
            ..sequences
        };
        assert_eq!(more.at(b"\x1b[2Kx"), Sequence::Sent(4));
    }

    #[test]
    fn a_line_as_it_looks() {
        let plain = Plain {
            sequences: Some(Sequences::default()),
            overstrikes: true,
        };
        let seen = plain.of(b"a\x08ab\x08b _\x08c\x1b[1md\x1b[K").unwrap();
        assert_eq!(seen.text, b"ab cd");
        assert_eq!(seen.starts, [0, 3, 6, 7, 14, 18]);
        assert_eq!(seen.ends, [3, 6, 7, 10, 15]);
        assert!(plain.of(b"plain").is_none());
    }
}
