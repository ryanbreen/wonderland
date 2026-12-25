use std::{io, path::Path};

/// The mode that `text` makes of `current`.
pub fn mode(text: &str, current: u32, directory: bool, mask: u32) -> Option<u32> {
    change(text, current, directory, mask).map(|(mode, _)| mode)
}

/// The mode that `text` makes of `current`, and the bits that the text decides. Each
/// operation starts from the result of the one before.
fn change(text: &str, mut current: u32, directory: bool, mask: u32) -> Option<(u32, u32)> {
    let mut named = 0;
    let digits = text.strip_prefix(['+', '-', '=']).unwrap_or(text);
    if digits.starts_with(|c: char| c.is_ascii_digit()) {
        let bits = u32::from_str_radix(digits, 8)
            .ok()
            .filter(|n| *n <= 0o7777)?;
        return Some(match text.as_bytes()[0] {
            b'+' => (current | bits, bits),
            b'-' => (current & !bits, bits),
            b'=' => (bits, 0o7777),
            _ if directory && digits.len() < 5 => (bits | (current & 0o6000), bits | 0o1777),
            _ => (bits, 0o7777),
        });
    }
    for clause in text.split(',') {
        let mut rest = clause;
        let mut who = 0;
        while let Some(c) = rest.as_bytes().first() {
            who |= match c {
                b'u' => 0o4700,
                b'g' => 0o2070,
                b'o' => 0o1007,
                b'a' => 0o7777,
                _ => break,
            };
            rest = &rest[1..];
        }
        if rest.is_empty() {
            return None;
        }
        while !rest.is_empty() {
            let op = rest.as_bytes()[0];
            if !matches!(op, b'+' | b'-' | b'=') {
                return None;
            }
            rest = &rest[1..];
            let end = rest.find(['+', '-', '=']).unwrap_or(rest.len());
            let perms = &rest[..end];
            rest = &rest[end..];
            let mut bits = 0;
            for c in perms.bytes() {
                bits |= match c {
                    b'r' => 0o444,
                    b'w' => 0o222,
                    b'x' => 0o111,
                    b's' => 0o6000,
                    b't' => 0o1000,
                    b'X' => {
                        if directory || current & 0o111 != 0 {
                            0o111
                        } else {
                            0
                        }
                    }
                    b'u' | b'g' | b'o' if perms.len() == 1 => {
                        let shift = match c {
                            b'u' => 6,
                            b'g' => 3,
                            _ => 0,
                        };
                        ((current >> shift) & 7) * 0o111
                    }
                    _ => return None,
                };
            }
            let mut affected = if who == 0 { 0o7777 } else { who };
            if directory && !perms.contains('s') {
                affected &= !0o6000
            }
            bits &= affected;
            if who == 0 {
                bits &= !mask
            }
            named |= if op == b'=' { affected } else { bits };
            current = match op {
                b'+' => current | bits,
                b'-' => current & !bits,
                _ => (current & !affected) | bits,
            };
        }
    }
    Some((current, named))
}

/// What to name, and why, when `path` on the way to a directory could not be made. LAST is
/// whether it is the end of the way.
pub fn unmade(path: &Path, last: bool, e: io::Error) -> (&Path, io::Error) {
    let above = path.parent().filter(|above| !above.as_os_str().is_empty());
    match (e.kind(), above) {
        (io::ErrorKind::AlreadyExists, _) if !last && path.exists() => {
            (path, io::ErrorKind::NotADirectory.into())
        }
        // The directory above is there, but cannot be entered.
        (io::ErrorKind::PermissionDenied, Some(above)) if above.join(".").metadata().is_err() => {
            (above, e)
        }
        _ => (path, e),
    }
}

/// What `text` asks of a directory that a command makes.
#[derive(Clone, Copy)]
pub struct Made {
    /// The mode asked for.
    mode: u32,
    /// The bits of it that the text decides.
    named: u32,
}
impl Made {
    /// `current` is the mode that symbolic operations start from.
    pub fn new(text: &str, current: u32, mask: u32) -> Option<Self> {
        change(text, current, true, mask).map(|(mode, named)| Self { mode, named })
    }
    /// A mode without a text.
    pub fn plain(mode: u32) -> Self {
        Self { mode, named: 0o777 }
    }
    /// Whether the text needs a second step, for a bit that mkdir(2) does not take.
    fn special(self) -> bool {
        (self.mode | self.named & 0o6000) & 0o7000 != 0
    }
    /// The mode to make the directory with. Before a second step, nobody else may
    /// write to it.
    pub fn first(self) -> u32 {
        self.mode & if self.special() { 0o755 } else { 0o777 }
    }
    /// The mode to give a directory that was there before and has `now`.
    pub fn again(self, now: u32) -> u32 {
        now & !self.named | self.mode & self.named
    }
    /// The asked mode, and the special bits of `made` that the text does not name, such
    /// as a set-group-ID bit from the parent.
    pub fn full(self, made: u32) -> u32 {
        self.mode | made & 0o6000 & !self.named
    }
    /// The mode to give a directory that was made with `first` and has `made`. The
    /// reference sets every bit when one that the text names is missing, other than a
    /// sticky bit alone: after `+t` it leaves the group and the others without `w`.
    pub fn rest(self, made: u32) -> Option<u32> {
        match (made ^ self.mode) & self.named & 0o7777 {
            0 => None,
            0o1000 => Some(self.again(made)),
            _ => Some(self.full(made)),
        }
    }
}
