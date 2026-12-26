//! The files that deluser(8) removes one by one, and the backup of what it removes.
//!
//! The list is made while the account is still there, and the files go once it is
//! gone. Each one is addressed from the open directory that has it, and no link is
//! followed on the way, so nobody can put another file in the place of one.
use super::policy::{clean, found, Policy};
use super::*;
use bu_pcre::Regex;
use std::fs::File;
use std::process::{Command, Stdio};

const FAILED: u8 = 82;

#[derive(Default)]
pub(super) struct Sweep {
    /// What is in a directory comes before it.
    files: Vec<Item>,
    /// Only what this user owns goes.
    owner: Option<u32>,
    /// Whether an archive has the files, so that only what it has may go.
    saved: bool,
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
/// What stays, whoever owns it.
pub(super) struct Kept {
    patterns: Vec<(String, Regex)>,
    /// The places of the file systems that are not searched.
    mounts: Vec<PathBuf>,
    /// Whether the administrator chose the patterns. The usual ones protect the
    /// directories at the top, but not a home or a mailbox below one of them.
    chosen: bool,
    /// The places of the account that stay, below the root directory, and why.
    places: Vec<(PathBuf, String)>,
}
impl Kept {
    /// NO_DEL_PATHS, and for a search of the whole system EXCLUDE_FSTYPES.
    pub(super) fn load(policy: &Policy, everywhere: bool) -> Result<Self> {
        let mut mounts = vec![];
        if everywhere {
            let kinds = policy.pattern("EXCLUDE_FSTYPES")?;
            for (place, kind) in ac::mounted()? {
                if kinds.is_match_bytes(&kind).map_err(|why| policy.wrong("EXCLUDE_FSTYPES", why))? {
                    mounts.push(place);
                }
            }
        }
        Ok(Self { patterns: policy.protected()?, mounts, chosen: policy.sets("NO_DEL_PATHS"), places: vec![] })
    }
    /// Which places of an account go. Each comes with the name that the account has for
    /// it, which can lead there by a link. One stays with a directory that has it, and
    /// under either name.
    pub(super) fn allow(&mut self, root: &Path, places: Vec<(PathBuf, PathBuf)>, policy: &Policy) -> Vec<PathBuf> {
        let mut go = vec![];
        for (place, name) in places {
            let inner = place.strip_prefix(root).unwrap_or(&place).to_owned();
            let name = name.strip_prefix("/").unwrap_or(&name);
            let stays = [inner.as_path(), name].into_iter().find_map(|name| {
                let above = name.ancestors().skip(1).filter(|dir| !dir.as_os_str().is_empty());
                let above = above.into_iter().find_map(|dir| {
                    let why = if self.chosen { self.why(root, dir) } else { self.mounted(root, dir) };
                    why.map(|why| format!("because of `/{}': {why}", printed(dir)))
                });
                above.or_else(|| self.why(root, name))
            });
            match stays {
                Some(why) => {
                    policy.warn(&format!("Not backing up/removing `/{}', {why}.", printed(&inner)));
                    self.places.push((inner, why));
                }
                None => go.push(place),
            }
        }
        go
    }
    fn mounted(&self, root: &Path, name: &Path) -> Option<String> {
        self.mounts.iter().any(|place| *place == root.join(name)).then(|| "it is a mount point".into())
    }
    /// Why this path stays, with all that is in it.
    fn why(&self, root: &Path, name: &Path) -> Option<String> {
        let place = self.places.iter().find(|(place, _)| place == name).map(|(_, why)| why.clone());
        if let Some(why) = place.or_else(|| self.mounted(root, name)) {
            return Some(why);
        }
        let name = [b"/", name.as_os_str().as_bytes()].concat();
        // A pattern that takes too long protects the path as well.
        let mut known = self.patterns.iter().filter(|(_, regex)| regex.is_match_bytes(&name).unwrap_or(true));
        known.next().map(|(text, _)| format!("it matches {text}"))
    }
}

impl Sweep {
    /// Everything in the places that go with an account.
    pub(super) fn of(root: &Path, places: &[PathBuf], kept: Option<&Kept>, policy: &Policy) -> Result<Self> {
        let mut sweep = Self::default();
        for place in places {
            let name = place.strip_prefix(root).unwrap_or(place);
            sweep.search(root, name, kept, policy, &mut |_| {})?;
        }
        Ok(sweep)
    }
    /// What a user owns, anywhere on the system and in the places of the account.
    pub(super) fn owned(root: &Path, uid: u32, places: &[PathBuf], kept: &Kept, policy: &Policy) -> Result<Self> {
        let mut sweep = Self { owner: Some(uid), ..Self::default() };
        let mut left: Vec<_> = places.iter().map(|place| place.strip_prefix(root).unwrap_or(place)).collect();
        let mut names: Vec<_> = fs::read_dir(root).map_err(ioerr)?.collect::<io::Result<Vec<_>>>().map_err(ioerr)?;
        names.sort_by_key(fs::DirEntry::file_name);
        for entry in names {
            let name = entry.file_name();
            sweep.search(root, Path::new(&name), Some(kept), policy, &mut |met| left.retain(|place| *place != met))?;
        }
        for place in left {
            sweep.search(root, place, Some(kept), policy, &mut |_| {})?;
        }
        Ok(sweep)
    }

    fn search(
        &mut self,
        root: &Path,
        top: &Path,
        kept: Option<&Kept>,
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
            if let Some(why) = kept.and_then(|kept| kept.why(root, &name)) {
                policy.warn(&format!("Not backing up/removing `/{}', {why}.", printed(&name)));
                // Neither does the directory that has it.
                open.iter_mut().for_each(|level| level.goes = false);
                continue;
            }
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
                    open.iter_mut().for_each(|level| level.whole = false);
                }
                Ok((m, inner)) => {
                    let goes = self.owner.is_none_or(|owner| owner == m.st_uid);
                    let seen = Seen::new(&m);
                    match inner {
                        Some((dir, names)) => open.push(Level { dir, name, names, goes, whole: true, seen }),
                        None if goes => self.files.push(Item { name, is_dir: false, whole: true, seen }),
                        None => open.iter_mut().for_each(|level| level.whole = false),
                    }
                }
            }
        }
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
    /// or that changed after the backup, stays.
    pub(super) fn remove(&self, tool: &str, root: &Path) -> Result<()> {
        let mut failed = 0;
        let mut open: Option<(PathBuf, File)> = None;
        // The last one that stays. If a directory has one, it has this one.
        let mut last_left: Option<&Path> = None;
        for Item { name, is_dir, whole, seen } in &self.files {
            let mut go = || {
                let above = name.parent().unwrap_or(Path::new(""));
                let last = match &open {
                    Some((known, _)) if known == above => name.file_name().unwrap_or_default().to_owned(),
                    _ => {
                        let (dir, last) = way(root, name)?;
                        open = Some((above.to_owned(), dir));
                        last
                    }
                };
                let entry = bu_sys::Entry { parent: open.as_ref().map(|(_, dir)| dir), name: Path::new(&last) };
                let m = entry.status()?;
                if m.is_dir() != *is_dir || self.owner.is_some_and(|owner| owner != m.st_uid) {
                    return Err(io::Error::other("it is another file by now"));
                }
                let now = Seen::new(&m);
                if self.saved && (now.file != seen.file || !is_dir && now.text != seen.text) {
                    return Err(io::Error::other("it changed after the backup"));
                }
                entry.remove(*is_dir)
            };
            let known = !whole || last_left.is_some_and(|left| left.starts_with(name));
            match go() {
                Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty && known => {}
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    failed += 1;
                    last_left = Some(name);
                    if failed <= 10 {
                        let why = bu_sys::errno::reason(&e);
                        bu_sys::eprintln!("{tool}: cannot remove '/{}': {why}", printed(name));
                    }
                }
                _ => {}
            }
        }
        match failed {
            0 => Ok(()),
            _ => Err(Kind::Files.with(format!("the user is gone, and {failed} of the files are not"))),
        }
    }
}
/// Remove a file at a place that `find_home` gave.
pub(super) fn unlink(root: &Path, place: &Path) -> io::Result<()> {
    let (dir, last) = way(root, place.strip_prefix(root).unwrap_or(place))?;
    bu_sys::Entry { parent: Some(&dir), name: Path::new(&last) }.remove(false)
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
/// What an entry is, and if it is a directory, that and its names.
fn look(entry: &bu_sys::Entry) -> io::Result<(bu_sys::Status, Option<(File, Vec<OsString>)>)> {
    let m = entry.status()?;
    if !m.is_dir() {
        return Ok((m, None));
    }
    let dir = entry.open_directory()?;
    let mut names = bu_sys::directory_names(&dir)?;
    names.sort_by(|one, other| other.cmp(one));
    Ok((m, Some((dir, names))))
}
fn printed(name: &Path) -> impl std::fmt::Display + '_ {
    shown(name.as_os_str().as_bytes())
}
