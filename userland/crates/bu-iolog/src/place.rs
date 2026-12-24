//! Where a new log goes. Each step of the way is taken from an open directory,
//! and none of them may be one that another user could change. So nobody can
//! lead a log, which root writes, to another place.
use bu_sys::{accounts::lock_whole_file, Entry};
use bu_time::{Timestamp, Zone};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::{File, Permissions},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{fchown, MetadataExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

/// The highest number of a log, `ZZZZZZ` with 36 digits.
pub const LAST: u64 = 36u64.pow(6) - 1;
/// The file with the number of the last log.
const NUMBER: &str = "seq";
/// The links that may follow each other, as many as on Linux.
const LINKS: u32 = 40;

/// What the settings of sudoers(5) say about it.
pub struct Place<'a> {
    pub dir: &'a [u8],
    /// The name below that. Both can have `%` escapes.
    pub file: &'a [u8],
    /// Who gets the files.
    pub owner: (u32, u32),
    pub mode: u32,
    /// The highest number of a log.
    pub last: u64,
}
/// What the escapes stand for.
pub struct Names<'a> {
    pub user: &'a [u8],
    pub group: &'a [u8],
    pub target: &'a [u8],
    pub target_group: &'a [u8],
    pub host: &'a [u8],
    pub command: &'a [u8],
    pub time: Timestamp,
    pub zone: &'a Zone,
}

fn text(e: &io::Error) -> String {
    bu_diag::file_error(e)
}

impl Names<'_> {
    /// Put in the values. `number` is that of the log, once there is one.
    fn expand(&self, template: &[u8], number: Option<&str>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = template;
        while let Some((&byte, tail)) = rest.split_first() {
            let braced = tail.strip_prefix(b"{").filter(|_| byte == b'%');
            let braced = braced.and_then(|name| {
                let end = name.iter().position(|&b| b == b'}')?;
                Some((&name[..end], &name[end + 1..]))
            });
            let value = braced.and_then(|(name, _)| match name {
                b"seq" => number.map(str::as_bytes),
                b"user" => Some(self.user),
                b"group" => Some(self.group),
                b"runas_user" => Some(self.target),
                b"runas_group" => Some(self.target_group),
                b"hostname" => Some(self.host),
                b"command" => Some(self.command),
                _ => None,
            });
            if let (Some(value), Some((_, after))) = (value, braced) {
                // A value is one name, or part of one. The number is a path.
                let part = |b: &u8| *b != b'/' || Some(value) == number.map(str::as_bytes);
                out.extend(value.iter().filter(|b| part(b)));
                rest = after;
                continue;
            }
            rest = tail;
            if let (b'%', Some(&letter)) = (byte, tail.first()) {
                let time = std::str::from_utf8(&[b'%', letter])
                    .ok()
                    .filter(|_| letter.is_ascii_alphabetic() || letter == b'%')
                    .and_then(|form| self.zone.format(self.time, form).ok());
                if let Some(time) = time {
                    out.extend(time.bytes());
                    rest = &tail[1..];
                    continue;
                }
            }
            out.push(byte);
        }
        out
    }
}

/// A directory for a new log.
pub(crate) struct Home {
    pub dir: File,
    /// The ID for records, which sudoreplay(8) takes.
    pub id: Vec<u8>,
}

impl Place<'_> {
    pub(crate) fn make(&self, names: &Names) -> Result<Home, String> {
        let root = Entry {
            parent: None,
            name: Path::new("/"),
        };
        let root = root.open_directory().map_err(|e| format!("/: {}", text(&e)))?;
        let base = PathBuf::from(OsString::from_vec(names.expand(self.dir, None)));
        let mut way = Way {
            place: self,
            steps: vec![root],
            path: PathBuf::from("/"),
        };
        way.walk(&base)?;
        let numbered = self.file.windows(6).any(|part| part == b"%{seq}");
        let number = numbered.then(|| self.number(&way)).transpose()?;
        let mut file = names.expand(self.file, number.as_deref());
        let random = file.iter().rev().take_while(|&&b| b == b'X').count();
        if random < 6 {
            way.walk(relative(&file))?;
        } else {
            let start = file.len() - random;
            if let Some(slash) = file.iter().rposition(|&b| b == b'/') {
                way.walk(relative(&file[..slash]))?;
            }
            way.fresh(&mut file, start)?;
        }
        let id = match number {
            Some(number) if self.file == b"%{seq}" => number.replace('/', "").into_bytes(),
            _ => relative(&file).as_os_str().as_bytes().to_vec(),
        };
        let dir = way.steps.pop().ok_or("no directory")?;
        Ok(Home { dir, id })
    }

    /// The bits for a new directory. It is searchable where it is readable, and
    /// only its owner can change it: root follows it later.
    fn dir_mode(&self) -> u32 {
        let mode = self.mode & 0o666 | 0o600;
        (mode | (mode & 0o444) >> 2) & !0o022
    }
    pub(crate) fn file_mode(&self) -> u32 {
        self.mode & 0o666 | 0o600
    }

    /// Take the next number, as `00/00/01`.
    fn number(&self, way: &Way) -> Result<String, String> {
        let dir = way.end();
        let entry = || Entry {
            parent: Some(dir),
            name: Path::new(NUMBER),
        };
        let failed = |e: io::Error| {
            let path = way.path.join(NUMBER);
            format!("unable to open {}: {}", path.display(), text(&e))
        };
        let last = self.last.clamp(1, LAST);
        let mut file = match entry().open_write_nofollow() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                match self.create(dir, NUMBER).map_err(failed) {
                    // Another sudo can have been first.
                    Err(_) => entry().open_write_nofollow().map_err(failed)?,
                    Ok(file) => file,
                }
            }
            file => file.map_err(failed)?,
        };
        let meta = file.metadata().map_err(failed)?;
        // Another name could be that of a file which has nothing to do with this.
        if !meta.is_file() || meta.nlink() != 1 || !self.trusts(meta.uid()) {
            return Err(failed(io::ErrorKind::PermissionDenied.into()));
        }
        // One sudo after the other. The end of this function lets the next go on,
        // and any end of a use of this file would, so all of them are open here.
        lock_whole_file(file.as_fd(), true).map_err(failed)?;
        let mut text = Vec::new();
        let read = entry().open_read_nofollow().map_err(failed)?;
        (&read).take(16).read_to_end(&mut text).map_err(failed)?;
        let next = match value(&text) {
            Some(before) if before < last => before + 1,
            Some(_) => 1,
            // Without the number, no log is lost while there is room.
            None => {
                let used = used(&way.path).map_err(|why| format!("unable to number a log: {why}"))?;
                let highest = used.range(..=last).next_back().copied().unwrap_or(0);
                let free = || (1..=last).find(|number| !used.contains(number)).unwrap_or(1);
                if highest < last { highest + 1 } else { free() }
            }
        };
        let path = path(next);
        file.set_len(0).map_err(failed)?;
        file.write_all(format!("{}\n", path.replace('/', "")).as_bytes())
            .map_err(failed)?;
        Ok(path)
    }

    /// Whether what this user has cannot be changed by others.
    fn trusts(&self, uid: u32) -> bool {
        own(uid) || uid == self.owner.0
    }
    /// A new file in that directory, which a command does not inherit.
    pub(crate) fn create(&self, dir: &File, name: &str) -> io::Result<File> {
        let entry = Entry {
            parent: Some(dir),
            name: Path::new(name),
        };
        let file = entry.create_new(0o600)?.try_clone()?;
        fchown(&file, Some(self.owner.0), Some(self.owner.1))?;
        file.set_permissions(Permissions::from_mode(self.file_mode()))?;
        Ok(file)
    }
}

/// Whether a user is root, or the one that this runs as.
fn own(uid: u32) -> bool {
    [0, bu_sys::user_ids().1].contains(&uid)
}
/// The number of a log as a path.
fn path(mut number: u64) -> String {
    let mut digits = [b'0'; 6];
    for digit in digits.iter_mut().rev() {
        *digit = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"[(number % 36) as usize];
        number /= 36;
    }
    let pair = |at: usize| String::from_utf8_lossy(&digits[at..at + 2]).into_owned();
    format!("{}/{}/{}", pair(0), pair(2), pair(4))
}
/// The numbers of the logs below a directory, whatever else is in their paths.
fn used(root: &Path) -> Result<BTreeSet<u64>, String> {
    let mut out = BTreeSet::new();
    let mut open = vec![PathBuf::new()];
    while let Some(dir) = open.pop() {
        let failed = |e| format!("{}: {}", root.join(&dir).display(), text(&e));
        let entries = match std::fs::read_dir(root.join(&dir)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            entries => entries.map_err(failed)?,
        };
        let mut log = false;
        for entry in entries {
            let entry = entry.map_err(failed)?;
            if entry.file_type().map_err(failed)?.is_dir() {
                open.push(dir.join(entry.file_name()));
            } else {
                log = true;
            }
        }
        out.extend(numbered(dir.as_os_str().as_bytes()).filter(|_| log));
    }
    Ok(out)
}
/// The last `00/00/01` in a path.
fn numbered(path: &[u8]) -> Option<u64> {
    path.windows(8).rev().find_map(|part| {
        let digits = [&part[..2], &part[3..5], &part[6..]].concat();
        let upper = digits.iter().all(|b| b.is_ascii_digit() || b.is_ascii_uppercase());
        value(&digits).filter(|_| upper && part[2] == b'/' && part[5] == b'/')
    })
}
fn value(text: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(text.strip_suffix(b"\n").unwrap_or(text)).ok()?;
    let digits = text.len() <= 6 && text.bytes().all(|b| b.is_ascii_alphanumeric());
    u64::from_str_radix(text, 36).ok().filter(|_| digits)
}
fn relative(path: &[u8]) -> &Path {
    let start = path.iter().take_while(|&&b| b == b'/').count();
    let end = path.iter().rev().take_while(|&&b| b == b'/').count();
    Path::new(OsStr::from_bytes(&path[start..path.len().saturating_sub(end).max(start)]))
}
/// The names in a path, the last one first.
fn names(path: &Path) -> Vec<OsString> {
    let name = |part| match part {
        Component::Normal(name) => Some(name.to_owned()),
        Component::ParentDir => Some("..".into()),
        _ => None,
    };
    path.components().rev().filter_map(name).collect()
}

struct Way<'a> {
    place: &'a Place<'a>,
    /// The root directory, and each one below it.
    steps: Vec<File>,
    /// Where that is, for messages.
    path: PathBuf,
}
impl Way<'_> {
    fn end(&self) -> &File {
        &self.steps[self.steps.len() - 1]
    }
    fn failed(&self, name: &OsStr, what: &str, e: &io::Error) -> String {
        format!("unable to {what} {}: {}", self.path.join(name).display(), text(e))
    }
    /// Go to a directory, and make what is not there.
    fn walk(&mut self, to: &Path) -> Result<(), String> {
        let mut rest = names(to);
        let mut links = 0;
        while let Some(name) = rest.pop() {
            if name == ".." {
                if self.steps.len() > 1 {
                    self.steps.pop();
                    self.path.pop();
                }
                continue;
            }
            let entry = Entry {
                parent: Some(self.end()),
                name: Path::new(&name),
            };
            let status = match entry.status() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    self.make(&name)?;
                    continue;
                }
                status => status.map_err(|e| self.failed(&name, "stat", &e))?,
            };
            if status.is_symlink() {
                links += 1;
                if links > LINKS {
                    let e = io::Error::from_raw_os_error(bu_sys::errno::ELOOP);
                    return Err(self.failed(&name, "open", &e));
                }
                if !own(status.st_uid) {
                    return Err(self.unsafe_at(&name));
                }
                let target = entry.read_link(4096);
                let target = target.map_err(|e| self.failed(&name, "open", &e))?;
                let target = PathBuf::from(OsString::from_vec(target));
                if target.is_absolute() {
                    self.steps.truncate(1);
                    self.path = PathBuf::from("/");
                }
                rest.extend(names(&target));
                continue;
            }
            self.enter(&name)?;
        }
        Ok(())
    }
    fn unsafe_at(&self, name: &OsStr) -> String {
        format!(
            "{} can be changed by another user",
            self.path.join(name).display()
        )
    }
    fn enter(&mut self, name: &OsStr) -> Result<(), String> {
        let entry = Entry {
            parent: Some(self.end()),
            name: Path::new(name),
        };
        let dir = entry.open_directory();
        let dir = dir.map_err(|e| self.failed(name, "open", &e))?;
        let meta = dir.metadata();
        let meta = meta.map_err(|e| self.failed(name, "stat", &e))?;
        // In a directory such as /tmp, others can only change what is theirs.
        let shared = meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0;
        if shared || !self.place.trusts(meta.uid()) {
            return Err(self.unsafe_at(name));
        }
        self.steps.push(dir);
        self.path.push(name);
        Ok(())
    }
    fn make(&mut self, name: &OsStr) -> Result<(), String> {
        let entry = Entry {
            parent: Some(self.end()),
            name: Path::new(name),
        };
        let failed = |e: io::Error| self.failed(name, "mkdir", &e);
        match entry.create_directory(0o700) {
            // Another sudo can have been first.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return self.enter(name),
            done => done.map_err(failed)?,
        }
        let dir = entry.open_directory().map_err(failed)?;
        let (uid, gid) = self.place.owner;
        fchown(&dir, Some(uid), Some(gid)).map_err(failed)?;
        let mode = Permissions::from_mode(self.place.dir_mode());
        dir.set_permissions(mode).map_err(failed)?;
        self.enter(name)
    }
    /// Make a directory of a new name, for which each X behind `start` becomes
    /// a letter or a digit.
    fn fresh(&mut self, file: &mut [u8], start: usize) -> Result<(), String> {
        const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        let slash = file.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
        for _ in 0..100 {
            let mut at = start;
            while at < file.len() {
                let mut byte = [0];
                let got = bu_sys::random_bytes(&mut byte).map_err(|e| text(&e))?;
                // The rest would make some letters more likely than others.
                if got == 1 && usize::from(byte[0]) < LETTERS.len() * 4 {
                    file[at] = LETTERS[usize::from(byte[0]) % LETTERS.len()];
                    at += 1;
                }
            }
            let name = OsStr::from_bytes(&file[slash..]);
            let entry = Entry {
                parent: Some(self.end()),
                name: Path::new(name),
            };
            if entry.status().is_err() {
                return self.make(name);
            }
        }
        Err("no free name for an I/O log".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(root: &Path, file: &str, last: u64) -> Result<Vec<u8>, String> {
        let dir = root.join("%{user}/io").into_os_string().into_vec();
        let (uid, gid) = (bu_sys::user_ids().1, bu_sys::real_gid());
        let place = Place {
            dir: &dir,
            file: file.as_bytes(),
            owner: (uid, gid),
            mode: 0o666,
            last,
        };
        let names = Names {
            user: b"al",
            group: b"staff",
            target: b"root",
            target_group: b"wheel",
            host: b"box",
            command: b"sh",
            time: Timestamp::new(0, 0).unwrap(),
            zone: &Zone::utc(),
        };
        let home = place.make(&names)?;
        let _ = place.create(&home.dir, "log");
        Ok(home.id)
    }

    #[test]
    fn names_numbers_and_places_of_others() {
        let root = std::env::temp_dir().join(format!("bu-iolog-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();
        let id = |file, last| String::from_utf8(at(&root, file, last).unwrap()).unwrap();
        let io = root.join("al/io");
        assert_eq!(id("%{seq}", 3), "000001");
        assert_eq!(id("a/%{seq}/%{nosuch}%%-%Y", 3), "a/00/00/02/%{nosuch}%-1970");
        assert_eq!(id("%{seq}", 3), "000003");
        assert_eq!(id("%{seq}", 3), "000001");
        std::fs::write(io.join("seq"), "b-d").unwrap();
        // Each log counts, whatever its place. With no number above them left, a
        // free one is next.
        assert_eq!(id("%{seq}", 9), "000004");
        std::fs::remove_dir_all(io.join("00/00/03")).unwrap();
        std::fs::remove_file(io.join("seq")).unwrap();
        assert_eq!(id("b-%{seq}.log", 4), "b-00/00/03.log");
        std::fs::remove_file(io.join("seq")).unwrap();
        std::fs::write(root.join("mine"), "text").unwrap();
        std::fs::hard_link(root.join("mine"), io.join("seq")).unwrap();
        assert!(at(&root, "%{seq}", 9).unwrap_err().ends_with("seq: Permission denied"));
        assert_eq!(std::fs::read(root.join("mine")).unwrap(), b"text");
        std::fs::remove_file(io.join("seq")).unwrap();
        assert_eq!(id("%{seq}", 9), "000005");
        assert_eq!(id("//%{command}//%{runas_user}-%{runas_group}/", 3), "sh//root-wheel");
        let names = [id("x/XXXXXX", 3), id("x/XXXXXX", 3)];
        assert!(names[0] != names[1] && names.iter().all(|name| name.len() == 8));
        assert!(io.join(&names[1]).is_dir());
        let mode = |path: &Path| std::fs::metadata(path).unwrap().mode() & 0o7777;
        assert_eq!((mode(&io), mode(&io.join("seq"))), (0o755, 0o666));
        // Somebody else could turn a log to another place here.
        std::fs::set_permissions(&io, Permissions::from_mode(0o777)).unwrap();
        assert!(at(&root, "%{seq}", 3).unwrap_err().ends_with("io can be changed by another user"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn numbers_have_36_digits() {
        assert_eq!(numbered(b"al/26/12/24/00/0A/01"), Some(10 * 36 * 36 + 1));
        assert_eq!((numbered(b"00/00/0a"), numbered(b"000/00/01"), numbered(b"0/00/01")), (None, Some(1), None));
        assert_eq!((path(1), path(LAST)), ("00/00/01".into(), "ZZ/ZZ/ZZ".into()));
        assert_eq!(value(b"00000Z\n"), Some(35));
        for bad in [&b""[..], b"000001x", b"-1", b"0 1", b"\xff"] {
            assert_eq!(value(bad), None);
        }
    }
}
