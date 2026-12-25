use bu_sys::Entry;
use std::{ffi::OsStr, fs::File, io, os::unix::ffi::OsStrExt, path::Path};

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

/// A directory that a command has made and is not done with, by its name in the open
/// directory above. What somebody puts in the place of a folder on the way does not lead the
/// next step to another directory.
pub struct Fresh<'a> {
    above: Option<File>,
    name: &'a Path,
}
impl<'a> Fresh<'a> {
    /// The umask counts.
    pub fn make(path: &'a Path, mode: u32) -> io::Result<Self> {
        let bytes = path.as_os_str().as_bytes();
        let end = bytes.iter().rposition(|&b| b != b'/').map(|at| at + 1);
        let start = bytes[..end.unwrap_or(0)].iter().rposition(|&b| b == b'/');
        let (start, end) = (start.map_or(0, |at| at + 1), end.unwrap_or(bytes.len()));
        let part = |bytes| Path::new(OsStr::from_bytes(bytes));
        let above = (start > 0).then(|| {
            let (parent, name) = (None, part(&bytes[..start]));
            Entry { parent, name }.pin_directory()
        });
        let made = Self {
            above: above.transpose()?,
            name: part(&bytes[start..end]),
        };
        made.entry().create_directory(mode)?;
        Ok(made)
    }
    pub fn entry(&self) -> Entry<'_> {
        Entry {
            parent: self.above.as_ref(),
            name: self.name,
        }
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

#[test]
fn the_second_step_stays_with_the_directory_that_was_made() -> io::Result<()> {
    use std::fs;
    let root = std::env::temp_dir().join(format!("chown-fresh-{}", std::process::id()));
    fs::create_dir(&root)?;
    let result = (|| {
        for name in ["a", "out", "out/x"] {
            fs::create_dir(root.join(name))?;
        }
        let path = root.join("a/x//");
        let made = Fresh::make(&path, 0o700)?;
        fs::rename(root.join("a"), root.join("moved"))?;
        std::os::unix::fs::symlink("out", root.join("a"))?;
        let found = bu_sys::Found::open(made.entry(), false)?;
        found.set_mode(0o711)?;
        let mode = |name| {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(root.join(name)).map(|m| m.mode() & 0o777)
        };
        assert_eq!(mode("moved/x")?, 0o711);
        assert_ne!(mode("out/x")?, 0o711);
        for name in ["/", "//"] {
            let error = Fresh::make(Path::new(name), 0o700).err().unwrap();
            assert!(error.kind() != io::ErrorKind::NotFound, "{name}: {error}");
        }
        Ok(())
    })();
    fs::remove_dir_all(&root)?;
    result
}
