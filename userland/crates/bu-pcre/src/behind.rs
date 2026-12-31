//! How far back lookbehinds start. What they refer to and call can stand anywhere in the
//! pattern, so that this comes after all of it is read.
use super::{run, run::Way, Atom, Behind, Branches, Condition, Error::Syntax, Look, Piece, Result};
use bu_bytes::Charset;

/// The least and the greatest number of characters that something matches, if a lookbehind
/// can hold it.
type Width = Option<(usize, usize)>;

struct Widths<'a> {
    /// The first group with each number.
    groups: Vec<Option<&'a Branches>>,
    known: Vec<Width>,
    /// The groups around the place that is measured. None of them has a width there.
    open: Vec<bool>,
    charset: Charset,
    /// Whether groups can have the same number. Then no reference has a width.
    reset: bool,
    /// Whether one without a greatest length is fine.
    any: bool,
}

/// Measure every lookbehind of a pattern.
pub fn measure(branches: &Branches, groups: usize, charset: Charset, reset: bool, any: bool) -> Result<()> {
    let mut widths = Widths {
        groups: vec![None; groups + 1],
        known: vec![None; groups + 1],
        open: vec![false; groups + 1],
        charset,
        reset,
        any,
    };
    run::list(branches, &mut widths.groups);
    widths.looks(branches)
}

fn has_byte(seq: &[Piece]) -> bool {
    seq.iter().any(|piece| match &piece.atom {
        Atom::Byte => true,
        Atom::Group(b, _) | Atom::Atomic(b) | Atom::Cond(_, b) => b.iter().any(|seq| has_byte(seq)),
        _ => false,
    })
}

impl<'a> Widths<'a> {
    /// The lookbehinds in these branches.
    fn looks(&mut self, branches: &'a Branches) -> Result<()> {
        for piece in branches.iter().flatten() {
            match &piece.atom {
                Atom::Group(inner, Some(id)) => {
                    let outer = std::mem::replace(&mut self.open[*id], true);
                    self.looks(inner)?;
                    self.open[*id] = outer;
                }
                Atom::Group(inner, None) | Atom::Atomic(inner) => self.looks(inner)?,
                Atom::Look(look) => self.look(look)?,
                Atom::Cond(condition, inner) => {
                    if let Condition::Look(look) = condition {
                        self.look(look)?;
                    }
                    self.looks(inner)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn look(&mut self, look: &'a Look) -> Result<()> {
        if let Some(behind) = &look.behind {
            let widths = look.branches.iter().map(|seq| self.branch(seq));
            let widths = widths.collect::<Result<_>>()?;
            assert!(behind.set(widths).is_ok(), "each is measured once");
        }
        self.looks(&look.branches)
    }
    fn branch(&mut self, seq: &'a [Piece]) -> Result<Behind> {
        if self.charset == Charset::Utf8 && has_byte(seq) {
            return Err(Syntax(
                "\\C is not allowed in a lookbehind assertion in UTF-8 mode",
            ));
        }
        let width = self.sequence(seq);
        if self.any && width.is_none_or(|(least, most)| least != most) {
            return Ok(match width {
                Some((least, most)) => Behind::Within(least, most),
                None => Behind::Nearest(Way::new(seq)),
            });
        }
        match width.ok_or(Syntax("length of lookbehind assertion is not limited"))? {
            (least, most) if least != most && most > 255 => Err(Syntax(
                "branch too long in variable-length lookbehind assertion",
            )),
            (_, 65536..) => Err(Syntax("lookbehind assertion is too long")),
            (least, most) => Ok(Behind::Within(least, most)),
        }
    }
    /// The width of the group with a number, or none for a group that contains itself.
    fn group(&mut self, id: usize) -> Width {
        if self.known[id].is_none() && !self.open[id] {
            self.open[id] = true;
            self.known[id] = self.groups[id].and_then(|branches| self.either(branches));
            self.open[id] = false;
        }
        self.known[id].filter(|_| !self.open[id])
    }
    /// The widths of all branches together.
    fn either(&mut self, branches: &'a Branches) -> Width {
        let mut widths = branches.iter().map(|seq| self.sequence(seq));
        let first = widths.next()??;
        widths.try_fold(first, |(least, most), width| {
            width.map(|(a, b)| (least.min(a), most.max(b)))
        })
    }
    fn sequence(&mut self, seq: &'a [Piece]) -> Width {
        seq.iter().try_fold((0usize, 0usize), |sum, p| {
            if p.max == 0 {
                return Some(sum);
            }
            let (least, most) = match &p.atom {
                Atom::Char(_) | Atom::Invalid(_) | Atom::Byte => (1, 1),
                Atom::Group(b, _) | Atom::Atomic(b) => self.either(b)?,
                Atom::Cond(Condition::Define, _) => (0, 0),
                Atom::Cond(_, b) if b.len() == 1 => (0, self.either(b)?.1),
                Atom::Cond(_, b) => self.either(b)?,
                Atom::Newline(_) => (1, 2),
                Atom::Cluster(_) => return None,
                Atom::Ref(ids, _) => match ids[..] {
                    [id] if !self.reset => self.group(id)?,
                    _ => return None,
                },
                Atom::Call(id) => self.group(*id)?,
                _ => (0, 0),
            };
            if most != 0 && p.max == usize::MAX {
                return None;
            }
            Some((
                sum.0.checked_add(least.checked_mul(p.min)?)?,
                sum.1.checked_add(if most == 0 {
                    0
                } else {
                    most.checked_mul(p.max)?
                })?,
            ))
        })
    }
}
