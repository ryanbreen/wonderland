//! Paths that the user of this run gave. A symbolic link on such a path is followed only if root or this user
//! made it, so that nobody else can lead the run to another place. --insecure-links turns that off.
//! In a daemon's module all of them stay behind its `wall`.
use crate::{
    attrs::Look,
    place::{temporary_name, RANDOM},
    tree::path,
    wall,
};
use bu_rsync::list::{FILE, FOLDER, LINK, PIPE};
use bu_sys::{
    shell::{fork, wait, Fork},
    signal::{self, Sigaction},
    Entry,
};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        OnceLock,
    },
};

/// Set from the options before the first path is opened.
pub static INSECURE: AtomicBool = AtomicBool::new(false);
/// The folder of --confine-root, set at the same time.
pub static ROOT: OnceLock<Vec<u8>> = OnceLock::new();
/// The largest file with rules in a folder.
pub const MOST: u64 = 1 << 22;
/// So many links can be on a path.
const LINKS: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Want {
    Folder,
    /// A file to read.
    File,
    /// The same, but its name comes from the tree, so that --confine-root holds for it. Who made the links on the way
    /// does not matter then, as for all that is copied.
    Inner,
    /// A file with rules that the tree names. With --confine-root it is a regular one and no larger than `MOST`.
    Rules,
    /// A file to write behind its end. It is made if there is none.
    Log,
}

fn refused() -> io::Error {
    crate::say::direct(
        b"refusing to follow a symlink owned by an untrusted user; use --insecure-links locally or \"insecure links = yes\" in a daemon module ONLY if every path component is trusted\n",
    );
    io::Error::from_raw_os_error(too_many())
}
/// What a system says of a folder in the place of a file, of something else that is no file, and of one too large.
const IS_FOLDER: i32 = bu_sys::errno::EISDIR;
const NO_FILE: i32 = 22;
const TOO_LARGE: i32 = 27;
/// The system's number for too many links.
fn too_many() -> i32 {
    bu_sys::errno::ELOOP
}
fn plain(name: &[u8], want: Want) -> io::Result<File> {
    match want {
        Want::Folder => folder(&Entry { parent: None, name: path(name) }, true),
        Want::File | Want::Inner | Want::Rules => File::open(path(name)),
        Want::Log => File::options().append(true).create(true).open(path(name)),
    }
}
/// One that cannot be read can still lead further.
pub fn folder(entry: &Entry<'_>, follow: bool) -> io::Result<File> {
    entry.open_read(follow, true).or_else(|e| match e.kind() {
        ErrorKind::PermissionDenied if follow => entry.pin_directory(),
        ErrorKind::PermissionDenied => entry.pin_directory_nofollow(),
        _ => Err(e),
    })
}

fn top(name: &[u8]) -> io::Result<File> {
    folder(&Entry { parent: None, name: path(name) }, true)
}
/// Whether --confine-root holds here. A daemon's module has its wall.
pub fn is_confined() -> bool {
    ROOT.get().is_some_and(|root| root != b"/") && !wall::stands()
}
/// The folder of --confine-root, if it holds here.
pub fn root() -> Option<&'static [u8]> {
    ROOT.get().filter(|_| is_confined()).map(|root| &root[..])
}
/// Refuse the folder DIR if it is not that of --confine-root or below it.
pub fn within(dir: &File) -> io::Result<()> {
    root().map_or(Ok(()), |root| climb(dir, root)?.map(drop).ok_or_else(away))
}
fn away() -> io::Error {
    crate::say::direct(b"refusing a path that leads out of the folder of --confine-root\n");
    io::Error::from_raw_os_error(too_many())
}
/// The folder ROOT, if DIR is in it, and how many steps above DIR it is. The way up from an open folder is the true one,
/// whatever becomes of the links that led to it.
fn climb(dir: &File, root: &[u8]) -> io::Result<Option<(File, usize)>> {
    let look = |file: &File| file.metadata().map(Look::from);
    let wanted = top(root).and_then(|root| look(&root));
    let mut here = dir.try_clone()?;
    let mut it = look(&here)?;
    let mut steps = 0;
    while !wanted.as_ref().is_ok_and(|wanted| wanted.is_same(&it)) {
        here = folder(&Entry { parent: Some(&here), name: path(b"..") }, false)?;
        let above = look(&here)?;
        if above.is_same(&it) {
            return Ok(None);
        }
        it = above;
        steps += 1;
    }
    Ok(Some((here, steps)))
}
/// Whether IT is the folder of --confine-root.
pub fn is_root(it: &Look) -> bool {
    root().is_some_and(|root| top(root).and_then(|root| root.metadata()).is_ok_and(|root| it.is_same(&root.into())))
}
/// What is at the end of the path NAME, through links. The inner error says that this is not in the folder of
/// --confine-root.
pub fn look_inside(name: &[u8]) -> io::Result<io::Result<Look>> {
    let (here, end) = walk(name, Want::Inner)?;
    let look = end.map_or_else(|| here.metadata().map(Look::from), |(_, status)| Ok(status.into()))?;
    Ok(within(&here).map(|()| look))
}
/// The parts of a path, the last one first.
pub fn parts(name: &[u8]) -> Vec<Vec<u8>> {
    name.split(|b| *b == b'/').rev().filter(|part| !part.is_empty() && *part != b".").map(<[u8]>::to_vec).collect()
}
fn kind(status: &bu_sys::Status) -> u32 {
    Look::from(*status).kind()
}
/// Where the link ENTRY, which was OLD a moment ago, leads to, if it can be followed. LINKS counts those on a path.
/// CHECKED says that it matters who made it.
pub fn target(entry: &Entry<'_>, old: &bu_sys::Status, links: &mut usize, checked: bool) -> io::Result<Vec<u8>> {
    let trusted = |uid: u32| uid == 0 || uid == bu_sys::user_ids().1 || INSECURE.load(Relaxed);
    if checked && !trusted(old.st_uid) {
        return Err(refused());
    }
    *links += 1;
    let target = entry.read_link(1 << 16)?;
    // It has to be the same link before and after.
    let new = entry.status()?;
    let same = |a: &bu_sys::Status| (a.st_dev, a.st_ino, a.st_uid, a.st_ctime, a.st_ctime_nsec);
    if *links > LINKS || same(old) != same(&new) {
        return Err(io::Error::from_raw_os_error(too_many()));
    }
    Ok(target)
}

/// Where a folder that the user named is.
pub struct Way {
    /// The last folder on the way that is there. If the way does not leave the folder that it began at, this is that
    /// one, or that of --confine-root below it: the run itself can remove what is on the way, and make it again.
    pub from: File,
    /// Its path in a daemon's module.
    pub real: Vec<u8>,
    /// The parts of the way from there on, without links.
    pub parts: Vec<Vec<u8>>,
    /// The way to FROM from the folder that it began at, if it does not leave that one.
    pub inside: Option<Vec<Vec<u8>>>,
}
/// Follow NAME from the folder START on, as far as it is there. That is done once, ahead of all that a run
/// changes, so that no link that comes with the files can lead there or away. If it has to stay in the folder ROOT, the
/// one that it gives is in there, and who goes on from that one and follows no link stays there.
pub fn far(start: &File, name: &[u8], root: Option<&[u8]>) -> io::Result<Way> {
    if wall::stands() {
        return wall::far(start, name);
    }
    let of_system = [&b"/dev/"[..], b"/proc/"].iter().any(|top| name.starts_with(top));
    if of_system {
        if let Ok(from) = plain(name, Want::Folder) {
            if let Some(root) = root {
                climb(&from, root)?.ok_or_else(away)?;
            }
            return Ok(Way { from, real: Vec::new(), parts: Vec::new(), inside: None });
        }
    }
    let same = |a: &File, b: &File| -> io::Result<bool> {
        let look = |file: &File| file.metadata().map(Look::from);
        Ok(look(a)?.is_same(&look(b)?))
    };
    let mut here = if name.starts_with(b"/") { top(b"/")? } else { start.try_clone()? };
    // The parts behind START, as long as the way is in it.
    let mut inside = same(&here, start)?.then(Vec::new);
    let mut left = parts(name);
    let mut links = 0;
    let mut missing: Vec<Vec<u8>> = Vec::new();
    while let Some(part) = left.pop() {
        if !missing.is_empty() {
            if part == b".." {
                missing.pop();
            } else {
                missing.push(part);
            }
            continue;
        }
        let entry = Entry { parent: Some(&here), name: path(&part) };
        let old = match entry.status() {
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            old => Some(old?),
        };
        match old {
            Some(old) if kind(&old) == LINK => {
                let target = target(&entry, &old, &mut links, true)?;
                if target.starts_with(b"/") {
                    here = top(b"/")?;
                    inside = same(&here, start)?.then(Vec::new);
                }
                left.extend(parts(&target));
            }
            Some(old) if kind(&old) == FOLDER => {
                here = folder(&entry, false)?;
                if part != b".." {
                    inside.iter_mut().for_each(|inside| inside.push(part.clone()));
                } else if inside.as_mut().is_some_and(|inside| inside.pop().is_none()) {
                    inside = None;
                }
                if same(&here, start)? {
                    inside = Some(Vec::new());
                }
            }
            _ => missing.push(part),
        }
    }
    if let Some(root) = root {
        let (from, steps) = climb(&here, root)?.ok_or_else(away)?;
        if let (Some(way), None) = (&mut inside, climb(start, root)?) {
            let mut parts = way.split_off(way.len().saturating_sub(steps));
            parts.append(&mut missing);
            return Ok(Way { from, real: Vec::new(), parts, inside });
        }
    }
    Ok(match inside {
        Some(mut inside) => {
            inside.append(&mut missing);
            Way { from: start.try_clone()?, real: Vec::new(), parts: inside, inside: Some(Vec::new()) }
        }
        None => Way { from: here, real: Vec::new(), parts: missing, inside: None },
    })
}

/// A file that is written under another name beside its own one, and takes this when it is whole. Until then an older
/// file of that name stays as it is, and one that is not finished goes.
pub struct Fresh {
    dir: File,
    temp: Vec<u8>,
    name: Vec<u8>,
}
impl Fresh {
    /// Make a file with this MODE beside the one that is, or is to be, NAME in DIR.
    pub fn beside(dir: File, name: Vec<u8>, mode: u32) -> io::Result<(File, Self)> {
        for _ in 0..100 {
            let mut random = [0; RANDOM];
            let _ = bu_sys::random_bytes(&mut random);
            let temp = temporary_name(&name, Some(&random));
            match (Entry { parent: Some(&dir), name: path(&temp) }).create_new(mode) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                file => return file.map(|file| (file, Self { dir, temp, name })),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }
    pub fn settle(self) -> io::Result<()> {
        self.take_name(false)
    }
    /// The same, if nothing has that name yet.
    pub fn settle_new(self) -> io::Result<()> {
        self.take_name(true)
    }
    fn take_name(mut self, new: bool) -> io::Result<()> {
        let to = Entry { parent: Some(&self.dir), name: path(&self.name) };
        let from = Entry { parent: Some(&self.dir), name: path(&self.temp) };
        if new {
            match from.rename_new(&to) {
                // Not every system, and not every kind of disk, has that. A second name for a file replaces nothing either.
                Err(e) if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) => from.publish(&to, false),
                result => result,
            }
        } else {
            from.rename(&to)
        }?;
        self.temp.clear();
        Ok(())
    }
}
impl Drop for Fresh {
    fn drop(&mut self) {
        if !self.temp.is_empty() {
            let _ = Entry { parent: Some(&self.dir), name: path(&self.temp) }.remove(false);
        }
    }
}
/// New files that take their names together at the end of a run, or go if the run does not get there.
#[derive(Default)]
pub struct Pending {
    own: Vec<Fresh>,
    /// The process that has them in the place of this one, and the way to it.
    keeper: Option<(UnixStream, i32)>,
}
impl Pending {
    pub fn new(own: Vec<Fresh>) -> Self {
        Self { own, keeper: None }
    }
    /// Leave the files to a copy of this process, which keeps the rights that this one is about to give up: the user of
    /// --copy-as may not be able to give them their names. All that this process can say to it is that they are whole.
    /// Nothing else may run in this process yet.
    pub fn keep_apart(mut self) -> io::Result<Self> {
        if self.own.is_empty() {
            return Ok(self);
        }
        let (here, mut there) = UnixStream::pair()?;
        if let Fork::Parent(pid) = fork()? {
            // They are no longer this one's to remove.
            self.own.iter_mut().for_each(|fresh| fresh.temp.clear());
            self.own.clear();
            self.keeper = Some((here, pid));
            return Ok(self);
        }
        drop(here);
        // The end of the other one, which the same signals end, is what counts here.
        for number in [signal::SIGHUP, signal::SIGINT, signal::SIGQUIT, signal::SIGTERM] {
            let _ = signal::sigaction(number, Some(&Sigaction::ignore()), None);
        }
        if there.read_exact(&mut [0; 1]).is_ok() {
            let number = self.settle().err().map_or(0, |e| e.raw_os_error().unwrap_or(5));
            let _ = there.write_all(&number.to_ne_bytes());
        } else {
            drop(self);
        }
        std::process::exit(0)
    }
    pub fn settle(mut self) -> io::Result<()> {
        if let Some((line, _)) = &mut self.keeper {
            let mut number = [0; 4];
            line.write_all(&[1])?;
            line.read_exact(&mut number)?;
            return match i32::from_ne_bytes(number) {
                0 => Ok(()),
                number => Err(io::Error::from_raw_os_error(number)),
            };
        }
        self.own.drain(..).try_for_each(Fresh::settle)
    }
}
impl Drop for Pending {
    /// Once this is over, no file of the run is left without its name.
    fn drop(&mut self) {
        if let Some((line, pid)) = self.keeper.take() {
            drop(line);
            while wait(pid, true, false).is_err_and(|e| e.kind() == ErrorKind::Interrupted) {}
        }
    }
}
/// Make the file NAME anew with this MODE, or write to what is there if that is no file.
pub fn fresh(name: &[u8], mode: u32) -> io::Result<(File, Option<Fresh>)> {
    // These are files that are open already, whatever they are. Not each of them can be cut.
    if [&b"/dev/fd/"[..], b"/dev/std", b"/proc/"].iter().any(|top| name.starts_with(top)) {
        if let Ok(file) = File::options().write(true).open(path(name)) {
            let _ = file.set_len(0);
            return Ok((file, None));
        }
    }
    let mut dir = top(if name.starts_with(b"/") { b"/" } else { b"." })?;
    let mut left = parts(name);
    let mut links = 0;
    while let Some(part) = left.pop() {
        let entry = Entry { parent: Some(&dir), name: path(&part) };
        let old = match entry.status() {
            Err(e) if e.kind() == ErrorKind::NotFound && left.is_empty() => None,
            status => Some(status?),
        };
        if let Some(old) = old.as_ref().filter(|old| kind(old) == LINK) {
            let target = target(&entry, old, &mut links, true)?;
            if target.starts_with(b"/") {
                dir = top(b"/")?;
            }
            left.extend(parts(&target));
            continue;
        }
        if !left.is_empty() {
            dir = folder(&entry, false)?;
            continue;
        }
        match old.as_ref().map(kind) {
            // A pipe is waited for.
            Some(PIPE) => return File::options().write(true).open(path(name)).map(|file| (file, None)),
            Some(old) => {
                // A file that this user may not write stays, too.
                let file = entry.open_write_nofollow()?;
                if old != FILE {
                    return Ok((file, None));
                }
            }
            None => {}
        }
        return Fresh::beside(dir, part, mode).map(|(file, fresh)| (file, Some(fresh)));
    }
    Err(io::Error::from_raw_os_error(IS_FOLDER))
}

/// Open what the user named.
pub fn open(name: &[u8], want: Want) -> io::Result<File> {
    if wall::stands() {
        return match want {
            _ if name.is_empty() => Err(ErrorKind::NotFound.into()),
            Want::Folder => wall::open_folder(name, true).map(|(file, _)| file),
            Want::File | Want::Inner | Want::Rules => wall::find(name, true, true)?.entry().open_read_nofollow(),
            Want::Log => Err(ErrorKind::PermissionDenied.into()),
        };
    }
    // Only the system puts something there, and its links to open files are no paths.
    let of_system = [&b"/dev/"[..], b"/proc/"].iter().any(|top| name.starts_with(top));
    let confined = matches!(want, Want::Inner | Want::Rules) && is_confined();
    if INSECURE.load(Relaxed) || of_system && !confined {
        return plain(name, want);
    }
    let error = |number| Err(io::Error::from_raw_os_error(number));
    let (here, end) = walk(name, want)?;
    if confined {
        within(&here)?;
    }
    let (base, status) = match end {
        Some(end) => end,
        None if want == Want::Folder => return Ok(here),
        None => return error(IS_FOLDER),
    };
    let entry = Entry { parent: Some(&here), name: path(&base) };
    match want {
        Want::Log => {
            let file = entry.open_write_nofollow()?;
            bu_sys::change_status(file.as_fd(), bu_sys::shell::O_APPEND.cast_signed(), 0)?;
            Ok(file)
        }
        // Nothing else has rules. A device could do something already when it is opened.
        Want::Rules if confined && kind(&status) != FILE => error(NO_FILE),
        // A pipe is waited for, but not one of somebody else.
        _ if kind(&status) == PIPE && !confined => File::open(path(name)),
        _ => entry.open_read_nofollow(),
    }
}
/// Follow NAME step by step, each from the folder that is open. The result is the last folder, and the name in it that
/// is no folder on the way and no link.
fn walk(name: &[u8], want: Want) -> io::Result<(File, Option<(Vec<u8>, bu_sys::Status)>)> {
    if name.is_empty() {
        return Err(ErrorKind::NotFound.into());
    }
    let inner = matches!(want, Want::Inner | Want::Rules);
    let mut end = None;
    let mut here = top(if name.starts_with(b"/") { b"/" } else { b"." })?;
    let mut left = parts(name);
    let mut links = 0;
    while let Some(part) = left.pop() {
        let entry = Entry { parent: Some(&here), name: path(&part) };
        let last = left.is_empty();
        let old = match entry.status() {
            Err(e) if e.kind() == ErrorKind::NotFound && last && want == Want::Log => {
                entry.create_new(0o666 & !crate::modes::umask())?;
                entry.status()?
            }
            status => status?,
        };
        if kind(&old) == LINK {
            let target = target(&entry, &old, &mut links, want != Want::Inner)?;
            if target.starts_with(b"/") {
                here = top(b"/")?;
            }
            left.extend(parts(&target));
            continue;
        }
        if !last || want == Want::Folder || inner && kind(&old) == FOLDER {
            here = folder(&entry, false)?;
            continue;
        }
        end = Some((part, old));
    }
    Ok((here, end))
}
/// Whether nothing on the way to NAME is refused, as far as it is there.
pub fn way(name: &[u8]) -> io::Result<()> {
    match open(name, Want::Folder) {
        Err(e) if e.raw_os_error() == Some(too_many()) => Err(e),
        _ => Ok(()),
    }
}
/// The text of the file NAME, and what that is.
pub fn read(name: &[u8], want: Want) -> io::Result<(Vec<u8>, Look)> {
    let mut text = Vec::new();
    let mut file = open(name, want)?;
    let it = Look::from(file.metadata()?);
    if want != Want::Rules || !is_confined() {
        file.read_to_end(&mut text)?;
        return Ok((text, it));
    }
    // It can be another one than a moment ago.
    if !it.is_file() {
        return Err(io::Error::from_raw_os_error(NO_FILE));
    }
    match file.take(MOST + 1).read_to_end(&mut text)? as u64 > MOST {
        true => Err(io::Error::from_raw_os_error(TOO_LARGE)),
        false => Ok((text, it)),
    }
}

/// The folder NAME, and its path in a daemon's module. If it is not CHECKED, it does not matter who made the links on
/// the way, as for a source.
pub fn at(name: &[u8], checked: bool) -> io::Result<(File, Vec<u8>)> {
    match (wall::stands(), checked) {
        (true, _) => wall::open_folder(name, checked),
        (false, true) => open(name, Want::Folder).map(|file| (file, Vec::new())),
        (false, false) => top(name).map(|file| (file, Vec::new())),
    }
}
/// What is at the end of the path NAME, through links.
pub fn look(name: &[u8]) -> io::Result<Look> {
    match wall::stands() {
        true => wall::find(name, true, false)?.entry().status().map(Look::from),
        false => std::fs::metadata(path(name)).map(Look::from),
    }
}
/// Whether there is something at the path NAME, if only a link.
pub fn is_there(name: &[u8]) -> bool {
    match wall::stands() {
        true => wall::find(name, false, false).is_ok_and(|spot| spot.entry().status().is_ok()),
        false => std::fs::symlink_metadata(path(name)).is_ok(),
    }
}
/// The path NAME without links.
pub fn real(name: &[u8]) -> io::Result<Vec<u8>> {
    if wall::stands() {
        let spot = wall::find(name, true, false)?;
        spot.entry().status()?;
        let way = spot.way();
        return Ok(if way.is_empty() { b"/".to_vec() } else { way });
    }
    std::fs::canonicalize(path(name)).map(|path| path.into_os_string().into_encoded_bytes())
}
/// The names in the folder NAME, or none.
pub fn names(name: &[u8]) -> Vec<Vec<u8>> {
    let names = at(name, false).and_then(|(dir, _)| bu_sys::directory_names(&dir)).unwrap_or_default();
    names.into_iter().map(std::ffi::OsString::into_encoded_bytes).collect()
}
/// Make the folder NAME, if it is not there.
pub fn make(name: &[u8]) -> io::Result<()> {
    let made = match wall::stands() {
        true if wall::hides_any(name) => Err(ErrorKind::PermissionDenied.into()),
        true => wall::find(name, false, true)?.entry().create_directory(0o777),
        false => std::fs::create_dir(path(name)),
    };
    made.or_else(|e| if e.kind() == ErrorKind::AlreadyExists { Ok(()) } else { Err(e) })
}

/// What comes below a folder of --confine-root stays there, whatever takes the name of that one.
#[test]
fn the_folder_that_was_looked_at_stays_open() {
    let lab = std::env::temp_dir().join(format!("rsync-held-{}", std::process::id()));
    for name in ["in/back", "out/back"] {
        std::fs::create_dir_all(lab.join(name)).unwrap();
    }
    let root = lab.join("in").into_os_string().into_encoded_bytes();
    let way = far(&File::open(&lab).unwrap(), b"in/back/new", Some(&root)).unwrap();
    assert_eq!(way.inside, Some(vec![b"in".to_vec()]));
    assert!(far(&File::open(&lab).unwrap(), b"out/back", Some(&root)).is_err());
    std::fs::rename(lab.join("in"), lab.join("old")).unwrap();
    std::os::unix::fs::symlink("out", lab.join("in")).unwrap();
    let name = way.parts.join(&b'/');
    Entry { parent: Some(&way.from), name: path(&name) }.create_directory(0o700).unwrap();
    assert!(lab.join("old/back/new").exists() && !lab.join("out/back/new").exists());
    std::fs::remove_dir_all(&lab).unwrap();
}
