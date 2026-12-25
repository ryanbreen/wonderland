//! Where a new log goes. Each step of the way is taken from an open directory,
//! and none of them may be one that another user could change. So nobody can
//! lead a log, which root writes, to another place.
use bu_sys::{accounts::lock_whole_file, Entry};
use bu_time::{Timestamp, Zone};
use std::{
    collections::HashSet,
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
    rc::Rc,
};

/// The highest number of a log, `ZZZZZZ` with 36 digits.
pub const LAST: u64 = 36u64.pow(6) - 1;
/// The file with the number of the last log. A plus sign in front of it, which
/// the original reads too, says that the numbers have been around at `maxseq`,
/// and that none was free. Each log then takes the place of an old one.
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
    /// Put in the values. `number` is that of the log, once there is one, and the
    /// answer has where it ends.
    fn expand(&self, template: &[u8], number: Option<&str>) -> (Vec<u8>, Option<usize>) {
        let (mut out, mut end) = (Vec::new(), None);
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
                let counts = braced.is_some_and(|(name, _)| name == b"seq");
                out.extend(value.iter().filter(|b| counts || **b != b'/'));
                end = end.or(counts.then_some(out.len()));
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
        (out, end)
    }
}

/// A directory for a new log.
pub(crate) struct Home {
    pub dir: Rc<File>,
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
        let base = PathBuf::from(OsString::from_vec(names.expand(self.dir, None).0));
        let mut way = Way {
            place: self,
            steps: vec![Rc::new(root)],
            path: PathBuf::from("/"),
        };
        way.walk(&base)?;
        // Without a number in the path, there is nothing to count.
        let (mut file, number) = names.expand(self.file, Some(&path(0)));
        let id = if number.is_some() {
            let number;
            (way, file, number) = self.count(names, &way)?;
            Some(number).filter(|_| self.file == b"%{seq}")
        } else {
            way.log(&mut file, None, false)?;
            None
        };
        let id = match id {
            Some(number) => number.replace('/', "").into_bytes(),
            None => relative(&file).as_os_str().as_bytes().to_vec(),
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

    /// Take the next number, as `00/00/01`, and make the directory of its log. The
    /// file with the last number can be lost or wrong, so a number whose folder is
    /// there is passed over: what is in it can be a log. Only when no number is
    /// left does a log take the place of another, and from then on each does.
    fn count<'a>(&self, names: &Names, way: &Way<'a>) -> Result<(Way<'a>, Vec<u8>, String), String> {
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
        let sign = text.strip_prefix(b"+");
        let before = value(sign.unwrap_or(&text));
        let around = sign.is_some() && before.is_some();
        let first = before.filter(|&number| number < last).unwrap_or(0) + 1;
        let attempt = |number: u64, replace: bool| {
            let number = path(number);
            let (mut log, end) = names.expand(self.file, Some(&number));
            let mut made = way.clone();
            let done = made.log(&mut log, end, replace)?;
            Ok::<_, String>(done.then_some((made, log, number)))
        };
        let mut found = if around { None } else { attempt(first, false)? };
        if found.is_none() {
            // The sign says that every number had a log. Since then `maxseq` can be
            // higher, and a log can be gone, so look at all of them again.
            for number in self.free(names, way, first, last) {
                found = attempt(number, false)?;
                if found.is_some() {
                    break;
                }
            }
        }
        let around = found.is_none();
        let (made, log, number) = match found {
            Some(found) => found,
            None => attempt(first, true)?.ok_or("no number for an I/O log")?,
        };
        let sign = if around { "+" } else { "" };
        // With the sign it has no line break, as the original takes 7 bytes at most.
        let end = if around { "" } else { "\n" };
        let text = format!("{sign}{}{end}", number.replace('/', ""));
        // At no time is there less in the file than before.
        file.write_all(text.as_bytes()).map_err(failed)?;
        file.set_len(text.len() as u64).map_err(failed)?;
        Ok((made, log, number))
    }

    /// The numbers from `first` on, and then from 1, for which no folder is seen. This
    /// makes nothing, and reads each directory of folders once, because a system can
    /// have very many logs. One that cannot be read says nothing about its numbers.
    fn free<'n>(
        &'n self,
        names: &'n Names,
        way: &'n Way,
        first: u64,
        last: u64,
    ) -> impl Iterator<Item = u64> + 'n {
        let mut seen = (PathBuf::new(), Ok(HashSet::new()));
        (first..=last).chain(1..first).filter(move |&number| {
            let (log, end) = names.expand(self.file, Some(&path(number)));
            let folder = folder(&log, end.unwrap_or(log.len()));
            let (Some(name), Some(dir)) = (folder.file_name(), folder.parent()) else {
                return true;
            };
            let dir = way.path.join(dir);
            if seen.0 != dir {
                let names = std::fs::read_dir(&dir);
                let names = names.and_then(|all| {
                    all.map(|entry| Ok(entry?.file_name())).collect::<io::Result<_>>()
                });
                seen = (dir, names);
            }
            !seen.1.as_ref().is_ok_and(|names| names.contains(name))
        })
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
/// The folder of a number, which ends at `end` in the path of a log.
fn folder(log: &[u8], end: usize) -> &Path {
    let rest = log[end..].iter().position(|&b| b == b'/');
    relative(&log[..rest.map_or(log.len(), |rest| end + rest)])
}
/// Where the last name in a path starts.
fn behind_slash(path: &[u8]) -> usize {
    path.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1)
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

#[derive(Clone)]
struct Way<'a> {
    place: &'a Place<'a>,
    /// The root directory, and each one below it.
    steps: Vec<Rc<File>>,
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
    /// Go to the directory of a log, and make it. `number` is where the number in
    /// its path ends. If the folder of that number is there, and no old log is to
    /// make room, the answer is false, and nothing in it has changed.
    fn log(&mut self, file: &mut [u8], number: Option<usize>, replace: bool) -> Result<bool, String> {
        let random = file.iter().rev().take_while(|&&b| b == b'X').count();
        let random = Some(random).filter(|&count| count >= 6);
        // Where the name that gets the letters starts.
        let last = random.map_or(file.len(), |_| behind_slash(file));
        let mut at = 0;
        if let Some(end) = number {
            let rest = file[end..].iter().position(|&b| b == b'/');
            let end = rest.map_or(file.len(), |rest| end + rest);
            let folder = relative(&file[..end]);
            if names(relative(&file[end..])).iter().any(|name| name == "..") {
                return Err("iolog_file leaves the directory of its %{seq}".into());
            }
            // A name with letters is a new one anyway.
            if let (true, Some(name)) = (!replace && end <= last, folder.file_name()) {
                self.walk(folder.parent().unwrap_or(folder))?;
                if !self.claim(name)? {
                    return Ok(false);
                }
                at = end;
            }
        }
        self.walk(relative(&file[at..last]))?;
        if let Some(random) = random {
            self.fresh(file, file.len() - random)?;
        }
        Ok(true)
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
        self.steps.push(Rc::new(dir));
        self.path.push(name);
        Ok(())
    }
    fn make(&mut self, name: &OsStr) -> Result<(), String> {
        match self.claim(name)? {
            true => Ok(()),
            // Another sudo can have been first.
            false => self.enter(name),
        }
    }
    /// Make a directory, and go there. The answer is false if there is something of
    /// this name, whatever it is.
    fn claim(&mut self, name: &OsStr) -> Result<bool, String> {
        let entry = Entry {
            parent: Some(self.end()),
            name: Path::new(name),
        };
        let failed = |e: io::Error| self.failed(name, "mkdir", &e);
        match entry.create_directory(0o700) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
            done => done.map_err(failed)?,
        }
        let dir = entry.open_directory().map_err(failed)?;
        let (uid, gid) = self.place.owner;
        fchown(&dir, Some(uid), Some(gid)).map_err(failed)?;
        let mode = Permissions::from_mode(self.place.dir_mode());
        dir.set_permissions(mode).map_err(failed)?;
        self.enter(name).map(|()| true)
    }
    /// Make a directory of a new name, for which each X behind `start` becomes
    /// a letter or a digit.
    fn fresh(&mut self, file: &mut [u8], start: usize) -> Result<(), String> {
        const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        let slash = behind_slash(file);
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
            if self.claim(name)? {
                return Ok(());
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
        // The number 2 is free here, and after it none is.
        assert_eq!([(); 3].map(|()| id("%{seq}", 3)), ["000002", "000003", "000001"]);
        // The number is lost, and the logs are still there.
        std::fs::write(io.join("seq"), "b-d").unwrap();
        assert_eq!(id("%{seq}", 9), "000004");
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
    fn a_log_never_takes_the_place_of_another() {
        let root = std::env::temp_dir().join(format!("bu-iolog-seq-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();
        let io = root.join("al/io");
        let seq = io.join("seq");
        let id = |file, last| String::from_utf8(at(&root, file, last).unwrap()).unwrap();
        // Each second log finds the first one there, and no number.
        for (file, ids) in [
            ("%{seq}/%Y/%m/%d", ["00/00/01/1970/01/01", "00/00/02/1970/01/01"]),
            ("%{user}/%{seq}", ["al/00/00/01", "al/00/00/02"]),
            ("%{user}-%{seq}.%{command}/x", ["al-00/00/01.sh/x", "al-00/00/02.sh/x"]),
            ("a/%{seq}/b/%{seq}", ["a/00/00/01/b/00/00/01", "a/00/00/02/b/00/00/02"]),
        ] {
            for expected in ids {
                assert_eq!(id(file, 99), expected);
                std::fs::remove_file(&seq).unwrap();
            }
        }
        // The folder of a user can be a link to another place, and so can a log.
        std::fs::create_dir(root.join("far")).unwrap();
        std::fs::set_permissions(root.join("far"), Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(root.join("far"), io.join("sh")).unwrap();
        for expected in ["sh/00/00/01", "sh/00/00/02"] {
            assert_eq!(id("%{command}/%{seq}", 99), expected);
            std::fs::remove_file(&seq).unwrap();
        }
        assert!(root.join("far/00/00/02/log").exists());
        std::os::unix::fs::symlink("nowhere", root.join("far/00/00/03")).unwrap();
        std::fs::write(root.join("far/00/00/04"), "").unwrap();
        assert_eq!(id("%{command}/%{seq}", 99), "sh/00/00/05");
        // After the lost number come others that have a log.
        std::fs::remove_dir_all(root.join("far/00/00/01")).unwrap();
        std::fs::remove_file(&seq).unwrap();
        assert_eq!(id("%{command}/%{seq}", 6), "sh/00/00/01");
        assert_eq!(id("%{command}/%{seq}", 6), "sh/00/00/06");
        assert_eq!(std::fs::read(&seq).unwrap(), b"000006\n");
        // From here on they have been around.
        std::fs::remove_dir_all(root.join("far")).unwrap();
        std::fs::create_dir(root.join("far")).unwrap();
        std::fs::set_permissions(root.join("far"), Permissions::from_mode(0o755)).unwrap();
        std::fs::write(&seq, "+000001").unwrap();
        let some = [2, 3, 1, 2, 3, 1].map(|number| format!("sh/00/00/0{number}"));
        assert_eq!([(); 6].map(|()| id("%{command}/%{seq}", 3)), some);
        assert_eq!(std::fs::read(&seq).unwrap(), b"+000001");
        // With a higher end, the numbers behind the old one come first.
        let more = [4, 5, 1].map(|number| format!("sh/00/00/0{number}"));
        assert_eq!([(); 3].map(|()| id("%{command}/%{seq}", 5)), more);
        // So does one between others, though the last number has a log.
        std::fs::remove_dir_all(root.join("far/00/00/04")).unwrap();
        std::fs::write(&seq, "+000001").unwrap();
        assert_eq!([(); 3].map(|()| id("%{command}/%{seq}", 5)), [&more[0], &more[1], &more[2]].map(Clone::clone));
        std::fs::remove_dir_all(root.join("far/00/00/04")).unwrap();
        std::fs::remove_dir_all(root.join("far/00/00/05")).unwrap();
        // The end of the numbers alone is no reason to replace a log.
        std::fs::remove_dir_all(root.join("far/00/00/02")).unwrap();
        std::fs::write(&seq, "000003\n").unwrap();
        assert_eq!(id("%{command}/%{seq}", 3), some[0]);
        assert_eq!(std::fs::read(&seq).unwrap(), b"000002\n");
        // Without a free number, a lost one starts at 1, and goes on from there.
        std::fs::remove_file(&seq).unwrap();
        assert_eq!([(); 3].map(|()| id("%{command}/%{seq}", 3)), [&some[2], &some[0], &some[1]].map(Clone::clone));
        // As after a sudo that does not know the sign.
        std::fs::write(&seq, "000001\n").unwrap();
        assert_eq!([(); 2].map(|()| id("%{command}/%{seq}", 3)), [&some[0], &some[1]].map(Clone::clone));
        // These paths do not depend on the number.
        assert!(at(&root, "%{seq}/../x", 9).unwrap_err().contains("%{seq}"));
        assert_eq!(id("%%{seq}", 9), "%{seq}");
        let names = [id("x/%{seq}-XXXXXX", 9), id("%{seq}/XXXXXX", 9)];
        assert!(names[0].len() == 17 && names[1].len() == 15, "{names:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn numbers_have_36_digits() {
        assert_eq!((path(1), path(LAST)), ("00/00/01".into(), "ZZ/ZZ/ZZ".into()));
        assert_eq!(value(b"00000Z\n"), Some(35));
        for bad in [&b""[..], b"000001x", b"-1", b"0 1", b"\xff"] {
            assert_eq!(value(bad), None);
        }
    }
}
