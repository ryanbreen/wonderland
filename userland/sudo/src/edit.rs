//! sudo -e and sudoedit: edit copies of files with the caller's own rights, and
//! write back what changed.
//!
//! The files are opened with the target's rights, and the copies with the
//! caller's. A path is walked from the root one directory at a time, relative
//! to the open directory before it, so nothing that moves meanwhile leads
//! anywhere else. In a directory that the caller can write, or that belongs to
//! the caller, a name can be replaced by the caller at any moment, so no link is
//! followed there and no file is edited there.
use super::*;
use bu_sudoers::{editor, Editor};
use bu_sys::{process, Entry, OpenFlags};
use std::{
    collections::VecDeque,
    io::{
        ErrorKind::{QuotaExceeded, StorageFull},
        Read, Seek,
    },
    os::unix::{
        ffi::OsStringExt,
        fs::{fchown, FileExt, MetadataExt, OpenOptionsExt},
    },
    time::SystemTime,
};

/// Where the copies go: the first of these that the caller can write.
const TEMPORARY: [&str; 2] = ["/var/tmp", "/tmp"];
/// A path that leads through more links than this is a loop.
const LINKS: usize = 40;
/// The longest file name.
const LONGEST: usize = 255;

/// Whose rights a step uses.
#[derive(Clone, Copy)]
enum As {
    Caller,
    Target,
}

/// Why a file is not opened.
enum Bar {
    /// It is a symbolic link.
    Link,
    /// The caller can change its directory.
    Writable,
    /// The caller can write none of the directories for the copies.
    Nowhere,
    /// It is a directory, a device, or the like.
    Kind,
    /// Someone else changed it during the edit.
    Changed,
    Failed(io::Error),
}
impl From<io::Error> for Bar {
    fn from(e: io::Error) -> Self {
        Self::Failed(e)
    }
}
impl Bar {
    fn text(&self) -> String {
        match self {
            Self::Link => "editing symbolic links is not permitted".into(),
            Self::Writable => "editing files in a writable directory is not permitted".into(),
            Self::Nowhere => "no writable temporary directory found".into(),
            Self::Kind => "not a regular file".into(),
            Self::Changed => "the file has changed since the edit began".into(),
            Self::Failed(e) => bu_diag::file_error(e),
        }
    }
}

/// What tells one state of a file from another.
#[derive(PartialEq, Eq)]
struct State {
    file: (u64, u64),
    size: u64,
    modified: (i64, i64),
}
impl State {
    fn of(file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            file: (meta.dev(), meta.ino()),
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
        })
    }
}

/// One file and the copy of it that the editor gets.
struct Draft {
    path: PathBuf,
    /// The file as it was copied, unless it did not exist.
    old: Option<State>,
    copy: PathBuf,
    /// The copy before the edit.
    first: State,
}

/// Where a file is: its open directory, the path of that without a link, and
/// the name there.
struct Spot {
    directory: File,
    above: PathBuf,
    name: OsString,
}
impl Spot {
    fn entry(&self) -> Entry<'_> {
        Entry {
            parent: Some(&self.directory),
            name: Path::new(&self.name),
        }
    }
    fn path(&self) -> PathBuf {
        self.above.join(&self.name)
    }
}

/// A copy of what a file holds, or is to hold, while sudoedit writes into it.
struct Spare {
    file: File,
    spot: Spot,
}

struct Work<'a> {
    /// With the IDs and the groups that this process started with.
    caller: Account,
    target: &'a Account,
    /// Whether directories that the caller can change are a bar.
    check: bool,
    follow: bool,
    /// For files that did not exist.
    umask: u32,
}

/// Take a user's rights for opening files, and with `whole` also the real IDs,
/// which access(2) goes by. The saved ID stays root's.
fn switch(account: Option<&Account>, whole: bool) -> io::Result<()> {
    process::setresuid(0, 0, 0)?;
    let Some(account) = account else {
        process::setgroups(&[])?;
        return process::setresgid(0, 0, 0);
    };
    let real = |id: u32| if whole { id } else { 0 };
    process::setgroups(&account.groups)?;
    process::setresgid(real(account.gid), account.gid, 0)?;
    process::setresuid(real(account.uid), account.uid, 0)
}

impl Work<'_> {
    /// Do something with a user's rights. When these cannot be taken, or given
    /// back, nothing goes on.
    fn with<T>(&self, whose: As, work: impl FnOnce() -> T) -> T {
        let changed = |done: io::Result<()>| {
            if let Err(e) = done {
                std::process::exit(
                    fail(&[b"change identity: ", bu_diag::file_error(&e).as_bytes()]).into(),
                );
            }
        };
        changed(match whose {
            As::Caller => switch(Some(&self.caller), true),
            // The caller may signal a process with the caller's real user ID.
            As::Target => switch(Some(self.target), false),
        });
        let done = work();
        changed(switch(None, false));
        done
    }

    /// Whether the caller can change what is in a directory. The owner of one can
    /// always take the right to, whatever its mode says now.
    fn caller_can_change(&self, directory: &File) -> bool {
        let here = Entry {
            parent: Some(directory),
            name: Path::new("."),
        };
        let owner = || directory.metadata().map(|meta| meta.uid());
        self.check
            && self.caller.uid != 0
            && (owner().map_or(true, |uid| uid == self.caller.uid)
                || self.with(As::Caller, || here.is_writable()))
    }

    /// Find the directory of a file and its name there. Links are read here
    /// and not by the system, so that their targets get the same checks.
    fn locate(&self, path: &Path) -> Result<Spot, Bar> {
        let split = |text: &OsStr| {
            let mut parts: Vec<OsString> = text
                .as_bytes()
                .split(|&b| b == b'/')
                .filter(|part| !part.is_empty() && part != b".")
                .map(|part| OsStr::from_bytes(part).to_owned())
                .collect();
            // Such a name is that of a directory.
            if text.as_bytes().ends_with(b"/") || text.as_bytes().ends_with(b"/.") {
                parts.push(".".into());
            }
            parts
        };
        let start = || {
            Entry {
                parent: None,
                name: Path::new("/"),
            }
            .pin_directory()
        };
        let mut directory = self.with(As::Target, start)?;
        let mut above = PathBuf::from("/");
        let mut parts = VecDeque::from(split(path.as_os_str()));
        let mut links = 0;
        loop {
            let name = parts.pop_front().unwrap_or_else(|| ".".into());
            let entry = Entry {
                parent: Some(&directory),
                name: Path::new(&name),
            };
            let last = parts.is_empty();
            // The name itself can be a link as well, so this comes first.
            if last && self.caller_can_change(&directory) {
                return Err(Bar::Writable);
            }
            let link = match self.with(As::Target, || entry.status()) {
                Ok(status) => status.is_symlink(),
                Err(e) if last && e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.into()),
            };
            if link {
                links += 1;
                if last && (!self.follow || links > LINKS) {
                    return Err(Bar::Link);
                }
                if links > LINKS {
                    return Err(io::Error::from_raw_os_error(bu_sys::errno::ELOOP).into());
                }
                if !last && self.caller_can_change(&directory) {
                    return Err(io::Error::from_raw_os_error(ENOTDIR).into());
                }
                let to = self.with(As::Target, || entry.read_link(4096))?;
                let to = OsString::from_vec(to);
                if to.as_bytes().starts_with(b"/") {
                    directory = self.with(As::Target, start)?;
                    above = "/".into();
                }
                for part in split(&to).into_iter().rev() {
                    parts.push_front(part);
                }
            } else if last {
                return Ok(Spot {
                    directory,
                    above,
                    name,
                });
            } else {
                let next = self.with(As::Target, || entry.pin_directory_nofollow())?;
                directory = next;
                above.push(&name);
            }
        }
    }

    /// Copy a file for the editor. One that does not exist gets an empty copy.
    fn draft(&self, path: &Path) -> Result<Draft, Bar> {
        let spot = self.locate(path)?;
        let entry = spot.entry();
        let old = self.with(As::Target, || {
            match entry.status() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
                Ok(status) if !status.is_file() => return Err(Bar::Kind),
                Ok(_) => {}
            }
            let file = entry.open_read_nofollow()?;
            if !file.metadata()?.is_file() {
                return Err(Bar::Kind);
            }
            Ok(Some(file))
        })?;
        let state = old.as_ref().map(State::of).transpose()?;
        let made = self.with(As::Caller, || temporary(path))?;
        let (copy, mut file) = made.ok_or(Bar::Nowhere)?;
        let filled = old
            .map_or(Ok(0), |mut old| io::copy(&mut old, &mut file))
            // The editor's first write may come within the same tick of the
            // clock as this one. It always changes a time that is past.
            .and_then(|_| file.set_modified(SystemTime::now() - Duration::from_secs(1)))
            .and_then(|()| State::of(&file));
        match filled {
            Ok(first) => Ok(Draft {
                path: path.into(),
                old: state,
                copy,
                first,
            }),
            Err(e) => {
                self.discard(&copy);
                Err(e.into())
            }
        }
    }
    fn discard(&self, copy: &Path) {
        let _ = self.with(As::Caller, || fs::remove_file(copy));
    }

    /// Run the editor on the copies, as the caller, and wait for it. A log also
    /// has what goes over the terminal, so the editor gets one of its own then.
    fn run(&self, editor: &Editor, drafts: &[Draft], start: &Start) -> io::Result<job::Outcome> {
        let mut args = editor.args.clone();
        args.extend(drafts.iter().map(|draft| draft.copy.clone().into()));
        let start = Start {
            account: &self.caller,
            file: editor.path.clone().into(),
            arg0: editor.name.clone(),
            args,
            env: std::env::vars_os().collect(),
            ..*start
        };
        match job::terminal().filter(|_| start.tape.is_some()) {
            Some(tty) => job::follow(&start, tty, true),
            None => {
                let run = |taps| start.run(Session::Taped(taps));
                wait::stand_by(run, start.timeout, start.tape)
            }
        }
    }

    /// Write a copy back if the editor changed it, and if it is `whole`. The
    /// answer is whether that went as it should.
    fn install(&self, draft: &Draft, whole: bool) -> bool {
        let path = draft.path.as_os_str().as_bytes();
        let open = || {
            let copy = Entry {
                parent: None,
                name: &draft.copy,
            };
            let copy = copy.open_read_nofollow()?;
            let meta = copy.metadata()?;
            // Anyone can make a file of a name that is free again.
            if !meta.is_file() || meta.uid() != self.caller.uid {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(copy)
        };
        let failed = |e: &io::Error| {
            say(&[
                draft.copy.as_os_str().as_bytes(),
                b": ",
                bu_diag::file_error(e).as_bytes(),
            ]);
            fail(&[path, b" left unmodified"]);
            false
        };
        let (mut copy, now) = match self.with(As::Caller, open).and_then(|copy| {
            let now = State::of(&copy)?;
            Ok((copy, now))
        }) {
            Ok(copy) => copy,
            Err(e) => return failed(&e),
        };
        if (now.size, now.modified) == (draft.first.size, draft.first.modified) {
            say(&[path, b" unchanged"]);
            self.discard(&draft.copy);
            return true;
        }
        if !whole {
            say(&[path, b" left unmodified"]);
            self.keep(draft);
            return false;
        }
        if now.size == 0 && draft.old.as_ref().is_some_and(|old| old.size > 0) && !confirmed(path) {
            say(&[b"not overwriting ", path]);
            self.discard(&draft.copy);
            return true;
        }
        // From here to the end nobody stops this between two writes.
        let mask = input::all_signals().block();
        let written = self.write(draft, &mut copy, now.size);
        if let Ok(mask) = mask {
            let _ = mask.restore();
        }
        if let Err(bar) = &written {
            say(&[b"unable to write to ", path, b": ", bar.text().as_bytes()]);
            self.keep(draft);
            return false;
        }
        self.discard(&draft.copy);
        true
    }
    fn keep(&self, draft: &Draft) {
        say(&[
            b"contents of edit session left in ",
            draft.copy.as_os_str().as_bytes(),
        ]);
    }

    /// Write into the file itself, which keeps its owner, mode, and other
    /// names. Any write can run out of room, on a file system that copies on
    /// write even one that makes nothing longer. So the old contents and the new
    /// ones go to files next to it first. Without room for them the file stays as
    /// it is, and later the old ones can be put back.
    fn write(&self, draft: &Draft, copy: &mut File, size: u64) -> Result<(), Bar> {
        let spot = self.locate(&draft.path)?;
        let entry = spot.entry();
        let Some(old) = &draft.old else {
            let mask = bu_sys::replace_umask(self.umask);
            let made = self.with(As::Target, || entry.create_new(0o644));
            bu_sys::replace_umask(mask);
            let file = made?;
            let written = overwrite(&file, copy, size);
            if written.is_err() {
                let _ = self.with(As::Target, || entry.remove(false));
            }
            written?;
            return self.still_leads(&draft.path, State::of(&file)?.file);
        };
        let file = self.with(As::Target, || entry.open_write_nofollow())?;
        let source = self.with(As::Target, || entry.open_read_nofollow())?;
        if State::of(&file)? != *old || State::of(&source)? != *old {
            return Err(Bar::Changed);
        }
        if old.size == 0 {
            // There is nothing to lose. The files of /proc look like that.
            let written = self.with(As::Target, || overwrite(&file, copy, size));
            if written.is_err() {
                let _ = file.set_len(0);
            }
            written?;
            return self.still_leads(&draft.path, old.file);
        }
        let here = |from: &File, size| {
            self.with(As::Target, || {
                let directory = spot.directory.try_clone()?;
                spare(from, size, directory, &spot.above, &spot.name)
            })
        };
        let (saved, new) = match here(&source, old.size) {
            Ok(saved) => match here(copy, size) {
                Ok(new) => (saved, Some(new)),
                Err(e) => {
                    self.forget(saved);
                    return Err(e.into());
                }
            },
            Err(e) if matches!(e.kind(), StorageFull | QuotaExceeded) => return Err(e.into()),
            // The target cannot make files there.
            Err(_) => (self.elsewhere(&source, old.size, &spot.name)?, None),
        };
        // Making those takes a while, and somebody else can have saved the file
        // meanwhile, in place or as a new one with its name. The walk takes a while
        // too, so the look at the file itself is the last thing before the write.
        let current = self.still_leads(&draft.path, old.file).and_then(|()| {
            let now = State::of(&file)?;
            (now == *old).then_some(()).ok_or(Bar::Changed)
        });
        if current.is_err() {
            new.into_iter().for_each(|new| self.forget(new));
            self.forget(saved);
            return current;
        }
        // Within one file system, such a copy can share the room with its source.
        let from = new.as_ref().map_or(&*copy, |new| &new.file);
        let written = self.with(As::Target, || overwrite(&file, from, size));
        let beside = new.is_some();
        new.into_iter().for_each(|new| self.forget(new));
        if written.is_err() {
            self.restore(saved, beside, (&file, &source), old.size, &spot);
            return Ok(written?);
        }
        self.forget(saved);
        self.still_leads(&draft.path, old.file)
    }

    /// Whether a path leads to this file. Another file can have taken its name, or
    /// another directory that of one above it, and then nobody who opens the path sees
    /// what the editor saved. So the way starts at the root once more.
    fn still_leads(&self, path: &Path, file: (u64, u64)) -> Result<(), Bar> {
        let spot = self.locate(path).map_err(|_| Bar::Changed)?;
        match self.with(As::Target, || spot.entry().status()) {
            Ok(named) if (named.st_dev, named.st_ino) == file => Ok(()),
            _ => Err(Bar::Changed),
        }
    }

    /// Save the old contents of a file in the first of the usual places that will
    /// do.
    fn elsewhere(&self, from: &File, size: u64, name: &OsStr) -> io::Result<Spare> {
        let mut why = io::Error::from(io::ErrorKind::NotFound);
        for place in TEMPORARY.map(Path::new) {
            let place_entry = Entry {
                parent: None,
                name: place,
            };
            let made = self.with(As::Target, || {
                spare(from, size, place_entry.pin_directory()?, place, name)
            });
            match made {
                Ok(saved) => return Ok(saved),
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    /// Give a file, which is open for writing and for reading, its old contents back
    /// after a write that failed. If there is no room for them in the file itself, the
    /// saved ones from `beside` it take its place.
    fn restore(
        &self,
        saved: Spare,
        beside: bool,
        (file, now): (&File, &File),
        size: u64,
        spot: &Spot,
    ) {
        // What is in the file now can take up the room that they need.
        let anew = || {
            file.set_len(0)?;
            file.sync_all()?;
            overwrite(file, &saved.file, size)
        };
        let back = self.with(As::Target, || mend(file, now, &saved.file, size)).is_ok()
            || self.with(As::Target, anew).is_ok();
        if back {
            return self.forget(saved);
        }
        let replace = || -> io::Result<bool> {
            if !beside {
                return Err(io::ErrorKind::CrossesDevices.into());
            }
            let meta = file.metadata()?;
            fchown(&saved.file, Some(meta.uid()), Some(meta.gid()))?;
            let mode = fs::Permissions::from_mode(meta.mode() & 0o7777);
            saved.file.set_permissions(mode)?;
            saved.file.sync_all()?;
            self.with(As::Target, || saved.spot.entry().rename(&spot.entry()))?;
            Ok(meta.nlink() > 1)
        };
        let path = spot.path();
        let path = path.as_os_str().as_bytes();
        match replace() {
            Ok(false) => say(&[path, b" has its old contents, in a new file"]),
            Ok(true) => say(&[
                path,
                b" has its old contents, in a new file, and its other names have damaged ones",
            ]),
            Err(_) => say(&[
                path,
                b" is damaged, and its old contents are in ",
                saved.spot.path().as_os_str().as_bytes(),
            ]),
        }
    }
    fn forget(&self, spare: Spare) {
        if let Err(e) = self.with(As::Target, || spare.spot.entry().remove(false)) {
            say(&[
                b"unable to remove ",
                spare.spot.path().as_os_str().as_bytes(),
                b": ",
                bu_diag::file_error(&e).as_bytes(),
            ]);
        }
    }
}

/// ENOTDIR in errno(3), on every system here.
const ENOTDIR: i32 = 20;

/// Give a file the first `size` bytes of another one. Fewer are an error.
fn overwrite(mut file: &File, mut from: &File, size: u64) -> io::Result<()> {
    from.rewind()?;
    file.rewind()?;
    if io::copy(&mut from.take(size), &mut file)? < size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if file.metadata()?.len() > size {
        file.set_len(size)?;
    }
    file.sync_all()
}

/// Write the blocks of a file that are not as they were in `saved`. A block that the
/// file never had, which reads as zeros, needs no room then.
fn mend(file: &File, now: &File, saved: &File, size: u64) -> io::Result<()> {
    const BLOCK: usize = 4096;
    file.set_len(size)?;
    let (mut was, mut is) = (vec![0; 64 * BLOCK], vec![0; 64 * BLOCK]);
    let mut at = 0;
    while at < size {
        let part = was.len().min(usize::try_from(size - at).unwrap_or(usize::MAX));
        saved.read_exact_at(&mut was[..part], at)?;
        now.read_exact_at(&mut is[..part], at)?;
        for (was, is) in was[..part].chunks(BLOCK).zip(is.chunks(BLOCK)) {
            if was != &is[..was.len()] {
                file.write_all_at(was, at)?;
            }
            at += was.len() as u64;
        }
    }
    file.sync_all()
}

/// Make a copy in a directory that is named after a file.
fn spare(from: &File, size: u64, directory: File, above: &Path, name: &OsStr) -> io::Result<Spare> {
    // Programs that read every file of a directory, or each with a certain
    // extension, leave out a name like this one.
    let name = name.as_bytes();
    let name = &name[..name.len().min(LONGEST - 10)];
    let spot = Spot {
        directory,
        above: above.into(),
        name: OsString::from_vec([b".", name, b".", &random()?[..]].concat()),
    };
    let entry = spot.entry();
    let made = entry.create_new(0o600)?;
    match overwrite(&made, from, size).and_then(|()| entry.open_read_nofollow()) {
        Ok(file) => Ok(Spare { file, spot }),
        Err(e) => {
            let _ = entry.remove(false);
            Err(e)
        }
    }
}

/// What makes a new name one that nobody has guessed.
fn random() -> io::Result<[u8; 8]> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut random = [0; 8];
    bu_sys::random_bytes(&mut random)?;
    Ok(random.map(|byte| LETTERS[usize::from(byte) % LETTERS.len()]))
}

/// Make a new file named after another one, as whoever calls this. The random
/// part comes before the extension, which tells editors what the text is.
fn temporary(path: &Path) -> io::Result<Option<(PathBuf, File)>> {
    let name = path.file_name().unwrap_or(OsStr::new("file")).as_bytes();
    let dot = name.iter().rposition(|&b| b == b'.').filter(|&at| at > 0);
    let (stem, end) = name.split_at(dot.unwrap_or(name.len()));
    let end = Some(end)
        .filter(|end| end.len() < LONGEST / 2)
        .unwrap_or_default();
    let stem = &stem[..stem.len().min(LONGEST - end.len() - 9)];
    let dot: &[u8] = if dot.is_some() { b"" } else { b"." };
    for directory in TEMPORARY {
        for _ in 0..100 {
            let name = OsString::from_vec([stem, dot, &random()?, end].concat());
            let path = Path::new(directory).join(name);
            let mut options = File::options();
            options.read(true).write(true).create_new(true).mode(0o600);
            match options.custom_flags(OpenFlags::NOFOLLOW as i32).open(&path) {
                Ok(file) => return Ok(Some((path, file))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => break,
            }
        }
    }
    Ok(None)
}

/// Ask before a file loses all that it holds.
fn confirmed(path: &[u8]) -> bool {
    let question = [
        name().as_bytes(),
        b": truncate ",
        path,
        b" to zero bytes? (y/n) [n] ",
    ];
    let _ = io::stderr().lock().write_all(&question.concat());
    let stdin = io::stdin();
    let line = Input::new(stdin.as_fd(), None, &[]).secret_line();
    line.is_ok_and(|line| matches!(line.0.first(), Some(b'y' | b'Y')))
}

const OUTSIDE: &[u8] = b"files in another root directory";
const ELSEWHERE: &[u8] = b"files in another root directory cannot be edited";

impl Call<'_> {
    pub fn edit(&mut self, db: &Database, umask: u32) -> Result<u8, u8> {
        // The rules see absolute names. Nothing else in them changes.
        let here = std::env::current_dir().ok();
        let mut files = Vec::new();
        for file in &self.request.command {
            files.push(match &here {
                _ if file.as_bytes().starts_with(b"/") => file.clone(),
                Some(here) => here.join(file).into_os_string(),
                None => return Err(fail(&[b"the current directory is unknown"])),
            });
        }
        let task = Task::Edit(&files);
        let (mut target, group) = self.target(db, Some(task))?;
        let command = [&["sudoedit".into()], &files[..]].concat();
        self.record(&target, group.as_ref(), command);
        self.settle(db, &target, Some(task))?;
        let permit = self.permit(db, &target, group.as_ref(), task, None)?;
        self.check_shell(&target.account)?;
        let root = permit.root.as_ref().or(self.defaults.runchroot.as_ref());
        if self.defaults.unrooted || root.is_some_and(|root| root != b"*") {
            return Err(self.refuse_as("root-directory", Matter::Other, OUTSIDE, &[ELSEWHERE]));
        }

        // The editor runs for the caller, but in a session of the target's.
        let rules = Rules::read(name(), &target.account);
        if rules.root().is_some() {
            return Err(self.refuse_as("root-directory", Matter::Other, OUTSIDE, &[ELSEWHERE]));
        }

        let mut caller = self.caller.account.clone();
        caller.gid = bu_sys::real_gid();
        caller.groups = session::groups();
        let umask = self.umask(umask);
        let whole = group.clone();
        self.regroup(&mut target.account, group);
        let work = Work {
            caller,
            target: &target.account,
            check: self.defaults.sudoedit_checkdir,
            follow: permit.follow,
            umask,
        };
        let editor = work.with(As::Caller, || self.editor())?;
        let command = [
            &[editor.path.clone().into()],
            &editor.args[..],
            &["--".into()],
            &files[..],
        ]
        .concat();
        self.record(&target, whole.as_ref(), command);
        self.close()?;
        let words = [
            &[editor.name.clone()],
            &editor.args[..],
            &["--".into()],
            &files[..],
        ]
        .concat();
        let env: launch::Env = std::env::vars_os().collect();
        let scene = tape::Scene {
            target: &target,
            group: whole.as_ref(),
            path: &editor.path,
            words: &words,
            env: &env,
        };
        let tape = self.tape(db, &permit, &scene)?;
        // Nothing follows in the log of an editor that does not start.
        let over = |status| {
            self.untape(tape.as_deref());
            status
        };
        self.allowed().map_err(over)?;
        let governed = pam::governs();
        if !governed {
            launch::admit(name(), &rules).map_err(over)?;
        }

        let mut drafts = Vec::new();
        for file in &files {
            match work.draft(Path::new(file)) {
                Ok(draft) => drafts.push(draft),
                Err(Bar::Nowhere) => return Err(over(fail(&[Bar::Nowhere.text().as_bytes()]))),
                Err(bar) => say(&[file.as_bytes(), b": ", bar.text().as_bytes()]),
            }
        }
        if drafts.is_empty() {
            return Ok(over(1));
        }
        // The editor has the caller's groups, whatever the modules give the target.
        let (mut account, mut umask, mut limits) = (target.account.clone(), umask, self.limits.clone());
        let opened = self.begin(&mut account, &mut umask, &mut limits).map_err(over)?;
        let start = Start {
            name: name(),
            account: &work.caller,
            umask,
            limits: &limits,
            rules: Some(&rules).filter(|_| !governed),
            opened: opened.as_ref().map(|opened| opened as _),
            ceilings: &self.ceilings(),
            root: None,
            enter_home: false,
            directory: None,
            timeout: self.timeout(&permit),
            env: Default::default(),
            file: OsString::new(),
            arg0: OsString::new(),
            args: Vec::new(),
            greet: None,
            noexec: permit.noexec,
            open: None,
            shell_scripts: true,
            tape: tape.as_ref(),
            ended: None,
        };
        let ran = work.run(&editor, &drafts, &start);
        self.untape(tape.as_deref());
        if let Some(opened) = &opened {
            opened.close();
            // What follows can be ended, as without a session.
            let _ = opened.mask().restore();
        }
        let job::Outcome { end, told, late, lost } = ran.map_err(|e| {
            let status = fail(&[b"run the editor: ", bu_diag::file_error(&e).as_bytes()]);
            // The editor may have saved something before that.
            for draft in &drafts {
                work.install(draft, false);
            }
            status
        })?;
        // An editor that a signal ended, maybe one of its own as at the limit
        // for the size of a file, can have written half of a copy. A shell
        // tells it by a status above 128. One that was told to end can do the
        // same, and then end with any status.
        let whole = told.is_none() && !late && end.is_ok_and(|code| code <= 128);
        let mut good = lost.is_none();
        if let Some(why) = lost {
            say(&[why.as_bytes()]);
        }
        for draft in &drafts {
            good &= work.install(draft, whole);
        }
        self.tell(Matter::Ended(end), None);
        match (end, told) {
            (_, Some(sig)) | (Err(sig), None) => input::die(sig),
            (Ok(0), None) => Ok(u8::from(!good)),
            (Ok(code), None) => Ok(code),
        }
    }

    /// The caller's editor, or else the first one of the policy that exists.
    fn editor(&self) -> Result<Editor, u8> {
        let search = std::env::var_os("PATH").unwrap_or_else(|| env::search_path(&self.defaults));
        for value in editor::VARIABLES.iter().filter_map(std::env::var_os) {
            let Some(editor) = Editor::named(&value, &search) else {
                continue;
            };
            if editor.args.iter().any(|arg| arg == "--") {
                say(&[b"ignoring editor: ", value.as_bytes()]);
                return Err(fail(&[b"editor arguments may not contain \"--\""]));
            }
            return Ok(editor);
        }
        let setting = &self.defaults.editor;
        Editor::listed(setting).ok_or_else(|| fail(&[setting, b": command not found"]))
    }
}
