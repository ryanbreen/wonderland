//! What a file has to be, besides its name.
use bu_ignore::walk::{Found, Kind};
use bu_sys::Entry;
use std::{
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

const FILE: u8 = 1;
const FOLDER: u8 = 2;
const LINK: u8 = 4;
const SOCKET: u8 = 8;
const PIPE: u8 = 16;
const BLOCK: u8 = 32;
const CHARACTER: u8 = 64;

/// What the options -t say.
#[derive(Debug, Default, Clone, Copy)]
pub struct Kinds {
    any: u8,
    runs: bool,
    empty: bool,
}

impl Kinds {
    pub fn add(&mut self, name: &str) -> bool {
        self.any |= match name {
            "f" | "file" => FILE,
            "d" | "dir" | "directory" => FOLDER,
            "l" | "symlink" => LINK,
            "s" | "socket" => SOCKET,
            "p" | "pipe" => PIPE,
            "b" | "block-device" => BLOCK,
            "c" | "char-device" => CHARACTER,
            "x" | "executable" => {
                self.runs = true;
                FILE
            }
            "e" | "empty" => {
                self.empty = true;
                0
            }
            _ => return false,
        };
        true
    }
    fn all(self) -> u8 {
        match self.empty && self.any & (FILE | FOLDER) == 0 {
            true => self.any | FILE | FOLDER,
            false => self.any,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Least(u64),
    Most(u64),
    Is(u64),
}

impl Size {
    pub fn read(text: &str) -> Option<Self> {
        let (kind, rest): (fn(u64) -> Self, _) = match text.as_bytes().first()? {
            b'+' => (Self::Least, &text[1..]),
            b'-' => (Self::Most, &text[1..]),
            _ => (Self::Is, text),
        };
        let end = rest.bytes().take_while(u8::is_ascii_digit).count();
        let number: u64 = rest[..end].parse().ok()?;
        let unit = rest[end..].to_ascii_lowercase();
        let unit = match unit.strip_suffix('b') {
            Some("") => return Some(kind(number)),
            Some(unit) => unit,
            None => &unit,
        };
        let (letter, step) = match unit.strip_suffix('i') {
            Some(letter) => (letter, 1024u64),
            None => (unit, 1000),
        };
        let power = ["k", "m", "g", "t"].iter().position(|&known| known == letter)?;
        Some(kind(number.saturating_mul(step.pow(power as u32 + 1))))
    }
    fn takes(self, size: u64) -> bool {
        match self {
            Self::Least(least) => size >= least,
            Self::Most(most) => size <= most,
            Self::Is(same) => size == same,
        }
    }
}

/// An ID, and whether it is the only one that is not wanted.
type Id = Option<(u32, bool)>;

#[derive(Debug, Default, Clone, Copy)]
pub struct Owner {
    user: Id,
    group: Id,
}

impl Owner {
    pub fn read(text: &str) -> Result<Self, String> {
        let one = |text: &str, find: fn(&[u8]) -> Option<u32>, what| {
            let (name, not) = match text.strip_prefix('!') {
                Some(name) => (name, true),
                None => (text, false),
            };
            if name.is_empty() && !not {
                return Ok(None);
            }
            let id = name.parse().ok().or_else(|| find(name.as_bytes()));
            id.map(|id| Some((id, not))).ok_or_else(|| format!("there is no {what} '{name}'"))
        };
        let (user, group) = text.split_once(':').unwrap_or((text, ""));
        if group.contains(':') {
            return Err("it has more than one colon".into());
        }
        Ok(Self {
            user: one(user, bu_sys::acl::user_id, "user")?,
            group: one(group, bu_sys::acl::group_id, "group")?,
        })
    }
    fn is_any(self) -> bool {
        self.user.is_none() && self.group.is_none()
    }
    fn takes(self, uid: u32, gid: u32) -> bool {
        let one = |wanted: Id, id| wanted.is_none_or(|(wanted, not)| (wanted == id) != not);
        one(self.user, uid) && one(self.group, gid)
    }
}

/// What the system tells of a file.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    pub mode: u32,
    pub links: u64,
    size: u64,
    uid: u32,
    gid: u32,
    time: (i64, u32),
}

impl Facts {
    /// About FOUND itself, or about what a link that the walk followed leads to.
    pub fn of(found: &Found) -> Option<Self> {
        if found.link {
            return Self::beyond(found);
        }
        let entry = Entry {
            parent: found.dir,
            name: Path::new(found.name()),
        };
        let status = entry.status().ok()?;
        Some(Self {
            mode: status.st_mode,
            links: status.st_nlink,
            size: status.st_size as u64,
            uid: status.st_uid,
            gid: status.st_gid,
            time: (status.st_mtime, status.st_mtime_nsec as u32),
        })
    }
    fn beyond(found: &Found) -> Option<Self> {
        let data = std::fs::metadata(OsStr::from_bytes(found.path)).ok()?;
        Some(Self {
            mode: data.mode(),
            links: data.nlink(),
            size: data.size(),
            uid: data.uid(),
            gid: data.gid(),
            time: (data.mtime(), data.mtime_nsec() as u32),
        })
    }
}

pub struct Filter<'a> {
    pub kinds: Kinds,
    pub sizes: &'a [Size],
    pub after: Option<(i64, u32)>,
    pub before: Option<(i64, u32)>,
    pub owner: Owner,
}

impl Filter<'_> {
    /// Whether FOUND has one of the wanted kinds. FACTS keeps what had to be asked for.
    pub fn kind(&self, found: &Found, facts: &mut Option<Facts>) -> bool {
        let all = self.kinds.all();
        if all == 0 {
            return true;
        }
        let kind = match found.kind {
            Kind::File => FILE,
            Kind::Folder => FOLDER,
            Kind::Link => LINK,
            Kind::Other => {
                *facts = Facts::of(found);
                match facts.map_or(0, |facts| facts.mode & 0o170000) {
                    0o140000 => SOCKET,
                    0o010000 => PIPE,
                    0o060000 => BLOCK,
                    0o020000 => CHARACTER,
                    _ => 0,
                }
            }
        };
        all & kind != 0
    }

    /// Whether it is all else that is wanted.
    pub fn rest(&self, found: &Found, facts: &mut Option<Facts>) -> bool {
        if self.kinds.runs && bu_sys::check_access(found.path, 1).is_err() {
            return false;
        }
        let timed = self.after.is_some() || self.before.is_some();
        if timed || !self.owner.is_any() || self.kinds.empty && found.kind == Kind::File {
            let Some(facts) = facts.or_else(|| Facts::of(found)) else {
                return false;
            };
            if !self.owner.takes(facts.uid, facts.gid)
                || self.after.is_some_and(|after| facts.time <= after)
                || self.before.is_some_and(|before| facts.time >= before)
                || self.kinds.empty && found.kind == Kind::File && facts.size > 0
            {
                return false;
            }
        }
        if self.kinds.empty && found.kind != Kind::File {
            let path = Path::new(OsStr::from_bytes(found.path));
            let empty = || std::fs::read_dir(path).is_ok_and(|mut all| all.next().is_none());
            if found.kind != Kind::Folder || !empty() {
                return false;
            }
        }
        if !self.sizes.is_empty() {
            let facts = match found.kind {
                Kind::File => facts.or_else(|| Facts::of(found)),
                Kind::Link => Facts::beyond(found),
                _ => None,
            };
            let file = facts.filter(|facts| facts.mode & 0o170000 == 0o100000);
            let Some(size) = file.map(|facts| facts.size) else {
                return false;
            };
            return self.sizes.iter().all(|wanted| wanted.takes(size));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read() {
        for (text, want) in [
            ("+1k", Some(Size::Least(1000))),
            ("-2Ki", Some(Size::Most(2048))),
            ("3MB", Some(Size::Is(3_000_000))),
            ("4GiB", Some(Size::Is(4 << 30))),
            ("5b", Some(Size::Is(5))),
            ("5", None),
            ("1.5k", None),
            ("+", None),
            ("k", None),
            ("1x", None),
            ("1ib", None),
        ] {
            assert_eq!(Size::read(text), want, "{text}");
        }
    }

    #[test]
    fn owners_are_read() {
        let takes = |text: &str, uid, gid| Owner::read(text).unwrap().takes(uid, gid);
        assert!(takes("", 5, 6) && takes(":", 5, 6));
        assert!(takes("5", 5, 6) && !takes("4", 5, 6) && takes("!4", 5, 6));
        assert!(takes("5:6", 5, 6) && !takes("5:!6", 5, 6) && takes(":6", 5, 6));
        assert!(Owner::read("1:2:3").is_err() && Owner::read("no such name").is_err());
    }
}
