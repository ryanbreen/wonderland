//! What a search for lines can ask first: an extended regular expression that a
//! line matches whenever it matches the pattern. That kind takes one pass over
//! many lines, and what it finds is mostly right.
use super::{
    class::{high, Fold, High, Set},
    Atom, Branches, Empty, Look, Piece, Regex,
};
use bu_bytes::Charset;

/// The expression, and whether it finds the same lines as the pattern.
pub struct Outline {
    pub extended: Vec<u8>,
    pub exact: bool,
    /// What a character is in it. A pattern can begin with (*UTF) in any locale.
    pub charset: Charset,
}

/// How many characters an expression can stand for once its repetitions are
/// written out. A larger one costs more than it saves.
const LARGEST: usize = 2000;

struct Writer<'a> {
    /// The branches of each group that captures, wherever it is.
    groups: Vec<(usize, &'a Branches)>,
    charset: Charset,
    out: Vec<u8>,
    exact: bool,
}

fn collect<'a>(branches: &'a Branches, groups: &mut Vec<(usize, &'a Branches)>) {
    for piece in branches.iter().flatten() {
        match &piece.atom {
            Atom::Group(inner, id) => {
                groups.extend(id.map(|id| (id, inner)));
                collect(inner, groups);
            }
            Atom::Atomic(inner) => collect(inner, groups),
            Atom::Look(look) => collect(&look.branches, groups),
            _ => {}
        }
    }
}

/// Whether only the text of a match decides whether it is one.
fn free(branches: &Branches) -> bool {
    branches.iter().flatten().all(|piece| match &piece.atom {
        Atom::Char(_) => true,
        Atom::Group(inner, _) => free(inner),
        _ => false,
    })
}

impl Writer<'_> {
    fn char(&mut self, c: char) {
        match u8::try_from(c) {
            Ok(b) if self.charset == Charset::Bytes => self.out.push(b),
            _ => self
                .out
                .extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }

    /// A bracket expression for one character of SET, or nothing if none is in it.
    fn set(&mut self, set: &Set) -> Option<()> {
        let bytes = self.charset == Charset::Bytes;
        let low: Vec<char> = (0..if bytes { 0x100 } else { 0x80 })
            .filter_map(char::from_u32)
            // A line has no end of a line in it.
            .filter(|&c| c != '\n' && set.matches(c))
            .collect();
        let high = if bytes { High::None } else { high(set) };
        if let ([c], High::None) = (&low[..], &high) {
            if br"\.^$[*+?(){}|".contains(&(*c as u8)) && c.is_ascii() {
                self.out.push(b'\\');
            }
            self.char(*c);
            return Some(());
        }
        if low.is_empty() && matches!(high, High::None) {
            return None;
        }
        if low == ['-', '^'] && matches!(high, High::None) {
            self.out.extend_from_slice(b"[-^]");
            return Some(());
        }
        // These would mean something else in some places of the brackets.
        let special = |c: &char| "]^-[".contains(*c);
        self.out.push(b'[');
        if low.contains(&']') {
            self.out.push(b']');
        }
        let mut rest = low.iter().copied().filter(|c| !special(c)).peekable();
        while let Some(first) = rest.next() {
            let mut last = first;
            while let Some(next) = rest.next_if(|&c| c as u32 == last as u32 + 1) {
                last = next;
            }
            self.char(first);
            if last != first {
                self.out.push(b'-');
                self.char(last);
            }
        }
        match high {
            High::None => {}
            High::These(these) => these.iter().for_each(|&c| self.char(c)),
            High::All | High::Unknown => {
                self.exact &= matches!(high, High::All);
                self.out.extend_from_slice("\u{80}-\u{10ffff}".as_bytes())
            }
        }
        if low.contains(&'[') {
            self.out.push(b'[');
        }
        if low.contains(&'^') {
            self.out.push(b'^');
        }
        if low.contains(&'-') {
            self.out.push(b'-');
        }
        self.out.push(b']');
        Some(())
    }

    /// Any text at all.
    fn anything(&mut self) {
        self.out.extend_from_slice(match self.charset {
            Charset::Bytes => b"[\0-\xff]*",
            _ => ".*".as_bytes(),
        });
    }

    /// The branches in parentheses. The result is how many characters they stand for.
    fn group(&mut self, branches: &Branches, ends: (bool, bool)) -> Option<usize> {
        self.out.push(b'(');
        let mut size = 0;
        for (i, branch) in branches.iter().enumerate() {
            if i > 0 {
                self.out.push(b'|');
            }
            size += self.sequence(branch, ends)?;
        }
        self.out.push(b')');
        Some(size)
    }

    /// One branch. ENDS says whether nothing of the match comes before it, and after it.
    fn sequence(&mut self, pieces: &[Piece], ends: (bool, bool)) -> Option<usize> {
        let mut size = 0;
        for (i, piece) in pieces.iter().enumerate() {
            let ends = (ends.0 && i == 0, ends.1 && i + 1 == pieces.len());
            size += self.piece(piece, ends)?;
            if size > LARGEST {
                return None;
            }
        }
        Some(size)
    }

    fn piece(&mut self, piece: &Piece, ends: (bool, bool)) -> Option<usize> {
        let once = (piece.min, piece.max) == (1, 1);
        let ends = (ends.0 && once, ends.1 && once);
        let start = self.out.len();
        let mut size = 1;
        match &piece.atom {
            Atom::Char(set) => self.set(set)?,
            Atom::Anchor('^' | 'A', _) => self.out.extend_from_slice(b"(^)"),
            Atom::Anchor('$' | 'Z' | 'z', _) => self.out.extend_from_slice(b"($)"),
            Atom::Reset => return Some(0),
            // What these ask for besides is left to the pattern.
            Atom::Anchor(..) | Atom::Edge(..) | Atom::Seam(..) => {
                self.exact = false;
                return Some(0);
            }
            Atom::Look(look) => return self.look(look, ends),
            Atom::Ref(ids, fold) => {
                self.exact = false;
                let mut groups = self.groups.iter().filter(|(id, _)| ids.contains(id));
                match (groups.next(), groups.next(), fold) {
                    (Some(&(_, inner)), None, Fold::None) if free(inner) => {
                        size = self.group(inner, (false, false))?
                    }
                    _ => {
                        self.anything();
                        return Some(1);
                    }
                }
            }
            Atom::Group(branches, _) => size = self.group(branches, ends)?,
            Atom::Atomic(branches) => {
                self.exact = false;
                size = self.group(branches, ends)?
            }
            Atom::Invalid(_)
            | Atom::Byte
            | Atom::Newline(_)
            | Atom::Cluster(_)
            | Atom::Cond(..)
            | Atom::Call(_)
            | Atom::Verb(_) => return None,
        }
        if once {
            return Some(size);
        }
        let most = if piece.max == usize::MAX {
            None
        } else if piece.max <= LARGEST {
            Some(piece.max)
        } else {
            self.exact = false;
            None
        };
        let count = most.unwrap_or(piece.min).max(1);
        size = size.checked_mul(count).filter(|&n| n <= LARGEST)?;
        // Loops in a loop can take the pattern more steps than it is allowed.
        if most.is_none() && self.out[start..].iter().any(|b| b"*+{".contains(b)) {
            self.exact = false;
        }
        match (piece.min, most) {
            (0, None) => self.out.push(b'*'),
            (1, None) => self.out.push(b'+'),
            (0, Some(1)) => self.out.push(b'?'),
            (min, None) => self.out.extend(format!("{{{min},}}").bytes()),
            (min, Some(max)) => self.out.extend(format!("{{{min},{max}}}").bytes()),
        }
        Some(size)
    }

    /// Text beside the match that has to be there is as good as text in it.
    fn look(&mut self, look: &Look, ends: (bool, bool)) -> Option<usize> {
        let beside = match look.behind {
            Some(_) => (ends.0, false),
            None => (false, ends.1),
        };
        if look.positive && (beside.0 || beside.1) {
            return self.group(&look.branches, beside);
        }
        self.exact = false;
        Some(0)
    }
}

impl Regex {
    /// The expression for a search in lines that have no LF, if there is one that
    /// says something.
    pub fn outline(&self) -> Option<Outline> {
        if self.special || self.not_empty != Empty::Nowhere {
            return None;
        }
        let mut groups = Vec::new();
        collect(&self.branches, &mut groups);
        let mut writer = Writer {
            groups,
            charset: self.charset,
            out: Vec::new(),
            exact: true,
        };
        writer.group(&self.branches, (true, true))?;
        Some(Outline {
            extended: writer.out,
            exact: writer.exact,
            charset: self.charset,
        })
    }
}
