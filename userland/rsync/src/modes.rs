//! --chmod: changes to the modes that a sender tells, as chmod(1) writes them, with D or F ahead of
//! one that is only for folders or for other files.
use bu_rsync::list;

#[derive(Clone, Debug)]
struct Change {
    /// Only for folders, or only for files.
    only: Option<bool>,
    /// 0 for a number of octal digits.
    how: u8,
    /// The classes, as `7` in the place of each, and whether they were named.
    who: u32,
    named: bool,
    bits: u32,
    /// `X`: to execute, if it is a folder or somebody can.
    search: bool,
    set_id: bool,
    sticky: bool,
    /// The class that is copied, as the place of its bits.
    from: Option<u32>,
}
#[derive(Clone, Debug, Default)]
pub struct Modes(Vec<Change>);

impl Modes {
    /// Take a list of changes behind those that are there. Gives false if it is none.
    pub fn add(&mut self, list: &[u8]) -> bool {
        let changes: Option<Vec<Change>> = list.split(|b| *b == b',').map(Change::read).collect();
        changes.is_some_and(|changes| {
            self.0.extend(changes);
            true
        })
    }
    /// Have all of these behind those of FIRST.
    pub fn behind(&mut self, first: Self) {
        self.0.splice(..0, first.0);
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// The mode that MODE becomes.
    pub fn of(&self, mode: u32) -> u32 {
        if self.0.is_empty() || mode & list::KIND == list::LINK {
            return mode;
        }
        let folder = mode & list::KIND == list::FOLDER;
        let changes = self.0.iter().filter(|change| change.only.is_none_or(|only| only == folder));
        mode & list::KIND | changes.fold(mode & 0o7777, |mode, change| change.of(mode, folder))
    }
}
impl Change {
    fn read(text: &[u8]) -> Option<Self> {
        let (only, text) = match text {
            [b'D', rest @ ..] => (Some(true), rest),
            [b'F', rest @ ..] => (Some(false), rest),
            text => (None, text),
        };
        let mut it = Self {
            only, how: 0, who: 0, named: false, bits: 0, search: false, set_id: false, sticky: false, from: None,
        };
        if text.first()?.is_ascii_digit() {
            let text = std::str::from_utf8(text).ok()?;
            it.bits = u32::from_str_radix(text, 8).ok().filter(|n| *n <= 0o7777)?;
            return Some(it);
        }
        let at = text.iter().position(|b| b"+-=".contains(b))?;
        for class in &text[..at] {
            it.who |= match class {
                b'u' => 0o700,
                b'g' => 0o070,
                b'o' => 0o007,
                b'a' => 0o777,
                _ => return None,
            };
        }
        it.named = at > 0;
        if !it.named {
            it.who = 0o777;
        }
        it.how = text[at];
        let what = &text[at + 1..];
        if let [class @ (b'u' | b'g' | b'o')] = what {
            it.from = Some(match class {
                b'u' => 6,
                b'g' => 3,
                _ => 0,
            });
            return Some(it);
        }
        for letter in what {
            match letter {
                b'r' => it.bits |= 0o444,
                b'w' => it.bits |= 0o222,
                b'x' => it.bits |= 0o111,
                b'X' => it.search = true,
                b's' => it.set_id = true,
                b't' => it.sticky = true,
                _ => return None,
            }
        }
        Some(it)
    }
    fn of(&self, mode: u32, folder: bool) -> u32 {
        if self.how == 0 {
            return self.bits;
        }
        let mut bits = self.bits;
        if self.search && (folder || mode & 0o111 != 0) {
            bits |= 0o111;
        }
        if let Some(from) = self.from {
            bits = (mode >> from & 7) * 0o111;
        }
        bits &= self.who;
        if !self.named {
            bits &= !umask();
        }
        // Without a class, only the user's ID is meant.
        let user = if !self.named || self.who & 0o700 != 0 { 0o4000 } else { 0 };
        let group = if self.named && self.who & 0o070 != 0 { 0o2000 } else { 0 };
        if self.set_id {
            bits |= user | group;
        }
        if self.sticky {
            bits |= 0o1000;
        }
        match self.how {
            b'+' => mode | bits,
            b'-' => mode & !bits,
            _ => {
                let mut cleared = self.who;
                if self.from.is_some() || self.set_id || self.sticky {
                    cleared |= user | group | if self.who & 7 != 0 { 0o1000 } else { 0 };
                }
                mode & !cleared | bits
            }
        }
    }
}

/// The umask, which can only be read by setting it. That is done once, ahead of all threads.
pub fn umask() -> u32 {
    static UMASK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *UMASK.get_or_init(|| {
        let mask = bu_sys::replace_umask(0o077);
        bu_sys::replace_umask(mask);
        mask
    })
}

#[cfg(test)]
mod tests {
    use super::Modes;

    /// What the original made of a folder of mode 7711 and a file of mode 7640, with a umask of 022.
    #[test]
    fn modes() {
        for (change, folder, file) in [
            ("u=rwx", 0o7711, 0o7740), ("=rx", 0o7555, 0o7555), ("755", 0o755, 0o755), ("u=g", 0o3111, 0o3440),
            ("g=u", 0o5771, 0o5660), ("o=g", 0o6711, 0o6644), ("-s", 0o3711, 0o3640), ("a-s", 0o1711, 0o1640),
            ("u=t", 0o3011, 0o3040), ("u=rX", 0o7511, 0o7440), ("D+X", 0o7711, 0o7640), ("a+X,F-X", 0o7711, 0o7640),
        ] {
            let mut modes = Modes::default();
            assert!(modes.add(change.as_bytes()));
            assert_eq!([modes.of(0o047711), modes.of(0o107640)], [0o040000 | folder, 0o100000 | file], "{change}");
        }
        assert!(["u=g+w", "12345", "8", "F", "u=rq"].iter().all(|bad| !Modes::default().add(bad.as_bytes())));
    }
}
