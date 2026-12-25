//! What one character of the text looks like, and the columns it takes: a tab,
//! a code for a control character, an overstrike, or the character itself.
use super::{
    charset::unprintable,
    layout::caret,
    options::{Options, Processing},
    plain::Sequence,
};
use bu_bytes::Unit;
use std::borrow::Cow;

/// What characters with a backspace between them look like together.
pub(crate) struct Overstrike {
    /// Where the character that shows is, in bytes.
    pub shown: std::ops::Range<usize>,
    pub consumed: usize,
    pub bold: bool,
    pub underlined: bool,
}

impl Overstrike {
    /// Read them at the start of `tail`, whose first character has `first` bytes.
    /// `width` gives the bytes of a character that can go over another.
    pub fn read(tail: &[u8], first: usize, width: impl Fn(&[u8]) -> Option<usize>) -> Option<Self> {
        let mut over = Self {
            shown: 0..first,
            consumed: first,
            bold: false,
            underlined: false,
        };
        while tail.get(over.consumed) == Some(&8) {
            let start = over.consumed + 1;
            let Some(len) = width(&tail[start..]) else {
                break;
            };
            let next = start..start + len;
            let (below, above) = (&tail[over.shown.clone()], &tail[next.clone()]);
            if below == above && (below != b"_" || over.underlined) {
                over.bold = true;
            } else if below == b"_" || above == b"_" {
                over.underlined = true;
            }
            over.consumed = next.end;
            if above != b"_" {
                over.shown = next;
            }
        }
        (over.consumed > first).then_some(over)
    }
}

/// The style of text that is bold and underlined.
pub(crate) const BOTH: u8 = b'+';

pub(crate) struct Glyph<'t> {
    /// Nothing for a tab, which is as many spaces as it has columns.
    pub part: Cow<'t, [u8]>,
    pub cols: usize,
    /// The bytes of the text that it stands for.
    pub consumed: usize,
    /// The letter of -D for its style.
    pub effect: Option<u8>,
}

/// What the columns of a line depend on.
#[derive(Clone, Copy)]
pub(crate) struct Ruler<'a> {
    pub opt: &'a Options,
    pub tabs: &'a [usize],
}

impl Ruler<'_> {
    /// The glyph at the start of `tail`, after `column` columns.
    pub fn glyph<'t>(&self, tail: &'t [u8], column: usize) -> Option<Glyph<'t>> {
        let opt = self.opt;
        let unit = opt.charset.unit(tail)?;
        let bytes = &tail[..unit.width()];
        let plain = |cols| Glyph {
            part: Cow::Borrowed(bytes),
            cols,
            consumed: bytes.len(),
            effect: None,
        };
        let code = |code: Vec<u8>, effect| Glyph {
            cols: code.len(),
            part: Cow::Owned(code),
            consumed: bytes.len(),
            effect,
        };
        let bs = opt.bs.unwrap_or(opt.special);
        let cr = opt.cr.unwrap_or(opt.special);
        let tab = opt.tab.unwrap_or(opt.special);
        Some(match unit {
            Unit::Scalar('\t') if tab != Processing::Control => Glyph {
                part: Cow::Borrowed(b""),
                ..plain(self.tab(column))
            },
            Unit::Scalar('\x08') if bs == Processing::Raw => plain(0),
            Unit::Scalar('\r') if cr == Processing::Raw => plain(0),
            // less(1), NATIONAL CHARACTER SETS and -D (C).
            Unit::Scalar(c) if c.is_ascii_control() && !opt.raw => {
                if opt.more {
                    code(vec![b'^', bytes[0] ^ 0x40], None)
                } else {
                    code(caret(bytes[0]), Some(b'C'))
                }
            }
            // The less 668 capture shows both as codes, and more(1) shows neither.
            Unit::Scalar(c) if unprintable(c) && !opt.raw && !opt.more => {
                code(opt.charset.point(c), Some(b'B'))
            }
            Unit::Invalid(b) if !opt.more && !opt.charset.is_text(b) => {
                code(opt.charset.byte(b), Some(b'C'))
            }
            _ if !opt.more
                && bs == Processing::Normal
                && tail.get(bytes.len()) == Some(&8)
                && tail.len() > bytes.len() + 1 =>
            {
                let width = |next: &[u8]| {
                    let text = opt.charset.unit(next).filter(|unit| match *unit {
                        Unit::Scalar(c) => !c.is_control(),
                        Unit::Invalid(b) => opt.charset.is_text(b),
                    });
                    text.map(|unit| unit.width())
                };
                // less 668 drops the first character and shows a control or a malformed
                // byte after the backspace as it does anywhere else.
                let Some(over) = Overstrike::read(tail, bytes.len(), width) else {
                    return Some(Glyph {
                        part: Cow::Borrowed(b""),
                        cols: 0,
                        consumed: bytes.len() + 1,
                        effect: None,
                    });
                };
                let shown = &tail[over.shown];
                Glyph {
                    part: Cow::Borrowed(shown),
                    cols: bu_screen::columns(shown),
                    consumed: over.consumed,
                    effect: match (over.bold, over.underlined) {
                        (true, true) => Some(BOTH),
                        (true, false) => Some(b'd'),
                        (false, true) => Some(b'u'),
                        _ => None,
                    },
                }
            }
            Unit::Scalar(c) => plain(bu_locale::wcwidth(c).max(0) as usize),
            Unit::Invalid(_) => plain(1),
        })
    }

    /// The columns from one to the next tab stop.
    fn tab(&self, column: usize) -> usize {
        let last = *self.tabs.last().unwrap_or(&8);
        let step = last - self.tabs.iter().rev().nth(1).copied().unwrap_or(0);
        let stop = self.tabs.iter().find(|&&stop| stop > column);
        stop.map_or_else(
            || step - column.saturating_sub(last) % step,
            |stop| stop - column,
        )
    }

    /// The columns that the text of a line takes up to a byte.
    pub fn columns(&self, text: &[u8], end: usize) -> usize {
        let mut column = 0usize;
        let mut at = 0;
        while at < end {
            let tail = &text[at..];
            if self.opt.ansi && tail[0] == 27 {
                let (Sequence::Sent(n) | Sequence::LeftOut(n)) = self.opt.sequences.at(tail);
                at += n;
                continue;
            }
            let Some(glyph) = self.glyph(tail, column) else {
                break;
            };
            column = column.saturating_add(glyph.cols);
            if tail[0] == 8 && self.opt.bs.unwrap_or(self.opt.special) == Processing::Raw {
                column = column.saturating_sub(1);
            }
            at += glyph.consumed;
        }
        column
    }
}
