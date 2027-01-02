//! The files that deluser(8) removes one by one, and the backup of what it removes.
//!
//! The list is made while the account is still there, and the files go once it is
//! gone. Each one is addressed from the open directory that has it, and no link is
//! followed on the way, so nobody can put another file in the place of one.
use super::policy::{clean, found, Policy};
use super::*;
use bu_pcre::Regex;
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};

const FAILED: u8 = 82;

#[derive(Default)]
pub(super) struct Sweep {
    /// What is in a directory comes before it.
    files: Vec<Item>,
    /// Only what this user owns goes.
    owner: Option<u32>,
    /// Whether an archive has the files.
    saved: bool,
    /// How many stay because nobody can tell whether they may go.
    unknown: usize,
}
struct Item {
    /// Below the root directory.
    name: PathBuf,
    is_dir: bool,
    /// Of a directory, whether everything goes that was in it.
    whole: bool,
    seen: Seen,
}
/// Which file it is, and what tells whether its text has changed.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    file: (u64, u64),
    text: (i64, i64, i64),
}
impl Seen {
    fn new(m: &bu_sys::Status) -> Self {
        Self { file: (m.st_dev, m.st_ino), text: (m.st_size, m.st_mtime, m.st_mtime_nsec) }
    }
}
struct Level {
    dir: File,
    name: PathBuf,
    names: Vec<OsString>,
    /// Whether the directory itself goes.
    goes: bool,
    whole: bool,
    seen: Seen,
}
/// Why a file stays, or nothing if it may go. The error is why nobody can tell, and then
/// the file stays too.
type Verdict = std::result::Result<Option<String>, String>;
/// The other names of a directory or a file.
type Names = HashMap<PathBuf, BTreeSet<PathBuf>>;

/// NO_DEL_PATHS and EXCLUDE_FSTYPES. `rule` is asked about every file and directory, when
/// it is found and again just before it would go, whatever leads there.
pub(super) struct Kept {
    patterns: Vec<(String, Regex)>,
    /// Whether the administrator chose the patterns. The usual ones protect the
    /// directories at the top, but not a home or a mailbox below one of them.
    chosen: bool,
    /// The places that links lead to, below the root directory, with other names of each:
    /// one that the account has, or one that a pattern can mean.
    links: Names,
    kinds: Regex,
    mounted: Mounted,
    /// The answers for the devices that were met.
    devices: HashMap<u64, Verdict>,
    /// The last directory whose files were asked about, and the answer for all in it.
    above: Option<(PathBuf, Verdict)>,
}
/// A name in a directory, or that of the directory itself.
fn under(dir: &Path, rest: &Path) -> PathBuf {
    match rest.as_os_str().is_empty() {
        true => dir.to_owned(),
        false => dir.join(rest),
    }
}
/// The file systems that are mounted.
struct Mounted {
    /// The other names that a directory has because a part of a file system, or all of it,
    /// is mounted in several places. They are below the root directory.
    names: Names,
    /// The kind of each by its device.
    kinds: HashMap<(u64, u64), OsString>,
    /// Whether the list of the first process is in it too. In another root directory, as
    /// after chroot(1), that of this process lacks what is outside.
    whole: bool,
}
impl Mounted {
    fn load(root: &Path) -> Result<Self> {
        let mut found = Self { names: Names::new(), kinds: HashMap::new(), whole: false };
        if cfg!(any(target_os = "linux", target_os = "breenix")) {
            let read = |place: &str| bu_mount::read(place.as_ref(), true);
            let own = read("/proc/self/mountinfo");
            let own = own.map_err(|e| format!("cannot tell what is mounted: /proc/self/mountinfo: {}", bu_diag::file_error(&e)))?;
            let root = fs::canonicalize(root).map_err(ioerr)?;
            let inner = |path: &Path| path.strip_prefix(&root).map(Path::to_owned).ok();
            let mut same = |one: Option<PathBuf>, other: Option<PathBuf>| {
                if let (Some(one), Some(other)) = (one, other) {
                    found.names.entry(one.clone()).or_default().insert(other.clone());
                    found.names.entry(other).or_default().insert(one);
                }
            };
            for (one, whole) in own.iter().flat_map(|one| own.iter().map(move |whole| (one, whole))) {
                if one.device == whole.device && one.id != whole.id {
                    if let Ok(rest) = Path::new(&one.root).strip_prefix(&whole.root) {
                        same(inner(Path::new(&one.target)), inner(&under(Path::new(&whole.target), rest)));
                    }
                }
            }
            // After chroot(1), the list can lack the mount that has the root directory. What
            // is a part of it is then at an end of the path that this has in its file system.
            let id = |path: &Path| fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
            for one in own.iter().filter(|_| !own.iter().any(|m| m.target == "/")) {
                let mut rest = Path::new(&one.root).components();
                while rest.next().is_some() {
                    let other = Path::new("/").join(rest.as_path());
                    if other != Path::new("/") && id(&other).is_some_and(|found| id(Path::new(&one.target)) == Some(found)) {
                        same(inner(Path::new(&one.target)), inner(&other));
                    }
                }
            }
            let first = read("/proc/1/mountinfo").unwrap_or_default();
            found.whole = !first.is_empty();
            found.kinds = own.into_iter().chain(first).filter_map(|m| Some((m.device?, m.kind))).collect();
        }
        Ok(found)
    }
    /// The kind of the file system of a file with this device, which `at` is on too.
    /// Nothing means that the lists are whole and do not have the device.
    fn kind(&self, device: u64, at: &Path) -> std::result::Result<Option<OsString>, String> {
        if let Some(kind) = self.kinds.get(&bu_mount::device(device)) {
            return Ok(Some(kind.clone()));
        }
        // Without lists, as on macOS and FreeBSD, the system says it.
        #[cfg(not(target_os = "breenix"))]
        if let Some(kind) = bu_sys::statfs(at).map_err(|e| bu_diag::file_error(&e))?.type_name() {
            return Ok(Some(kind.to_owned()));
        }
        match self.whole {
            true => Ok(None),
            false => Err(format!("no list of mounts has the file system of {}", printed(at))),
        }
    }
}
/// Their files have devices that no list of mounts shows: stat(1) beside
/// /proc/self/mountinfo.
const OWN_DEVICES: [&[u8]; 3] = [b"bcachefs", b"btrfs", b"overlay"];

impl Kept {
    /// `names` are the paths of the account's files as the account has them.
    pub(super) fn load(policy: &Policy, root: &Path, names: &[&Path]) -> Result<Self> {
        let mut kept = Self {
            patterns: policy.protected()?,
            chosen: policy.sets("NO_DEL_PATHS"),
            links: Names::new(),
            kinds: policy.kinds()?,
            mounted: Mounted::load(root)?,
            devices: HashMap::new(),
            above: None,
        };
        for name in names {
            kept.learn(root, name)?;
        }
        // A pattern can name a file by a link that is on nobody's way to it.
        let starts = policy.starts();
        let dir = |start: &'_ PathBuf| match start.as_os_str().as_bytes().ends_with(b"/") {
            true => Some(start.clone()),
            false => start.parent().map(Path::to_owned),
        };
        let mut dirs: BTreeSet<_> = starts.iter().filter_map(dir).collect();
        dirs.insert("/".into());
        for dir in dirs {
            let Some((place, _)) = ac::names(root, &dir)? else {
                continue;
            };
            let entries = match fs::read_dir(root.join(place)) {
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => continue,
                entries => entries.map_err(ioerr)?,
            };
            for entry in entries {
                let entry = entry.map_err(ioerr)?;
                if entry.file_type().map_err(ioerr)?.is_symlink() {
                    kept.learn(root, &dir.join(entry.file_name()))?;
                }
            }
        }
        for start in &starts {
            kept.learn(root, start)?;
        }
        Ok(kept)
    }
    /// Follow a path, and note each directory on it that has another name.
    fn learn(&mut self, root: &Path, path: &Path) -> Result<()> {
        for path in path.ancestors() {
            if let Some((place, names)) = ac::names(root, path)? {
                self.links.entry(place).or_default().extend(names);
            }
        }
        Ok(())
    }

    /// Whether a file stays. `name` is its path below the root directory without a link.
    /// It stays if any path that leads to it, or to a directory that has it, matches a
    /// pattern, or if its file system is of an excluded kind.
    fn rule(&mut self, root: &Path, name: &Path, m: &bu_sys::Status) -> Verdict {
        let device = self.device(root, name, m);
        let above = self.above(name.parent().unwrap_or(Path::new("")));
        first([device, above].into_iter().chain(self.names(name).iter().map(|name| self.matches(name))))
    }
    /// Whether all in a directory stays, because of that or of one above it.
    fn above(&mut self, dir: &Path) -> Verdict {
        if !self.chosen {
            return Ok(None);
        }
        if let Some((_, answer)) = self.above.as_ref().filter(|(known, _)| known == dir) {
            return answer.clone();
        }
        let names = self.names(dir);
        // The last of them is the root directory, which has everything in it.
        let all = names.iter().flat_map(|name| name.ancestors());
        let answer = first(all.collect::<BTreeSet<_>>().into_iter().map(|dir| {
            let because = |why| format!("because of `/{}': {why}", printed(dir));
            self.matches(dir).map(|why| why.map(because))
        }));
        self.above = Some((dir.to_owned(), answer.clone()));
        answer
    }
    /// Every path below the root directory that leads to a file.
    fn names(&self, name: &Path) -> Vec<PathBuf> {
        let others = |known: &Names, name: &Path| {
            let of = |dir: &Path| {
                let rest = name.strip_prefix(dir).unwrap_or(Path::new(""));
                known.get(dir).into_iter().flatten().map(|other| under(other, rest)).collect::<Vec<_>>()
            };
            name.ancestors().flat_map(of).collect::<Vec<_>>()
        };
        let mut names = others(&self.mounted.names, name);
        names.push(name.to_owned());
        names.extend(names.iter().flat_map(|name| others(&self.links, name)).collect::<Vec<_>>());
        names
    }
    fn matches(&self, name: &Path) -> Verdict {
        let name = [b"/", name.as_os_str().as_bytes()].concat();
        first(self.patterns.iter().map(|(text, regex)| match regex.is_match_bytes(&name) {
            Ok(found) => Ok(found.then(|| format!("it matches {text}"))),
            Err(why) => Err(format!("nobody can tell whether it matches {text}: {why}")),
        }))
    }
    /// Whether the file system of a file is of an excluded kind.
    fn device(&mut self, root: &Path, name: &Path, m: &bu_sys::Status) -> Verdict {
        if let Some(known) = self.devices.get(&m.st_dev) {
            return known.clone();
        }
        let excluded = |kind: &[u8]| {
            let found = self.kinds.is_match_bytes(kind);
            found.map_err(|why| format!("nobody can tell whether EXCLUDE_FSTYPES has {}: {why}", shown(kind)))
        };
        // What a link leads to can be elsewhere, but a link is no mount point.
        let at = if m.is_symlink() { name.parent().unwrap_or(name) } else { name };
        let answer = self.mounted.kind(m.st_dev, &root.join(at)).and_then(|kind| match kind {
            Some(kind) => {
                let why = || format!("its file system is of the type {}", shown(kind.as_bytes()));
                Ok(excluded(kind.as_bytes())?.then(why))
            }
            None => first(OWN_DEVICES.map(|kind| match excluded(kind)? {
                true => Err("nobody can tell the type of its file system".into()),
                false => Ok(None),
            })),
        });
        self.devices.insert(m.st_dev, answer.clone());
        answer
    }
}
/// What stays for one reason stays, also when nobody can tell of another.
fn first(answers: impl IntoIterator<Item = Verdict>) -> Verdict {
    let mut unknown = Ok(None);
    for answer in answers {
        match answer {
            Ok(None) => {}
            Ok(why) => return Ok(why),
            why => unknown = why,
        }
    }
    unknown
}

/// What there is at a name.
enum Met {
    File(bu_sys::Status),
    Dir(bu_sys::Status, File, Vec<OsString>),
    Stays(Verdict),
}
impl Sweep {
    /// Everything in the places that go with an account, or with an owner, what this user
    /// has there and anywhere else on the system.
    pub(super) fn new(root: &Path, owner: Option<u32>, places: &[PathBuf], kept: &mut Kept, policy: &Policy) -> Result<Self> {
        let mut sweep = Self { owner, ..Self::default() };
        let mut left: Vec<_> = places.iter().map(|place| place.strip_prefix(root).unwrap_or(place)).collect();
        if owner.is_some() {
            let mut names: Vec<_> = fs::read_dir(root).map_err(ioerr)?.collect::<io::Result<Vec<_>>>().map_err(ioerr)?;
            names.sort_by_key(fs::DirEntry::file_name);
            for entry in names {
                let name = entry.file_name();
                sweep.search(root, Path::new(&name), kept, policy, &mut |met| left.retain(|place| *place != met))?;
            }
        }
        for place in left {
            sweep.search(root, place, kept, policy, &mut |_| {})?;
        }
        Ok(sweep)
    }

    fn search(
        &mut self,
        root: &Path,
        top: &Path,
        kept: &mut Kept,
        policy: &Policy,
        met: &mut dyn FnMut(&Path),
    ) -> Result<()> {
        let mut open: Vec<Level> = vec![];
        let mut next = Some(top.to_owned());
        loop {
            let name = match next.take().or_else(|| {
                let outer = open.last_mut()?;
                outer.names.pop().map(|name| outer.name.join(name))
            }) {
                Some(name) => name,
                None => match open.pop() {
                    Some(done) => {
                        if let Some(outer) = open.last_mut().filter(|_| !done.goes || !done.whole) {
                            outer.whole = false;
                        }
                        if done.goes {
                            let Level { name, whole, seen, .. } = done;
                            self.files.push(Item { name, is_dir: true, whole, seen });
                        }
                        continue;
                    }
                    None => return Ok(()),
                },
            };
            met(&name);
            let mut look = |entry: &bu_sys::Entry| {
                let m = entry.status()?;
                match kept.rule(root, &name, &m) {
                    Ok(None) if m.is_dir() => {
                        let dir = entry.open_directory()?;
                        let mut names = bu_sys::directory_names(&dir)?;
                        names.sort_by(|one, other| other.cmp(one));
                        Ok(Met::Dir(m, dir, names))
                    }
                    Ok(None) => Ok(Met::File(m)),
                    stays => Ok(Met::Stays(stays)),
                }
            };
            let looked = match open.last() {
                Some(outer) => {
                    let last = name.file_name().map(Path::new).unwrap_or(&name);
                    look(&bu_sys::Entry { parent: Some(&outer.dir), name: last })
                }
                None => way(root, &name).and_then(|(dir, last)| {
                    look(&bu_sys::Entry { parent: Some(&dir), name: Path::new(&last) })
                }),
            };
            match looked {
                // It went by itself.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    let text = format!("Cannot search `/{}': {}.", printed(&name), bu_diag::file_error(&e));
                    if self.owner.is_none() {
                        return Err(Failure::whole(FAILED, format!("fatal: {text}")));
                    }
                    policy.warn(&text);
                    self.unknown += 1;
                    open.iter_mut().for_each(|level| level.whole = false);
                }
                Ok(Met::Stays(why)) => {
                    self.stays(policy, &name, why);
                    // Neither does the directory that has it.
                    open.iter_mut().for_each(|level| level.goes = false);
                }
                Ok(Met::Dir(m, dir, names)) => {
                    let goes = self.goes(&m);
                    open.push(Level { dir, name, names, goes, whole: true, seen: Seen::new(&m) });
                }
                Ok(Met::File(m)) if self.goes(&m) => {
                    self.files.push(Item { name, is_dir: false, whole: true, seen: Seen::new(&m) });
                }
                Ok(Met::File(_)) => open.iter_mut().for_each(|level| level.whole = false),
            }
        }
    }
    fn goes(&self, m: &bu_sys::Status) -> bool {
        self.owner.is_none_or(|owner| owner == m.st_uid)
    }
    /// Say why a file stays.
    fn stays(&mut self, policy: &Policy, name: &Path, why: Verdict) {
        let why = why.map(Option::unwrap_or_default).unwrap_or_else(|why| {
            self.unknown += 1;
            why
        });
        policy.warn(&format!("Not backing up/removing `/{}', {why}.", printed(name)));
    }
    /// Whether a directory goes, or is in one that does.
    pub(super) fn has(&self, root: &Path, dir: &Path) -> bool {
        let inner = |root: PathBuf| fs::canonicalize(dir).ok()?.strip_prefix(root).map(Path::to_owned).ok();
        let inner = fs::canonicalize(root).ok().and_then(inner);
        inner.is_some_and(|dir| self.files.iter().any(|item| item.is_dir && dir.starts_with(&item.name)))
    }

    /// Write an archive of the files, which no directory that goes may have.
    pub(super) fn back_up(&mut self, policy: &Policy, root: &Path, user: &[u8], to: &Path, suffix: &[u8]) -> Result<()> {
        let count = self.files.iter().filter(|item| !item.is_dir).count();
        self.saved = true;
        if self.files.is_empty() {
            return Ok(());
        }
        policy.info(&format!("Backing up {count} files to be removed to {} ...", shown(to.as_os_str().as_bytes())));
        const KINDS: [(&str, &str, &str); 5] = [
            ("gz", "gzip", "--gzip"),
            ("bz2", "bzip2", "--bzip2"),
            ("xz", "xz", "--xz"),
            ("lzma", "lzma", "--lzma"),
            ("zst", "zstd", "--zstd"),
        ];
        let bare = suffix.strip_prefix(b".").unwrap_or(suffix);
        let mut kinds = KINDS.iter().filter(|(end, program, _)| end.as_bytes() == bare && found(program).is_ok());
        let (end, _, option) = kinds.next().unwrap_or_else(|| {
            if bare != b"gz" {
                policy.warn(&format!("Backup suffix {} unavailable, using gzip.", shown(suffix)));
            }
            &KINDS[0]
        });
        let tar = found("tar")?;
        let dest = to.join(path(&[user, b".tar.", end.as_bytes()].concat()));
        let place = shown(dest.as_os_str().as_bytes()).to_string();
        let failed = |why: &str| Failure::whole(FAILED, format!("fatal: Cannot write the backup `{place}': {why}. Exiting."));
        let wrong = |e: io::Error| failed(&bu_diag::file_error(&e));
        // An earlier backup, perhaps of another user with this name, stays as it is.
        let file = bu_sys::Entry { parent: None, name: &dest }.create_new(0o600).map_err(wrong)?;
        let write = || {
            let mut command = Command::new(tar);
            command.arg("--directory").arg(root).args(["--create", "--file=-", option]);
            command.args(["--no-recursion", "--null", "--files-from=-"]);
            // TAR_OPTIONS, and what the programs that compress read, could leave files out.
            command.env_clear();
            clean(&mut command);
            command.stdin(Stdio::piped()).stdout(file.try_clone().map_err(wrong)?);
            let mut child = command.spawn().map_err(wrong)?;
            let mut names = io::BufWriter::new(child.stdin.take().ok_or("missing input of tar")?);
            let mut sent = Ok(());
            for item in &self.files {
                sent = sent.and_then(|()| names.write_all(item.name.as_os_str().as_bytes())).and_then(|()| names.write_all(b"\0"));
            }
            let sent = sent.and_then(|()| names.flush());
            drop(names);
            let status = child.wait().map_err(wrong)?;
            if !status.success() {
                return Err(failed(&format!("tar ended with {status}")));
            }
            sent.and_then(|()| file.sync_all()).map_err(wrong)?;
            // The files go next, so the backup has to be on the disk by now.
            File::open(to).and_then(|dir| dir.sync_all()).map_err(wrong)
        };
        write().inspect_err(|_| {
            let _ = fs::remove_file(&dest);
        })
    }

    /// Remove the files, and the directories that are empty by then. A file that is new,
    /// or that changed after it was found, stays, and so does one that is protected by now.
    pub(super) fn remove(mut self, tool: &str, root: &Path, kept: &mut Kept, policy: &Policy) -> Result<()> {
        let mut failed = 0;
        let mut open: Option<(PathBuf, File)> = None;
        // The last one that stays. If a directory has one, it has this one.
        let mut last_left: Option<PathBuf> = None;
        for Item { name, is_dir, whole, seen } in std::mem::take(&mut self.files) {
            let mut go = || {
                let above = name.parent().unwrap_or(Path::new(""));
                let last = match &open {
                    Some((known, _)) if known == above => name.file_name().unwrap_or_default().to_owned(),
                    _ => {
                        let (dir, last) = way(root, &name)?;
                        open = Some((above.to_owned(), dir));
                        last
                    }
                };
                let entry = bu_sys::Entry { parent: open.as_ref().map(|(_, dir)| dir), name: Path::new(&last) };
                let m = entry.status()?;
                if m.is_dir() != is_dir || !self.goes(&m) {
                    return Err(io::Error::other("it is another file by now"));
                }
                let now = Seen::new(&m);
                // A program can save a file as a new one with the old name, and that can
                // even have the old number.
                if now.file != seen.file || !is_dir && now.text != seen.text {
                    let when = if self.saved { "the backup" } else { "it was found" };
                    return Err(io::Error::other(format!("it changed after {when}")));
                }
                match kept.rule(root, &name, &m) {
                    Ok(None) => entry.remove(is_dir).map(|()| Ok(None)),
                    stays => Ok(stays),
                }
            };
            let known = !whole || last_left.as_ref().is_some_and(|left| left.starts_with(&name));
            match go() {
                Ok(Ok(None)) => {}
                Ok(stays) => {
                    self.stays(policy, &name, stays);
                    last_left = Some(name);
                }
                Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty && known => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    failed += 1;
                    if failed <= 10 {
                        let why = bu_sys::errno::reason(&e);
                        bu_sys::eprintln!("{tool}: cannot remove '/{}': {why}", printed(&name));
                    }
                    last_left = Some(name);
                }
            }
        }
        match failed + self.unknown {
            0 => Ok(()),
            left => Err(Kind::Files.with(format!("the user is gone, and {left} of the files are not"))),
        }
    }
}
/// Remove a file at a place that `find_home` gave, unless it is one that stays.
pub(super) fn unlink(root: &Path, place: &Path, kept: &mut Kept) -> io::Result<Verdict> {
    let name = place.strip_prefix(root).unwrap_or(place);
    let (dir, last) = way(root, name)?;
    let entry = bu_sys::Entry { parent: Some(&dir), name: Path::new(&last) };
    match kept.rule(root, name, &entry.status()?) {
        Ok(None) => entry.remove(false).map(|()| Ok(None)),
        stays => Ok(stays),
    }
}
/// The directory that has a file, reached without a link on the way, and the last part
/// of its name.
fn way(root: &Path, name: &Path) -> io::Result<(File, OsString)> {
    let mut dir = bu_sys::Entry { parent: None, name: root }.pin_directory()?;
    let mut parts: Vec<_> = name.iter().collect();
    let last = parts.pop().unwrap_or_default().to_owned();
    for part in parts {
        dir = bu_sys::Entry { parent: Some(&dir), name: Path::new(part) }.pin_directory_nofollow()?;
    }
    Ok((dir, last))
}
fn printed(name: &Path) -> impl std::fmt::Display + '_ {
    shown(name.as_os_str().as_bytes())
}

#[test]
fn a_file_in_the_place_of_an_old_one_stays() {
    let root = std::env::temp_dir().join(format!("bu-shadow-sweep-{}", std::process::id()));
    let home = root.join("home/tom");
    fs::create_dir_all(&home).unwrap();
    for name in ["old", "saved", "grown"] {
        fs::write(home.join(name), "text").unwrap();
    }
    let none = Args(bu_opt::Parsed::default());
    let policy = Policy::load("deluser", &none, &root, false).unwrap();
    let mut kept = Kept::load(&policy, &root, &[]).unwrap();
    let sweep = Sweep::new(&root, None, &[home.clone()], &mut kept, &policy).unwrap();
    // One program saves a file as a new one, and another adds to the old one.
    fs::write(home.join("new"), "text").unwrap();
    fs::rename(home.join("new"), home.join("saved")).unwrap();
    fs::write(home.join("grown"), "text and more").unwrap();
    assert!(sweep.remove("deluser", &root, &mut kept, &policy).is_err());
    let left = ["old", "saved", "grown"].map(|name| home.join(name).exists());
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(left, [false, true, true]);
}
