//! Pass one validated component to each *at call. Replace leaves by
//! exclusive creation unless safely overwriting. Hard links refer only to
//! materialized members, and symlinks are installed after the last data write.
use super::*;
pub(crate) mod backup;
mod incremental;
mod links;
pub(crate) mod policy;
mod replace;
/// Say why a member is left out.
pub(crate) fn refused(tar: bool, name: &[u8], reason: &str) -> io::Error {
    let speaker = Speaker {
        tar,
        name: name.into(),
    };
    speaker.say(reason)
}
pub(crate) mod zip;
use std::{
    borrow::Cow,
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::{CStr, CString, OsStr},
    fs::{File, Permissions},
    os::{
        fd::AsRawFd,
        unix::fs::{fchown, MetadataExt, PermissionsExt},
    },
    rc::Rc,
};

// intro(2) gives both numbers on every host.
const ENOENT: i32 = 2;
const EEXIST: i32 = 17;

fn entry<'a>(parent: &'a File, name: &'a CStr) -> bu_sys::Entry<'a> {
    bu_sys::Entry {
        parent: Some(parent),
        name: path(name.to_bytes()),
    }
}

/// Whether two names of one file can be the same entry. They are two entries when they are
/// in two directories, or when a directory has both of them as they are spelled here. Else
/// the file system says it, in a folder of ours.
fn one_name(dir: &File, name: &CStr, other_dir: &File, other: &CStr) -> bool {
    let place = |dir: &File| dir.metadata().map(|m| (m.dev(), m.ino())).ok();
    if place(dir) != place(other_dir) {
        return false;
    }
    let mut budget = unpack::METADATA_LIMIT;
    let names = directory(dir, c".", false).and_then(|d| incremental::children(&d, &mut budget));
    let there = |name: &CStr| {
        let mut names = names.iter().flatten();
        names.any(|n| n.to_bytes() == name.to_bytes())
    };
    if name == other {
        return true;
    }
    if there(name) && there(other) {
        return false;
    }
    let mut folders = (0..).map(|n| format!(".tar-{}-{n}", std::process::id()));
    let folder = folders.find_map(|folder| {
        let folder = CString::new(folder).expect("no zeros");
        match entry(dir, &folder).create_directory(0o700) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
            made => Some(made.map(|()| folder)),
        }
    });
    let Some(Ok(folder)) = folder else {
        return true;
    };
    let one = directory(dir, &folder, false).and_then(|inner| {
        create_new(&inner, name)?;
        let one = entry(&inner, other).status().is_ok();
        unlink(&inner, name, false)?;
        Ok(one)
    });
    let _ = unlink(dir, &folder, true);
    one.unwrap_or(true)
}

fn create_new(parent: &File, leaf: &CStr) -> Result<File> {
    entry(parent, leaf).create_new(0o600)
}

fn install_link(parent: &File, leaf: &CStr, target: &[u8]) -> Result<()> {
    // macOS and FreeBSD mask symlink permissions. Restore the mask before
    // propagating any failure.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    let mask = bu_sys::replace_umask(0);
    let result = entry(parent, leaf).symlink(OsStr::from_bytes(target));
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    bu_sys::replace_umask(mask);
    result
}

fn directory(parent: &File, name: &CStr, create: bool) -> Result<File> {
    component(parent, name, create, false, |err| err)
}
/// Open a directory, and make it first on request. `unmade` gets the error of a
/// directory that cannot be made.
fn component(
    parent: &File,
    name: &CStr,
    create: bool,
    follow: bool,
    unmade: impl FnOnce(io::Error) -> io::Error,
) -> Result<File> {
    let entry = entry(parent, name);
    match entry.open_component(follow) {
        Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
            entry.create_directory(0o777).map_err(unmade)?;
            entry.open_component(follow)
        }
        result => result,
    }
}
fn unlink(parent: &File, name: &CStr, directory: bool) -> Result<()> {
    let entry = entry(parent, name);
    match entry.remove(false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e)
            if directory
                && matches!(
                    e.kind(),
                    io::ErrorKind::IsADirectory | io::ErrorKind::PermissionDenied
                ) =>
        {
            // Remove the leaf only if it is an empty directory.
            entry.remove(true)
        }
        r => r,
    }
}

/// The place -P gives a member of tar: the name as it is, apart from repeated slashes
/// and inner parent components. Removing components makes it relative. As the strip-dot
/// captures show, a dot counts as a component, so remove them before looking at any.
pub fn rooted(name: &[u8], strip: usize) -> Result<Vec<u8>> {
    let root = name.starts_with(b"/") && strip == 0;
    let mut parts: Vec<&[u8]> = vec![];
    let named = name.split(|&c| c == b'/').filter(|p| !p.is_empty());
    for part in named.skip(strip) {
        match part {
            b"." => {}
            b".." if parts.last().is_some_and(|p| *p != b"..") => drop(parts.pop()),
            b".." if root => {}
            _ => parts.push(part),
        }
    }
    let name = parts.join(&b'/');
    let name = [if root { b"/" } else { b"".as_slice() }, &name].concat();
    if name.len() > NAME_LIMIT || name.contains(&0) {
        return Err(bad("invalid extraction path"));
    }
    Ok(name)
}

/// Whether no part of a name is empty or starts with a dot. Then it leads from no root, up to
/// no directory, and has nothing to take out.
pub(crate) fn is_straight(name: &[u8]) -> bool {
    let mut last = b'/';
    name.iter()
        .all(|&b| std::mem::replace(&mut last, b) != b'/' || !matches!(b, b'/' | b'.'))
}

pub fn clean(name: &[u8], strip: usize, absolute: bool) -> Result<Vec<u8>> {
    let mut parts = vec![];
    for part in name.split(|&c| c == b'/').filter(|p| !p.is_empty()) {
        match part {
            b".." => {
                if !absolute || parts.pop().is_none() {
                    return Err(bad("member escapes extraction directory"));
                }
            }
            _ => parts.push(part),
        }
    }
    let parts: Vec<_> = parts
        .into_iter()
        .skip(strip)
        .filter(|s| *s != b".")
        .collect();
    let name = parts.join(&b'/');
    if name.len() > NAME_LIMIT || name.contains(&0) {
        return Err(bad("invalid extraction path"));
    }
    Ok(name)
}
struct Attr {
    mode: u32,
    /// Whether the file was made with this mode, and with the right owner.
    as_made: bool,
    /// The owner and the group to set.
    owner: Option<(u32, u32)>,
    /// Whether it is no error that they cannot be set, as for cpio -R without the right to it.
    lenient: bool,
    /// Those in the archive, for which the set-ID bits are.
    recorded: (u32, u32),
    time: Option<(i64, i64)>,
    /// Access control lists to set after the mode, with --acls.
    acls: Option<tar::acls::Labels>,
}
/// Collects the first of the errors that a member has, after a message about each.
struct Trouble<'a> {
    member: &'a Speaker<'a>,
    first: Option<io::Error>,
}
impl Trouble<'_> {
    fn check(&mut self, what: impl FnOnce() -> String, result: Result<()>) {
        if let Err(err) = result {
            let told = self.member.tell(&what(), &err);
            self.first.get_or_insert(told);
        }
    }
    fn end(self) -> Result<()> {
        self.first.map_or(Ok(()), Err)
    }
}

/// What a message about a member starts with.
struct Speaker<'a> {
    tar: bool,
    name: Cow<'a, [u8]>,
}
impl Speaker<'_> {
    fn say(&self, text: &str) -> io::Error {
        if self.tar {
            return replace::message(&self.name, text);
        }
        report(&[
            b"cpio: ",
            &reporting::named(&self.name),
            b": ",
            text.as_bytes(),
            b"\n",
        ])
    }
    /// Say what failed, unless that has been said.
    fn tell(&self, what: &str, err: &io::Error) -> io::Error {
        self.say(&format!("{what}: {}", bu_diag::file_error(err)))
    }
}

/// What stands for a time that stays as it is (utimensat(2), UTIME_OMIT).
const LEAVE: (i64, i64) = (0, 0x3fff_fffe);

impl Attr {
    /// Set what the file has besides its data, and name each part that cannot be set.
    fn apply_member(&self, file: &File, member: &Speaker) -> Result<()> {
        let mut trouble = Trouble {
            member,
            first: None,
        };
        let mut mode = self.mode;
        if let Some((uid, gid)) = self.owner {
            let result = fchown(file, Some(uid), Some(gid));
            if !self.lenient {
                trouble.check(|| owner_action(uid, gid), result);
            }
        }
        if mode & 0o6000 != 0 {
            // Each of these bits is for the owner or the group in the archive. The file can have
            // others, because these could not be set or were not to be.
            let now = file.metadata().map(|m| (m.is_dir(), m.uid(), m.gid()));
            mode &= match now {
                // Nobody asked for the owner of this directory, which is no program.
                Ok((true, ..)) if self.owner.is_none() => !0,
                Ok((_, uid, gid)) => {
                    let differs = |now, then, bit| if now == then { 0 } else { bit };
                    !(differs(uid, self.recorded.0, 0o4000) | differs(gid, self.recorded.1, 0o2000))
                }
                Err(_) => !0o6000,
            };
        }
        // Each program sets these two in its own order.
        for step in [member.tar, !member.tar] {
            if !step && self.as_made {
                continue;
            }
            if !step {
                let result = file.set_permissions(Permissions::from_mode(mode));
                trouble.check(|| mode_action(mode), result);
            } else if let Some(t) = self.time {
                let accessed = if member.tar { LEAVE } else { t };
                let result = bu_sys::datetime::set_fd_times(file.as_raw_fd(), accessed, t);
                trouble.check(|| "Cannot utime".into(), result);
            }
        }
        if let Some(acls) = &self.acls {
            let is_dir = file.metadata().is_ok_and(|m| m.is_dir());
            acls.restore_acls(&member.name, file, mode, is_dir);
        }
        trouble.end()
    }
    /// The same for what is not opened. A final link is not followed.
    fn apply_at(&self, dir: &File, leaf: &CStr, member: &Speaker) -> Result<()> {
        let mut trouble = Trouble {
            member,
            first: None,
        };
        if let Some((uid, gid)) = self.owner {
            let result = entry(dir, leaf).set_owner_nofollow(uid, gid);
            if !self.lenient {
                trouble.check(|| owner_action(uid, gid), result);
            }
        }
        if let Some(t) = self.time {
            let accessed = if member.tar { LEAVE } else { t };
            let result = entry(dir, leaf).set_times(accessed, t);
            trouble.check(|| "Cannot utime".into(), result);
        }
        trouble.end()
    }
}

fn owner_action(uid: u32, gid: u32) -> String {
    format!("Cannot change ownership to uid {uid}, gid {gid}")
}
fn mode_action(mode: u32) -> String {
    let letters = display::permissions(mode);
    format!(
        "Cannot change mode to {}",
        String::from_utf8_lossy(&letters)
    )
}

/// Reads the archive for a member, and notes an error there, which is not the member's.
struct Source<'a, R> {
    inner: &'a mut R,
    failed: bool,
}
impl<R> Source<'_, R> {
    fn note<T>(failed: &mut bool, result: Result<T>) -> Result<T> {
        *failed = result
            .as_ref()
            .is_err_and(|err| err.kind() != io::ErrorKind::Interrupted);
        result
    }
}
impl<R: Read> Read for Source<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        Self::note(&mut self.failed, self.inner.read(buf))
    }
}
impl<R: BufRead> BufRead for Source<'_, R> {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        Self::note(&mut self.failed, self.inner.fill_buf())
    }
    fn consume(&mut self, n: usize) {
        self.inner.consume(n)
    }
}

/// The ID that stands for no change, in chown(2). No file has it as its owner.
pub(super) const NOBODY: u32 = u32::MAX;

// GNU tar, --numeric-owner. Resolve local account names once and
// fall back to the recorded number if the name isn't known here.
#[derive(Default)]
pub(super) struct Accounts {
    /// Every name of the system's file, once it has been read as a whole.
    #[cfg(any(test, not(target_os = "macos")))]
    file: OnceCell<BTreeMap<Vec<u8>, u32>>,
    /// What the system answered for each name asked so far.
    asked: std::cell::RefCell<BTreeMap<Vec<u8>, Option<u32>>>,
}
impl Accounts {
    /// The number of a name, or `fallback` if nobody has it. If a source of accounts that
    /// could have it cannot be asked, that is an error, and from then on it is `NOBODY`:
    /// the recorded number can be another account's.
    pub(super) fn resolve(&self, table: Table, name: &[u8], fallback: u32) -> Result<u32> {
        if name.is_empty() {
            return Ok(fallback);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let id = self.resolve_in(if table == Table::Users { "/etc/passwd" } else { "/etc/group" }, name, NOBODY);
            if id != NOBODY {
                return Ok(id);
            }
        }
        let mut asked = self.asked.borrow_mut();
        if let Some(id) = asked.get(name) {
            return Ok(id.unwrap_or(fallback));
        }
        // An archive chooses the names, so it does not choose the memory.
        if asked.len() == 4096 {
            asked.clear();
        }
        let id = table.find_id(name);
        asked.insert(name.to_vec(), id.as_ref().map_or(Some(NOBODY), |id| *id));
        match id {
            Ok(id) => Ok(id.unwrap_or(fallback)),
            Err(why) => {
                let kind = if table == Table::Users { "user" } else { "group" };
                let name = bu_quote::locale(OsStr::from_bytes(name));
                Err(io::Error::other(format!("Cannot look up the {kind} {name}: {}", bu_diag::file_error(&why))))
            }
        }
    }
    #[cfg(any(test, not(target_os = "macos")))]
    fn resolve_in(&self, file: &str, name: &[u8], fallback: u32) -> u32 {
        use std::io::BufRead;
        if let Some(ids) = self.file.get() {
            return ids.get(name).copied().unwrap_or(fallback);
        }
        let mut cache = BTreeMap::new();
        let Ok(table) = File::open(file) else {
            return fallback;
        };
        // Bound individual records and the reverse cache independently.
        // When it fills, keep scanning for the requested name.
        let mut input = io::BufReader::new(table);
        let mut budget = Some(EXT_LIMIT);
        let mut line = Vec::new();
        loop {
            line.clear();
            match input
                .by_ref()
                .take(EXT_LIMIT as u64)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => break,
                Err(_) => return fallback,
                _ => {}
            }
            if line.len() == EXT_LIMIT && !line.ends_with(b"\n") {
                if input.skip_until(b'\n').is_err() {
                    return fallback;
                }
                continue;
            }
            let mut fields = line.trim_ascii_end().split(|&b| b == b':');
            let key = fields.next().unwrap_or_default();
            let Some(id) = fields.nth(1).and_then(bu_sys::identity::parse::id) else {
                continue;
            };
            // Use the same per-name overhead as unpack::charge.
            budget = budget.and_then(|n| n.checked_sub(96 + key.len()));
            if budget.is_some() {
                cache.entry(key.to_vec()).or_insert(id);
            } else if name == key {
                return cache.get(name).copied().unwrap_or(id);
            }
        }
        let id = cache.get(name).copied().unwrap_or(fallback);
        if budget.is_some() {
            self.file.get_or_init(|| cache);
        }
        id
    }
}

#[test]
fn lookup_beyond_archive_extension_limit() {
    let path = std::env::temp_dir().join(format!("tar-accounts-{}", std::process::id()));
    let mut table = File::create_new(&path).unwrap();
    table.write_all(&vec![b'\n'; EXT_LIMIT]).unwrap();
    table.write_all(b"late:x:42:42::/:/bin/sh\n").unwrap();
    let id = Accounts::default().resolve_in(path.to_str().unwrap(), b"late", 7);
    std::fs::remove_file(path).unwrap();
    assert_eq!(id, 42);
}

/// The directory of a name that starts at the root is found from there each time.
#[test]
fn a_rooted_name_stays_whole() {
    let top = std::env::temp_dir().join(format!("tar-rooted-{}", std::process::id()));
    std::fs::create_dir_all(top.join("a/b")).unwrap();
    let options = Options {
        absolute: true,
        ..Options::default()
    };
    let root = Root::new(Path::new("."), &options).unwrap();
    let top = top.canonicalize().unwrap();
    let place = |file: &File| file.metadata().map(|m| (m.dev(), m.ino())).unwrap();
    let mut found = Vec::new();
    let mut expected = Vec::new();
    // Each directory is looked at as with an incremental archive, and then what is in it.
    for dir in ["", "a", "a/b"].map(|name| top.join(name)) {
        let name = dir.as_os_str().as_bytes();
        let name = name.strip_suffix(b"/").unwrap_or(name);
        found.push(place(&root.folder(name).unwrap()));
        let (parent, _) = root.parent(&[name, b"/file"].concat(), true).unwrap();
        found.push(place(&parent));
        expected.extend([place(&File::open(&dir).unwrap()); 2]);
    }
    // The first part of the name alone, which is where this went wrong.
    let first = top.iter().take(2).collect::<std::path::PathBuf>();
    let name = first.as_os_str().as_bytes();
    root.folder(name).unwrap();
    let (parent, _) = root.parent(&[name, b"/file"].concat(), false).unwrap();
    found.push(place(&parent));
    expected.push(place(&File::open(&first).unwrap()));
    std::fs::remove_dir_all(top).unwrap();
    assert_eq!(found, expected);
}

struct PendingLink {
    target: Vec<u8>,
    attr: Attr,
    installed: OnceCell<Vec<u8>>,
}
/// The device, inode, and link count of what a name holds, without following a link.
fn identity(parent: &File, leaf: &CStr) -> Result<(Identity, u64)> {
    #[cfg(target_os = "breenix")]
    {
        let m = entry(parent, leaf).pin_nofollow()?.metadata()?;
        Ok(((m.dev(), m.ino()), m.nlink()))
    }
    #[cfg(not(target_os = "breenix"))]
    {
        let m = entry(parent, leaf).status()?;
        Ok(((m.st_dev, m.st_ino), m.st_nlink))
    }
}
fn hard_link(source: &File, old: &CStr, parent: &File, leaf: &CStr) -> Result<()> {
    entry(source, old).link_to(&entry(parent, leaf))
}

/// The names of the files that this run made. Hardly any archive asks for one of them again,
/// so they are only written down, and the first question puts them in order.
#[derive(Default)]
struct Made {
    /// Each with a sign in front, for a name that came or went, and a zero behind it.
    notes: Vec<u8>,
    names: HashSet<Vec<u8>>,
}
impl Made {
    fn note(&mut self, sign: u8, name: &[u8]) {
        self.notes.push(sign);
        self.notes.extend_from_slice(name);
        self.notes.push(0);
    }
    fn insert(&mut self, name: &[u8]) {
        self.note(b'+', name)
    }
    fn remove(&mut self, name: &[u8]) {
        if !self.notes.is_empty() || !self.names.is_empty() {
            self.note(b'-', name)
        }
    }
    fn settled(&mut self) -> &mut HashSet<Vec<u8>> {
        for note in std::mem::take(&mut self.notes).split(|&b| b == 0) {
            match note {
                [b'+', name @ ..] => drop(self.names.insert(name.to_vec())),
                [_, name @ ..] => drop(self.names.remove(name)),
                [] => {}
            }
        }
        &mut self.names
    }
    fn contains(&mut self, name: &[u8]) -> bool {
        self.settled().contains(name)
    }
}

#[test]
fn names_are_those_that_came_last() {
    let mut made = Made::default();
    made.remove(b"a");
    for name in [&b"a"[..], b"-b", b"+", b"c"] {
        made.insert(name);
    }
    made.remove(b"c");
    assert!(made.contains(b"a") && made.contains(b"-b") && made.contains(b"+"));
    assert!(!made.contains(b"c"));
    made.insert(b"c");
    made.remove(b"a");
    assert!(made.contains(b"c") && !made.contains(b"a"));
}

/// An open directory.
struct Folder {
    dir: File,
    /// The same one as of the directory above, if this run made this one in it.
    habit: Rc<Cell<Habit>>,
    /// Whether nobody else can change what this directory does, once that was asked. The
    /// owner of a file decides who can read it.
    safe: OnceCell<bool>,
}
impl Folder {
    fn is_safe(&self) -> bool {
        *self.safe.get_or_init(|| {
            let me = bu_sys::user_ids().1;
            self.dir
                .metadata()
                .is_ok_and(|m| bu_sys::Look::from(m).is_kept_by(me))
        })
    }
}
impl std::ops::Deref for Folder {
    type Target = File;
    fn deref(&self) -> &File {
        &self.dir
    }
}
impl From<File> for Folder {
    fn from(dir: File) -> Self {
        Self {
            dir,
            habit: Default::default(),
            safe: OnceCell::new(),
        }
    }
}
/// What becomes of the files that are made in a directory. A set-group-ID bit, an access
/// control list, and the umask have a say in it, so this is what was seen there. A new
/// directory gets the first two from the one above it, and with them its habit.
#[derive(Clone, Copy, Default)]
struct Habit {
    /// Who owned the first file of a safe directory.
    owner: Option<(u32, u32)>,
    /// The last mode that a file got as it was asked for, and the last one that none got.
    kept: Option<u32>,
    lost: Option<u32>,
}

/// The directories on the way to the last name, each with the end of its own name there. Only
/// what is above that name is in here, so nothing that happens to the name itself, or below
/// it, makes one of them another directory than its name says.
struct Trail {
    name: Vec<u8>,
    dirs: Vec<(usize, Rc<Folder>)>,
    /// Deeper directories are opened again each time, because a run can have only so many open.
    most: usize,
}
impl Trail {
    fn new(most: usize) -> Self {
        Self {
            name: Vec::new(),
            dirs: Vec::new(),
            most,
        }
    }
    fn end(&self) -> usize {
        self.dirs.last().map_or(0, |(end, _)| *end)
    }
    fn clear(&mut self) {
        self.dirs.clear();
        self.name.clear();
    }
    /// Close all that are not `name` or above it.
    fn keep(&mut self, name: &[u8]) {
        if self.name == name && self.end() == name.len() {
            return;
        }
        let same = self.name.iter().zip(name).take_while(|(a, b)| a == b);
        let same = same.count();
        while self.dirs.pop_if(|(end, _)| *end > same || name.get(*end).is_some_and(|&b| b != b'/')).is_some() {}
        self.name.truncate(self.end());
    }
    /// Add the directory `name`, which is in the last one.
    fn add(&mut self, name: &[u8], dir: &Rc<Folder>) {
        let above = name.iter().rposition(|&b| b == b'/').unwrap_or(0);
        if self.end() == above && self.dirs.len() < self.most {
            self.name.extend_from_slice(&name[above..]);
            self.dirs.push((name.len(), dir.clone()));
        }
    }
}

pub struct Root {
    users: Accounts,
    groups: Accounts,
    /// That the owner of this member could not be looked up, which has been said.
    unknown: Option<io::Error>,
    tar: bool,
    root: Rc<Folder>,
    mask: u32,
    privileged: bool,
    parents: bool,
    /// Follow the directory links on disk, with -P.
    follow: bool,
    files: Made,
    symlinks: BTreeMap<Vec<u8>, Rc<PendingLink>>,
    inventories: incremental::Inventories,
    /// For warnings of odd file times, when they are asked for.
    clock: Option<bu_time::Zone>,
    /// The time when the clock was last read. What is older needs no newer reading.
    past: Cell<(i64, i64)>,
    dirs: BTreeMap<Vec<u8>, Attr>,
    active: Vec<Vec<u8>>,
    trail: RefCell<Trail>,
    /// Where the next member of copy-pass mode comes from.
    pub source: Option<cpio::pass::Original>,
    /// How messages show the members of cpio whose names have another spelling here.
    shown: BTreeMap<Vec<u8>, Vec<u8>>,
    /// What messages put before a member's name.
    pub prefix: Vec<u8>,
    /// Whether the last member stayed out because a file is as new.
    pub skipped: bool,
}
#[derive(PartialEq)]
enum Found {
    Nothing,
    Newer,
    /// Something else, or nobody looked.
    Any,
}
impl Root {
    pub fn new(dir: &Path, opts: &Options) -> Result<Self> {
        let privileged = bu_sys::user_ids().1 == 0;
        let root = Rc::new(File::open(dir)?.into());
        let mask = bu_sys::replace_umask(0);
        bu_sys::replace_umask(mask);
        Ok(Self {
            users: Accounts::default(),
            groups: Accounts::default(),
            unknown: None,
            tar: opts.tar,
            root,
            mask,
            privileged,
            parents: opts.tar || opts.parents,
            follow: opts.absolute,
            files: Made::default(),
            symlinks: BTreeMap::new(),
            inventories: Default::default(),
            clock: (opts.tar && !opts.extraction.touch && opts.warn("timestamp", true))
                .then(|| opts.zone().clone()),
            past: Cell::default(),
            dirs: BTreeMap::new(),
            active: vec![],
            // With -P, a link can lead to a directory that another name removes, and a name can
            // start at the root, so none stays open.
            trail: RefCell::new(Trail::new(match opts.absolute {
                true => 0,
                false => bu_sys::shell::most_open(),
            })),
            source: None,
            shown: BTreeMap::new(),
            prefix: vec![],
            skipped: false,
        })
    }
    pub(super) fn enter_top(&mut self, top: &[u8]) -> Result<()> {
        // An earlier member may have written a file or queued a symlink here.
        if self.files.contains(top) || self.symlinks.contains_key(top) {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "Not a directory",
            ));
        }
        // Follow links in the command-line destination. Member walks start at
        // the resulting descriptor and do not follow links.
        let mut dir = if top.starts_with(b"/") {
            File::open("/")?
        } else {
            self.root.try_clone()?
        };
        for part in top.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
            dir = component(&dir, &CString::new(part)?, true, true, |err| err)?;
        }
        self.root = Rc::new(dir.into());
        self.trail.get_mut().clear();
        Ok(())
    }
    /// The directory that a name is in, and its name there. The directories on the way stay
    /// open for the next name, which is mostly below some of them.
    fn parent(&self, name: &[u8], create: bool) -> Result<(Rc<Folder>, CString)> {
        let rooted = self.follow && name.starts_with(b"/");
        let slash = name.iter().rposition(|&b| b == b'/');
        let leaf = &name[slash.map_or(0, |at| at + 1)..];
        if leaf.is_empty() {
            return Err(bad("empty member"));
        }
        let above = &name[..slash.unwrap_or(0)];
        let mut trail = self.trail.borrow_mut();
        trail.keep(above);
        if trail.end() == above.len() && !rooted {
            let dir = trail.dirs.last().map_or(&self.root, |(_, dir)| dir);
            return Ok((dir.clone(), CString::new(leaf)?));
        }
        let mut prefix = above[..trail.end()].to_vec();
        let mut rest = &above[(trail.end() + usize::from(trail.end() != 0)).min(above.len())..];
        let mut dir = trail.dirs.last().map_or(&self.root, |(_, dir)| dir).clone();
        if rooted {
            (dir, prefix) = (Rc::new(File::open("/")?.into()), b"/".to_vec());
            rest = rest.strip_prefix(b"/").unwrap_or(rest);
        }
        let pieces = rest.split(|&c| c == b'/').filter(|_| !rest.is_empty());
        for part in pieces {
            if !prefix.is_empty() && prefix != b"/" {
                prefix.push(b'/')
            }
            prefix.extend_from_slice(part);
            if self.symlinks.contains_key(&prefix) {
                return Err(bad("symbolic link in member path"));
            }
            let whole = || [&self.prefix[..], &prefix].concat();
            let unmade = |err: io::Error| self.unmade_above(above, &whole(), err);
            let found = component(&dir, &CString::new(part)?, create, self.follow, unmade);
            let found = found.inspect_err(|err| {
                if create && !self.tar && err.kind() == io::ErrorKind::NotADirectory {
                    report(&[
                        b"cpio: `",
                        &reporting::named(&whole()),
                        b"' exists but is not a directory\n",
                    ]);
                }
            })?;
            dir = Rc::new(found.into());
            trail.add(&prefix, &dir);
        }
        Ok((dir, CString::new(leaf)?))
    }
    /// The directory of a name, which stays open like those above it.
    fn folder(&self, name: &[u8]) -> Result<Rc<Folder>> {
        let mut trail = self.trail.borrow_mut();
        trail.keep(name);
        if let Some((_, dir)) = trail.dirs.last().filter(|(end, _)| *end == name.len()) {
            return Ok(dir.clone());
        }
        drop(trail);
        let (parent, leaf) = self.parent(name, false)?;
        let dir = Rc::new(directory(&parent, &leaf, false)?.into());
        self.trail.borrow_mut().add(name, &dir);
        Ok(dir)
    }
    fn speaker<'a>(&'a self, name: &'a [u8]) -> Speaker<'a> {
        Speaker {
            tar: self.tar,
            name: self.said(name),
        }
    }
    /// Show a member as `given`, which is how the archive or the command line spells it.
    pub fn show(&mut self, name: &[u8], given: Vec<u8>) {
        let bare = given.strip_prefix(&self.prefix[..]) == Some(name);
        if !bare || !self.shown.is_empty() {
            self.shown.insert(name.to_vec(), given);
        }
    }
    pub fn forget(&mut self, name: &[u8]) {
        self.shown.remove(name);
    }
    /// How messages show a member.
    pub fn said<'a>(&'a self, name: &'a [u8]) -> Cow<'a, [u8]> {
        match self.shown.get(name) {
            Some(given) => given.into(),
            None if self.prefix.is_empty() => name.into(),
            None => [&self.prefix[..], name].concat().into(),
        }
    }
    /// Make room for a member of cpio.
    fn clear(&self, name: &[u8], parent: &File, leaf: &CStr) -> Result<()> {
        unlink(parent, leaf, true).map_err(|err| {
            report(&[
                b"cpio: cannot remove current ",
                &reporting::named(&self.said(name)),
                b": ",
                bu_diag::file_error(&err).as_bytes(),
                b"\n",
            ])
        })
    }
    /// Say that a directory above a member cannot be made, and return what the member
    /// meets then. tar names the whole path that it needs, and cpio the first part of
    /// it that is missing.
    fn unmade_above(&self, needed: &[u8], first: &[u8], err: io::Error) -> io::Error {
        let gone = || io::Error::from_raw_os_error(ENOENT);
        if !self.tar {
            report(&[
                b"cpio: cannot make directory `",
                &reporting::named(first),
                b"': ",
                bu_diag::file_error(&err).as_bytes(),
                b"\n",
            ]);
        } else if needed == first {
            self.speaker(needed).tell("Cannot mkdir", &err);
        } else {
            self.speaker(needed).tell("Cannot mkdir", &gone());
        }
        gone()
    }
    /// Say why a member was not made, unless that has been said or the error is one of
    /// the archive's.
    fn unmade(&self, e: &Entry, err: io::Error) -> io::Error {
        if err.raw_os_error().is_none() {
            return err;
        }
        if e.hard && !self.tar {
            let (from, to) = (self.said(&e.link), self.said(&e.name));
            let why = bu_diag::file_error(&err);
            return report(&[
                b"cpio: cannot link ",
                &reporting::named(&from),
                b" to ",
                &reporting::named(&to),
                b": ",
                why.as_bytes(),
                b"\n",
            ]);
        }
        let link = || bu_quote::locale(OsStr::from_bytes(&e.link));
        let action = match e.kind() {
            _ if e.hard => format!("Cannot hard link to {}", link()),
            FILE => "Cannot open".into(),
            DIR => "Cannot mkdir".into(),
            SYM => format!("Cannot create symlink to {}", link()),
            FIFO if self.tar => "Cannot mkfifo".into(),
            _ => "Cannot mknod".into(),
        };
        self.speaker(&e.name).tell(&action, &err)
    }
    /// Whether the file that a hard link of tar needs is there, and whether the member
    /// is a name of it already.
    fn linkable(&self, e: &Entry, parent: &File, leaf: &CStr) -> Result<bool> {
        let (dir, name) = self.parent(&e.link, false)?;
        if directory(&dir, &name, false).is_ok() {
            return Err(io::Error::from_raw_os_error(bu_sys::errno::EPERM));
        }
        let (id, _) = identity(&dir, &name)?;
        Ok(identity(parent, leaf).is_ok_and(|(old, _)| old == id))
    }
    /// Whether a hard link would take the place of the file that it needs: both names stand
    /// for one entry, as when their directories are stripped, or are two spellings of it on
    /// a file system that takes README and Readme for one. The file would be lost. Names
    /// that are links of one file already need nothing either, except a backup.
    fn is_target(&self, o: &Options, e: &Entry, parent: &File, leaf: &CStr) -> bool {
        if !e.hard || e.name == e.link {
            return e.hard;
        }
        let Ok((dir, name)) = self.parent(&e.link, false) else {
            return false;
        };
        let (Ok((target, _)), Ok((old, links))) = (identity(&dir, &name), identity(parent, leaf))
        else {
            return false;
        };
        target == old && (links == 1 || !o.backup.on() || one_name(&dir, &name, parent, leaf))
    }
    /// Warn of a time that a file can hardly have, just before the member gets it.
    fn doubt(&self, name: &[u8], attr: &Attr) -> Result<()> {
        let (Some(zone), Some((seconds, nanos))) = (&self.clock, attr.time) else {
            return Ok(());
        };
        if seconds >= 0 && (seconds, nanos) <= self.past.get() {
            return Ok(());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let now = (now.as_secs() as i64, i64::from(now.subsec_nanos()));
        self.past.set(now);
        if seconds >= 0 && (seconds, nanos) <= now {
            return Ok(());
        }
        let fraction = |nanos: i128| {
            let digits = format!(".{nanos:09}");
            digits.trim_end_matches(['0', '.']).to_owned()
        };
        let time = bu_time::Timestamp::new(seconds, 0)
            .and_then(|t| zone.format(t, "%Y-%m-%d %H:%M:%S"))
            .unwrap_or_else(|_| seconds.to_string());
        let time = time + &fraction(nanos.into());
        if seconds < 0 {
            self.speaker(name)
                .say(&format!("implausibly old time stamp {time}"));
            return Ok(());
        }
        // An archive can give any number of seconds.
        let ahead = i128::from(seconds - now.0) * 1_000_000_000 + i128::from(nanos - now.1);
        let ahead = format!(
            "{}{}",
            ahead / 1_000_000_000,
            fraction(ahead % 1_000_000_000)
        );
        self.speaker(name)
            .say(&format!("time stamp {time} is {ahead} s in the future"));
        Ok(())
    }
    fn restore_directory(&self, name: &[u8], attr: &Attr) -> Result<()> {
        self.doubt(name, attr)?;
        let member = self.speaker(name);
        let found = self.folder(name);
        attr.apply_member(
            &*found.map_err(|err| member.tell("Cannot open", &err))?,
            &member,
        )
    }
    /// The permissions a member gets.
    fn mode(&self, o: &Options, e: &Entry) -> u32 {
        let mode = e.mode & 0o7777;
        if self.masked(o) {
            mode & 0o777 & !self.mask
        } else {
            mode
        }
    }
    /// Whether tar leaves the special bits out, and applies the umask.
    fn masked(&self, o: &Options) -> bool {
        o.tar && !o.preserve && (!self.privileged || o.extraction.mask)
    }
    /// A directory keeps its own special bits when the archive gives it none, such
    /// as the set-group-ID bit from the directory above.
    fn retain(&self, o: &Options, dir: &File, attr: &mut Attr) -> Result<()> {
        if self.masked(o) {
            attr.mode |= dir.metadata()?.mode() & 0o7000;
        }
        Ok(())
    }
    /// Refuse to copy a file over itself. GNU cpio removes it first, and then has
    /// nothing to copy.
    fn apart(&self, e: &Entry, parent: &File, leaf: &CStr) -> Result<()> {
        let Some(source) = self.source.as_ref().filter(|_| e.kind() != DIR) else {
            return Ok(());
        };
        let (id, links) = match identity(parent, leaf) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            other => other?,
        };
        if id != e.id {
            return Ok(());
        }
        // Another name of the same file can be replaced without losing the data.
        let dir = parent.metadata()?;
        let real = source.real()?;
        let same = |real: &Path| {
            let above = real.parent().map(std::fs::metadata);
            real.file_name().map(OsStr::as_bytes) == Some(leaf.to_bytes())
                && matches!(above, Some(Ok(m)) if (m.dev(), m.ino()) == (dir.dev(), dir.ino()))
        };
        if links > 1 && !same(&real) {
            return Ok(());
        }
        Err(bad("source and destination are the same file"))
    }
    /// Whether cpio keeps the file that is there, which is as new as the member.
    fn newer(&self, o: &Options, e: &Entry, parent: &File, leaf: &CStr) -> Result<bool> {
        Ok(self.found(o, e, parent, leaf)? == Found::Newer)
    }
    /// What cpio finds in the place of the member, as far as it looks.
    fn found(&self, o: &Options, e: &Entry, parent: &File, leaf: &CStr) -> Result<Found> {
        if o.tar || o.unconditional || e.kind() == DIR {
            return Ok(Found::Any);
        }
        #[cfg(target_os = "breenix")]
        let existing = entry(parent, leaf).pin_nofollow();
        #[cfg(not(target_os = "breenix"))]
        let existing = entry(parent, leaf).status();
        let newer = match existing {
            #[cfg(target_os = "breenix")]
            Ok(old) => old.metadata()?.mtime() >= e.mtime.0,
            #[cfg(not(target_os = "breenix"))]
            Ok(old) => old.st_mtime >= e.mtime.0,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Found::Nothing),
            Err(err) => return Err(err),
        };
        if newer {
            report(&[
                b"cpio: ",
                &reporting::named(&self.said(&e.name)),
                b" not created: newer or same age version exists\n",
            ]);
            return Ok(Found::Newer);
        }
        Ok(Found::Any)
    }
    /// Whether a newer file stays, for a name that waits for its data.
    pub fn stays(&self, o: &Options, e: &Entry) -> Result<bool> {
        match self.parent(&e.name, false) {
            Ok((parent, leaf)) => self.newer(o, e, &parent, &leaf),
            Err(_) => Ok(false),
        }
    }
    /// Whether this run made the file.
    pub fn created(&mut self, name: &[u8]) -> bool {
        self.files.contains(name)
    }
    /// Give the file at `source` the name of a member. Return false when a
    /// newer file stays, and nothing when the two cannot be linked.
    pub fn link(&mut self, o: &Options, e: &Entry, source: &Path) -> Result<Option<bool>> {
        self.link_source(o, e, source)
            .map_err(|err| self.unmade(e, err))
    }
    fn link_source(&mut self, o: &Options, e: &Entry, source: &Path) -> Result<Option<bool>> {
        let (parent, leaf) = self.parent(&e.name, self.parents)?;
        if self.newer(o, e, &parent, &leaf)? {
            return Ok(Some(false));
        }
        self.apart(e, &parent, &leaf)?;
        let source = bu_sys::Entry {
            parent: None,
            name: source,
        };
        // Nothing to do, and nothing to lose, when the link is there already.
        if !identity(&parent, &leaf).is_ok_and(|(id, _)| id == e.id) {
            self.clear(&e.name, &parent, &leaf)?;
            if source.link_to(&entry(&parent, &leaf)).is_err() {
                return Ok(None);
            }
        }
        self.symlinks.remove(&e.name);
        self.files.insert(&e.name);
        Ok(Some(true))
    }
    /// Make a member. An error of the system has been reported with the member's name.
    pub fn add(&mut self, o: &Options, e: &Entry, r: &mut impl BufRead) -> Result<()> {
        self.unknown.take();
        self.make(o, e, r).map_err(|err| self.unmade(e, err))?;
        self.unknown.take().map_or(Ok(()), Err)
    }
    /// Make a file, or a directory of tar, at once, where nothing has its name and no option
    /// asks what to do with something that has. Nothing comes back when something is there.
    fn make_new(&self, o: &Options, e: &Entry, parent: &Folder, leaf: &CStr, attr: &mut Attr) -> Result<Option<File>> {
        let p = &o.extraction;
        let asked = p.choice.is_some() || p.recursive || o.backup.on();
        if asked || e.hard || self.symlinks.contains_key(&e.name) {
            return Ok(None);
        }
        let made = match e.kind() {
            FILE => self.make_file(e, parent, leaf, attr),
            DIR if o.tar => entry(parent, leaf)
                .create_directory(0o777)
                .and_then(|()| directory(parent, leaf, false)),
            _ => return Ok(None),
        };
        match made {
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(None),
            made => made.map(Some),
        }
    }
    /// Make a file that only its owner can use, until it has its data and its owner. Where the
    /// files before it got the right owner by themselves, it can have its mode from the start.
    fn make_file(&self, e: &Entry, parent: &Folder, leaf: &CStr, attr: &mut Attr) -> Result<File> {
        let mut habit = parent.habit.get();
        let plain = attr.mode & 0o7000 == 0 && attr.acls.is_none() && !e.has_xattrs;
        let same = |owner| habit.owner == Some(owner) && parent.is_safe();
        let ours = attr.owner.is_none_or(same);
        let file;
        if plain && ours && habit.lost != Some(attr.mode) {
            file = entry(parent, leaf).create_new(attr.mode)?;
            if habit.kept != Some(attr.mode) {
                let kept = file.metadata().is_ok_and(|m| m.mode() & 0o7777 == attr.mode);
                *(if kept { &mut habit.kept } else { &mut habit.lost }) = Some(attr.mode);
            }
            attr.owner = None;
            attr.as_made = habit.kept == Some(attr.mode);
        } else {
            file = create_new(parent, leaf)?;
            if habit.owner.is_none() && attr.owner.is_some() && parent.is_safe() {
                habit.owner = file.metadata().ok().map(|m| (m.uid(), m.gid()));
            }
        }
        parent.habit.set(habit);
        Ok(file)
    }
    fn make(&mut self, o: &Options, e: &Entry, r: &mut impl BufRead) -> Result<()> {
        self.skipped = false;
        let (parent, leaf) = self.parent(&e.name, self.parents)?;
        let found = self.found(o, e, &parent, &leaf)?;
        self.skipped = found == Found::Newer;
        if self.skipped {
            return Ok(());
        }
        if found != Found::Nothing {
            self.apart(e, &parent, &leaf)?;
        }
        let mode = self.mode(o, e);
        let lenient = !o.tar && !self.privileged && (o.uid.is_some() || o.gid.is_some());
        let restore_owner = (self.privileged || o.extraction.same_owner || lenient) && !o.no_owner;
        let used = restore_owner || mode & 0o6000 != 0;
        let owner = if o.tar && used && !o.numeric {
            let [user, group] = e.owners();
            let uid = self.users.resolve(Table::Users, user, e.uid);
            let gid = self.groups.resolve(Table::Groups, group, e.gid);
            let mut known = |id: Result<u32>| {
                id.unwrap_or_else(|why| {
                    self.unknown = Some(self.speaker(&e.name).say(&why.to_string()));
                    NOBODY
                })
            };
            (known(uid), known(gid))
        } else if o.tar {
            (e.uid, e.gid)
        } else {
            (o.uid.unwrap_or(e.uid), o.gid.unwrap_or(e.gid))
        };
        let mut attr = Attr {
            mode,
            as_made: false,
            owner: restore_owner.then_some(owner),
            lenient,
            recorded: owner,
            time: (o.tar && !o.extraction.touch || o.times).then_some(e.mtime),
            acls: o.labels.acls.then(|| e.labels.clone()),
        };
        if e.hard && e.name == e.link && self.files.contains(&e.name) {
            return Ok(());
        }
        let pending = if e.hard {
            let link = self.symlinks.get(&e.link).cloned();
            if link.is_none() && !self.files.contains(&e.link) {
                // The file can be there from before, as when it was skipped.
                let linked = self.linkable(e, &parent, &leaf)?;
                if self.tar && linked && o.extraction.keeps_links() && !o.backup.on() {
                    return Ok(());
                }
            }
            link
        } else {
            None
        };
        if matches!(e.kind(), CHAR | BLOCK) && !self.privileged {
            return Err(io::Error::from_raw_os_error(bu_sys::errno::EPERM));
        }
        // The directory that receives the members gets its attributes, and keeps the
        // files that it has, with --recursive-unlink too.
        if o.tar && e.name == b"." && e.kind() == DIR {
            if !matches!(
                o.extraction.choice,
                Some("no-overwrite-dir" | "keep-old-files" | "skip-old-files" | "keep-newer-files")
            ) {
                tar::xattrs::restore(o, &self.root, e);
                self.retain(o, &self.root, &mut attr)?;
                self.dirs.insert(e.name.clone(), attr);
            }
            if o.incremental {
                self.restore(o, e)?;
            }
            return Ok(());
        }
        let mut existing = None;
        let new = self.make_new(o, e, &parent, &leaf, &mut attr)?;
        if o.tar {
            if new.is_none() {
                match self.prepare(o, e, &parent, &leaf)? {
                    replace::Action::Skip => return Ok(()),
                    replace::Action::Reuse(file) => existing = Some(file),
                    replace::Action::Create => {}
                }
            }
            if e.kind() != DIR {
                self.dirs.remove(&e.name);
            }
        }
        if let Some(link) = pending {
            self.files.remove(&e.name);
            self.symlinks.insert(e.name.clone(), link);
            return Ok(());
        }
        // What was made at once had no name in either.
        if new.is_none() || e.kind() == DIR {
            self.symlinks.remove(&e.name);
            self.files.remove(&e.name);
        }
        if e.kind() == DIR {
            let heir = new.is_some() && attr.acls.is_none() && !e.has_xattrs;
            let mut dir = Folder::from(new.map_or_else(|| directory(&parent, &leaf, true), Ok)?);
            if heir {
                dir.habit = parent.habit.clone();
            }
            let dir = Rc::new(dir);
            self.trail.get_mut().add(&e.name, &dir);
            if !self.tar {
                // The members below may need the mode that a folder gets only at the end.
                let now = dir.metadata()?.mode();
                if now & 0o300 != 0o300 {
                    let open = Permissions::from_mode(attr.mode & 0o777 | 0o300);
                    let _ = dir.set_permissions(open);
                }
            }
            tar::xattrs::restore(o, &dir, e);
            self.retain(o, &dir, &mut attr)?;
            self.dirs.insert(e.name.clone(), attr);
            // Incremental archives put directory inventories before file
            // bodies. Apply the inventory now and leave attributes for finish.
            if o.incremental {
                return self.restore(o, e);
            }
            if self.tar && !o.extraction.delay && self.active.last() != Some(&e.name) {
                self.active.push(e.name.clone());
            }
            return Ok(());
        }
        if e.kind() == SYM {
            self.symlinks.insert(
                e.name.clone(),
                Rc::new(PendingLink {
                    target: e.link.clone(),
                    attr,
                    installed: OnceCell::new(),
                }),
            );
            return Ok(());
        }
        if e.hard {
            let (source, old) = self.parent(&e.link, false)?;
            if !self.tar {
                if self.is_target(o, e, &parent, &leaf) {
                    self.files.insert(&e.name);
                    return Ok(());
                }
                self.clear(&e.name, &parent, &leaf)?;
            }
            hard_link(&source, &old, &parent, &leaf)?;
        } else if e.kind() == FILE {
            if !self.tar && new.is_none() {
                self.clear(&e.name, &parent, &leaf)?;
            }
            let clear_old = existing.is_some() && e.has_xattrs;
            let mut file = match existing.or(new) {
                Some(file) => file,
                None => create_new(&parent, &leaf)?,
            };
            let mut source = Source {
                inner: r,
                failed: false,
            };
            let filled = if let Some(map) = &e.spans {
                use io::{Seek, SeekFrom};
                map.iter()
                    .try_for_each(|&(offset, len)| {
                        file.seek(SeekFrom::Start(offset))?;
                        pour(&mut source, &mut file, len)
                    })
                    .and_then(|()| file.set_len(e.size))
            } else if o.sparse && !self.tar {
                cpio::options::write_sparse(&mut source, &mut file, e.stored)
            } else {
                pour(&mut source, &mut file, e.stored)
            };
            if let Err(err) = filled {
                if self.tar {
                    // What came stays, and its owner can use it.
                    let _ = file.set_permissions(Permissions::from_mode(attr.mode & 0o777));
                }
                return Err(if source.failed || err.raw_os_error().is_none() {
                    io::Error::new(err.kind(), err)
                } else {
                    // Like the original, cpio ends here. A full disk has no room for the rest.
                    if !self.tar {
                        let reason = bu_diag::file_error(&err);
                        return Err(io::Error::other(format!("write error: {reason}")));
                    }
                    self.speaker(&e.name).tell("Cannot write", &err)
                });
            }
            if clear_old {
                o.xattrs.clear_old(&file, e);
            }
            tar::xattrs::restore(o, &file, e);
            // The file is there, whatever else it lacks.
            self.files.insert(&e.name);
            self.doubt(&e.name, &attr)?;
            let applied = attr.apply_member(&file, &self.speaker(&e.name));
            tar::xattrs::restore_capabilities(o, &file, e);
            return applied;
        } else {
            if !matches!(e.kind(), CHAR | BLOCK | FIFO | SOCKET) {
                return Err(bad("unknown special file"));
            }
            if !self.tar {
                self.clear(&e.name, &parent, &leaf)?;
            }
            // Only the extraction thread creates files. Apply the masked mode
            // at creation to avoid a symlink-following chmod.
            let previous = bu_sys::replace_umask(0);
            // This creates the node without opening it, relative to the
            // verified parent.
            let created = entry(&parent, &leaf).make_node(e.kind() | mode, e.rdev);
            bu_sys::replace_umask(previous);
            created?;
            self.doubt(&e.name, &attr)?;
            return attr.apply_at(&parent, &leaf, &self.speaker(&e.name));
        }
        self.files.insert(&e.name);
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        let mut failure = None;
        for (name, link) in std::mem::take(&mut self.symlinks) {
            let result = (|| {
                let (parent, leaf) = self.parent(&name, false)?;
                let target = CString::new(link.target.as_slice())?;
                if !self.tar {
                    self.clear(&name, &parent, &leaf)?;
                }
                if let Some(first) = link.installed.get() {
                    let (dir, old) = self.parent(first, false)?;
                    return hard_link(&dir, &old, &parent, &leaf);
                }
                install_link(&parent, &leaf, target.to_bytes())?;
                link.installed.get_or_init(|| name.clone());
                self.doubt(&name, &link.attr)?;
                link.attr.apply_at(&parent, &leaf, &self.speaker(&name))
            })();
            if let Err(mut err) = result {
                if err.raw_os_error().is_some() {
                    let target = bu_quote::locale(OsStr::from_bytes(&link.target));
                    let action = format!("Cannot create symlink to {target}");
                    err = self.speaker(&name).tell(&action, &err);
                }
                failure.get_or_insert(err);
            }
        }
        let top = self.dirs.remove(b".".as_slice());
        // Reverse byte order places descendants before parents.
        for (name, attr) in self.dirs.iter().rev() {
            if let Err(err) = self.restore_directory(name, attr) {
                failure.get_or_insert(err);
            }
        }
        // The top directory comes last, since its mode can bar the way to the others.
        if let Some(attr) = top {
            let applied = self
                .doubt(b".", &attr)
                .and_then(|()| attr.apply_member(&self.root, &self.speaker(b".")));
            if let Err(err) = applied {
                failure.get_or_insert(err);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
