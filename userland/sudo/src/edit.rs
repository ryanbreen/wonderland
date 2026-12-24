//! sudo -e and sudoedit: edit copies of files with the caller's own rights, and
//! write back what changed.
//!
//! The files are opened with the target's rights, and the copies with the
//! caller's. A path is walked from the root one directory at a time, relative
//! to the open directory before it, so nothing that moves meanwhile leads
//! anywhere else. In a directory that the caller can write, a name can be
//! replaced by the caller at any moment, so no link is followed there and no
//! file is edited there.
use super::*;
use bu_sudoers::{editor, Editor};
use bu_sys::{process, Entry, OpenFlags};
use std::{
    collections::VecDeque,
    io::{Read, Seek, SeekFrom},
    os::unix::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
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
    /// The caller can write its directory.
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

struct Work<'a> {
    /// With the IDs and the groups that this process started with.
    caller: Account,
    target: &'a Account,
    /// Whether directories that the caller can write are a bar.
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
                std::process::exit(fail(&[b"change identity: ", e.to_string().as_bytes()]).into());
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

    fn caller_can_write(&self, directory: &File) -> bool {
        let here = Entry {
            parent: Some(directory),
            name: Path::new("."),
        };
        self.check && self.caller.uid != 0 && self.with(As::Caller, || here.is_writable())
    }

    /// Find the directory of a file and its name there. Links are read here
    /// and not by the system, so that their targets get the same checks.
    fn locate(&self, path: &Path) -> Result<(File, OsString), Bar> {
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
            if last && self.caller_can_write(&directory) {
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
                if !last && self.caller_can_write(&directory) {
                    return Err(io::Error::from_raw_os_error(ENOTDIR).into());
                }
                let to = self.with(As::Target, || entry.read_link(4096))?;
                let to = OsString::from_vec(to);
                if to.as_bytes().starts_with(b"/") {
                    directory = self.with(As::Target, start)?;
                }
                for part in split(&to).into_iter().rev() {
                    parts.push_front(part);
                }
            } else if last {
                return Ok((directory, name));
            } else {
                let next = self.with(As::Target, || entry.pin_directory_nofollow())?;
                directory = next;
            }
        }
    }

    /// Copy a file for the editor. One that does not exist gets an empty copy.
    fn draft(&self, path: &Path) -> Result<Draft, Bar> {
        let (directory, name) = self.locate(path)?;
        let entry = Entry {
            parent: Some(&directory),
            name: Path::new(&name),
        };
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

    /// Run the editor on the copies, as the caller, and wait for it.
    fn run(
        &self,
        editor: &Editor,
        drafts: &[Draft],
        start: &Start,
        close: &dyn Fn() -> Result<(), u8>,
    ) -> io::Result<wait::Outcome> {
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
        wait::stand_by(|| match close() {
            Ok(()) => start.run(Session::Same),
            Err(status) => status,
        })
    }

    /// Write a copy back if the editor changed it. The answer is whether that
    /// went as it should.
    fn install(&self, draft: &Draft) -> bool {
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
    /// names. What it grows by comes first, so that a full disk leaves the old
    /// contents.
    fn write(&self, draft: &Draft, copy: &mut File, size: u64) -> Result<(), Bar> {
        let (directory, name) = self.locate(&draft.path)?;
        let entry = Entry {
            parent: Some(&directory),
            name: Path::new(&name),
        };
        let Some(old) = &draft.old else {
            let mask = bu_sys::replace_umask(self.umask);
            let made = self.with(As::Target, || entry.create_new(0o666));
            bu_sys::replace_umask(mask);
            let mut file = made?;
            let written = io::copy(copy, &mut file).and_then(|_| file.sync_all());
            if written.is_err() {
                let _ = self.with(As::Target, || entry.remove(false));
            }
            return Ok(written?);
        };
        let file = self.with(As::Target, || entry.open_write_nofollow())?;
        if State::of(&file)? != *old {
            return Err(Bar::Changed);
        }
        self.with(As::Target, || overwrite(&file, old.size, copy, size))?;
        Ok(())
    }
}

/// ENOTDIR in errno(3), on every system here.
const ENOTDIR: i32 = 20;

fn overwrite(mut file: &File, old: u64, copy: &mut File, size: u64) -> io::Result<()> {
    if size > old {
        let mut grow = || {
            copy.seek(SeekFrom::Start(old))?;
            file.seek(SeekFrom::Start(old))?;
            io::copy(copy, &mut file)?;
            file.sync_all()
        };
        if let Err(e) = grow() {
            file.set_len(old)?;
            return Err(e);
        }
    }
    copy.rewind()?;
    file.rewind()?;
    io::copy(&mut copy.take(old.min(size)), &mut file)?;
    if size < old {
        file.set_len(size)?;
    }
    file.sync_all()
}

/// Make a new file named after another one, as whoever calls this. The random
/// part comes before the extension, which tells editors what the text is.
fn temporary(path: &Path) -> io::Result<Option<(PathBuf, File)>> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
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
            let mut random = [0; 8];
            bu_sys::random_bytes(&mut random)?;
            let random = random.map(|byte| LETTERS[usize::from(byte) % LETTERS.len()]);
            let name = OsString::from_vec([stem, dot, &random, end].concat());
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
        let permit = self.permit(db, &target, group.as_ref(), task)?;

        let mut caller = self.caller.account.clone();
        caller.gid = bu_sys::real_gid();
        caller.groups = session::groups();
        let whole = group.clone();
        self.regroup(&mut target.account, group);
        let work = Work {
            caller,
            target: &target.account,
            check: self.defaults.sudoedit_checkdir,
            follow: permit.follow,
            umask: umask | self.defaults.umask.unwrap_or(0),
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
        self.allowed()?;

        let mut drafts = Vec::new();
        for file in &files {
            match work.draft(Path::new(file)) {
                Ok(draft) => drafts.push(draft),
                Err(Bar::Nowhere) => return Err(fail(&[Bar::Nowhere.text().as_bytes()])),
                Err(bar) => say(&[file.as_bytes(), b": ", bar.text().as_bytes()]),
            }
        }
        if drafts.is_empty() {
            return Ok(1);
        }
        let start = Start {
            name: name(),
            account: &work.caller,
            umask,
            limits: self.limits,
            enter_home: false,
            env: Default::default(),
            file: OsString::new(),
            arg0: OsString::new(),
            args: Vec::new(),
            greet: None,
            noexec: permit.noexec,
            shell_scripts: true,
            ended: None,
        };
        let ran = work.run(&editor, &drafts, &start, &|| self.close());
        let (end, told) = ran.map_err(|e| {
            drafts.iter().for_each(|draft| work.discard(&draft.copy));
            fail(&[b"run the editor: ", e.to_string().as_bytes()])
        })?;
        let mut good = true;
        for draft in &drafts {
            match told {
                // Nobody has said that the edit is complete.
                Some(_) => work.keep(draft),
                None => good &= work.install(draft),
            }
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
