//! What the shell knows while it runs: variables, the directory, signals, and what it writes.
use crate::{
    programs::{Broken, Run},
    rules::Rules,
    text::{from_js, Bytes},
    timers::Timer,
    traps::Traps,
};
use bu_diag::file_error;
use bu_glob::{Paths, Pattern, Text};
use bu_jobs::{Jobs, Terminal};
use bu_js::{Handle, Host, JsStr, Module, ObjId};
use bu_prompt::{editor::Editor, history::History};
use bu_sys::{
    handlers::caught,
    shell as sys,
    signal::{
        self, sigaction, Sigaction, SIGCHLD, SIGINT, SIGPIPE, SIGQUIT, SIGTERM, SIGTSTP, SIGTTIN,
        SIGTTOU, SIGWINCH, SIG_IGN,
    },
};
use bu_time::{Timestamp, Zone};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::{CString, OsStr, OsString},
    fs, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

/// Where programs are when nobody says.
pub const PATH: &[u8] = b"/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// How much output gathers before it is written.
const ROOM: usize = 1 << 13;

pub fn path(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}

/// The environment, which the shell keeps for itself. A program gets a copy.
#[derive(Default)]
pub struct Variables {
    list: BTreeMap<Bytes, Bytes>,
    copy: Option<Rc<Vec<CString>>>,
}
impl Variables {
    fn inherited() -> Self {
        let pairs = std::env::vars_os().map(|(name, value)| (name.into_vec(), value.into_vec()));
        Self {
            list: pairs.collect(),
            copy: None,
        }
    }
    pub fn get(&self, name: &[u8]) -> Option<&Bytes> {
        self.list.get(name)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&Bytes, &Bytes)> {
        self.list.iter()
    }
    /// The names and the values have no NUL, which the caller sees to.
    pub fn set(&mut self, name: &[u8], value: Option<&[u8]>) {
        self.copy = None;
        match value {
            Some(value) => self.list.insert(name.to_vec(), value.to_vec()),
            None => self.list.remove(name),
        };
    }
    /// What execve(2) takes.
    pub fn copy(&mut self) -> Rc<Vec<CString>> {
        let list = &self.list;
        let copy = self.copy.get_or_insert_with(|| {
            let pairs = list
                .iter()
                .map(|(name, value)| [name, &b"="[..], value].concat());
            Rc::new(pairs.filter_map(|pair| CString::new(pair).ok()).collect())
        });
        copy.clone()
    }
    /// The same with a few changes.
    pub fn changed(&self, changes: &[(Bytes, Option<Bytes>)]) -> Rc<Vec<CString>> {
        let mut own = Self {
            list: self.list.clone(),
            copy: None,
        };
        for (name, value) in changes {
            own.set(name, value.as_deref());
        }
        own.copy()
    }
}

/// Standard output, whose text gathers until something else can write or read there.
#[derive(Default)]
pub struct Output {
    text: RefCell<Bytes>,
    /// Whether each text goes out at once, as a terminal needs it.
    direct: Cell<bool>,
    failed: Cell<bool>,
}

impl Output {
    /// Say whether writing failed, which counts for one file. The result is what was before.
    pub fn set_failed(&self, failed: bool) -> bool {
        self.failed.replace(failed)
    }
}

/// Write all of a text to a descriptor, or give up without a word when nobody can read it.
pub fn write_all(fd: i32, mut text: &[u8]) -> io::Result<()> {
    while !text.is_empty() {
        match sys::write(fd, text) {
            Ok(count) => text = &text[count..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // Somebody else made the file one that does not wait.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub struct Shell {
    pub variables: RefCell<Variables>,
    /// Where the shell is, by the names that led there.
    pub directory: RefCell<Bytes>,
    pub before: RefCell<Option<Bytes>>,
    /// Those that `pushd` left, from the top on.
    pub directories: RefCell<Vec<Bytes>>,
    /// `set -f` and `set -x`.
    pub noglob: Cell<bool>,
    pub xtrace: Cell<bool>,
    pub out: Output,
    /// The errors of a command of the shell, while they are for the next program of a pipeline.
    pub caught: RefCell<Option<Bytes>>,
    pub jobs: RefCell<Jobs>,
    pub terminal: RefCell<Terminal>,
    /// The programs that have not ended, or whose end nobody was told of.
    pub runs: RefCell<Vec<Rc<Run>>>,
    pub timers: RefCell<Vec<Timer>>,
    pub last_timer: Cell<u32>,
    pub aliases: RefCell<BTreeMap<Bytes, Bytes>>,
    pub history: RefCell<History>,
    /// The editor, while no line is typed.
    pub editor: RefCell<Editor>,
    /// Whether it has read its init file.
    pub has_keys: Cell<bool>,
    pub rules: RefCell<Rules>,
    /// Whether what the shell writes next comes below the line that is typed.
    pub below: Cell<bool>,
    /// Where the history stays between sessions.
    pub history_file: RefCell<Option<PathBuf>>,
    /// How the last command or line ended.
    pub status: Cell<i32>,
    /// The status with which the script asked to end.
    pub leaving: Cell<Option<i32>>,
    /// Whether an error that nobody waits for ends the shell.
    pub strict: Cell<bool>,
    /// What a key did to a program that the script waited for.
    pub broken: Cell<Option<Broken>>,
    /// Whether Ctrl-C ended the last line, or the script.
    pub interrupted: Cell<bool>,
    /// Whether the last line emptied the history.
    pub cleared: Cell<bool>,
    /// Where the scripts are whose names are paths from a directory that can change.
    places: RefCell<BTreeMap<String, PathBuf>>,
    /// Whether the caller had the shell ignore the end of a reader.
    pub ignores_pipe: Cell<bool>,
    pub interactive: Cell<bool>,
    /// Whether each command is a job with a process group of its own.
    pub control: Cell<bool>,
    /// Whether a typed line runs, for which the aliases are.
    pub typed: Cell<bool>,
    /// The promise that the last statement let go, for the prompt.
    pub dropped: Cell<Option<ObjId>>,
    /// The indent of `console.group`.
    pub indent: Cell<usize>,
    pub counts: RefCell<BTreeMap<String, u32>>,
    pub clocks: RefCell<BTreeMap<String, Instant>>,
    /// Copies of the standard descriptors, for a program that starts with others.
    pub standard: RefCell<Option<Rc<[std::os::fd::OwnedFd; 3]>>>,
    /// How many lines of the input are before the one that runs.
    pub above: Cell<usize>,
    /// What programs write goes through here.
    pub room: RefCell<Bytes>,
    pub traps: Traps,
    /// What the shell itself gave JavaScript, by its names, to tell them from
    /// those of a script.
    pub given: RefCell<BTreeMap<String, Handle>>,
    /// The same for what the language has itself.
    pub language: RefCell<BTreeMap<String, Handle>>,
    seen: Cell<u32>,
    begun: Instant,
    zone: RefCell<Option<(Option<Bytes>, Zone)>>,
    /// The last time that somebody asked the zone about, and its answer.
    asked: RefCell<(i64, f64, String)>,
}

impl Shell {
    pub fn new() -> Rc<Self> {
        let shell = Self {
            variables: RefCell::new(Variables::inherited()),
            directory: RefCell::default(),
            before: RefCell::default(),
            directories: RefCell::default(),
            noglob: Cell::new(false),
            xtrace: Cell::new(false),
            out: Output::default(),
            caught: RefCell::default(),
            jobs: RefCell::default(),
            terminal: RefCell::default(),
            runs: RefCell::default(),
            timers: RefCell::default(),
            last_timer: Cell::new(0),
            aliases: RefCell::default(),
            history: RefCell::default(),
            editor: RefCell::default(),
            has_keys: Cell::new(false),
            rules: RefCell::default(),
            below: Cell::new(false),
            history_file: RefCell::default(),
            status: Cell::new(0),
            leaving: Cell::new(None),
            strict: Cell::new(true),
            broken: Cell::new(None),
            interrupted: Cell::new(false),
            cleared: Cell::new(false),
            places: RefCell::default(),
            ignores_pipe: Cell::new(false),
            interactive: Cell::new(false),
            control: Cell::new(false),
            typed: Cell::new(false),
            dropped: Cell::new(None),
            indent: Cell::new(0),
            counts: RefCell::default(),
            clocks: RefCell::default(),
            standard: RefCell::default(),
            above: Cell::new(0),
            room: RefCell::default(),
            traps: Traps::default(),
            given: RefCell::default(),
            language: RefCell::default(),
            seen: Cell::new(caught(SIGINT)),
            begun: Instant::now(),
            zone: RefCell::new(None),
            asked: RefCell::new((i64::MIN, 0.0, String::new())),
        };
        shell.out.direct.set(bu_sys::isatty_fd(1));
        if shell.variable(b"PATH").is_none() {
            shell.variables.borrow_mut().set(b"PATH", Some(PATH));
        }
        shell.find_directory();
        Rc::new(shell)
    }

    // Variables, and the directory.

    pub fn variable(&self, name: &[u8]) -> Option<Bytes> {
        self.variables.borrow().get(name).cloned()
    }
    /// The home directory of a user, or our own.
    pub fn home(&self, user: &[u8]) -> Option<Bytes> {
        if !user.is_empty() {
            return sys::home_directory(user);
        }
        let own = self.variable(b"HOME").filter(|home| !home.is_empty());
        own.or_else(|| Some(bu_sys::accounts::database::user_by_id(bu_sys::user_ids().0)?.home))
    }
    /// `HOME` if it is ours, or else the home directory of the account. A shell of root can still
    /// have that of another user, whose programs and whose files are not for it.
    pub fn own_home(&self) -> Option<Bytes> {
        use std::os::unix::fs::MetadataExt;
        let user = bu_sys::user_ids().0;
        let own = |home: &Bytes| fs::metadata(path(home)).is_ok_and(|m| m.uid() == user);
        let account = || bu_sys::accounts::database::user_by_id(user).map(|user| user.home);
        self.home(b"").filter(own).or_else(account)
    }
    /// Learn where the shell is. `PWD` tells the names that led there, if it is right.
    pub fn find_directory(&self) {
        use std::os::unix::fs::MetadataExt;
        let place = |name: &Path| fs::metadata(name).ok().map(|m| (m.dev(), m.ino()));
        let told = self.variable(b"PWD").filter(|own| {
            let plain = own
                .split(|b| *b == b'/')
                .all(|part| part != b"." && part != b"..");
            own.starts_with(b"/") && plain && place(path(own)) == place(Path::new("."))
        });
        let real = || std::env::current_dir().map(|own| own.into_os_string().into_vec());
        let own = told.or_else(|| real().ok()).unwrap_or_default();
        *self.directory.borrow_mut() = own;
    }
    /// Go to another directory. `..` leaves the last name of the way here, also after a link.
    pub fn change_directory(&self, to: &[u8]) -> io::Result<()> {
        let from = self.directory.borrow().clone();
        let full = if to.starts_with(b"/") {
            to.to_vec()
        } else {
            [&from[..], b"/", to].concat()
        };
        let mut names: Vec<&[u8]> = Vec::new();
        for name in full.split(|b| *b == b'/') {
            match name {
                b"" | b"." => {}
                b".." => drop(names.pop()),
                name => names.push(name),
            }
        }
        let own = [b"/", &names.join(&b'/')[..]].concat();
        if to.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let result = if from.is_empty() && !to.starts_with(b"/") {
            Err(io::ErrorKind::NotFound.into())
        } else {
            std::env::set_current_dir(path(&own))
        };
        match result {
            Ok(()) => *self.directory.borrow_mut() = own,
            Err(error) => {
                // A name before `..` can be gone, and the way still be there.
                std::env::set_current_dir(path(to)).map_err(|_| error)?;
                let real = std::env::current_dir()?;
                *self.directory.borrow_mut() = real.into_os_string().into_vec();
            }
        }
        let now = self.directory.borrow().clone();
        let mut variables = self.variables.borrow_mut();
        variables.set(b"PWD", Some(&now));
        variables.set(b"OLDPWD", Some(&from));
        *self.before.borrow_mut() = Some(from);
        Ok(())
    }
    /// The files that a pattern finds, in the order of the locale.
    pub fn paths(&self, pattern: &Text) -> Vec<Bytes> {
        let how = Paths {
            rules: bu_glob::Rules {
                charset: bu_glob::Charset::Utf8,
                ..bu_glob::Rules::default()
            },
            deep: true,
            ..Paths::default()
        };
        bu_glob::glob(pattern, &how, &|| self.collation())
    }
    fn collation(&self) -> Rc<bu_collate::Collation> {
        let named = |name: &str| self.variable(name.as_bytes()).map(OsString::from_vec);
        Rc::new(bu_collate::Collation::of(&named, bu_nls::Reader::Shell))
    }
    /// Whether a pattern, which can have groups such as `@(a|b)`, matches each of the names.
    pub fn matching(&self, pattern: &Text, names: &[Bytes]) -> Vec<bool> {
        let rules = bu_glob::Rules {
            charset: bu_glob::Charset::Utf8,
            groups: true,
            ..bu_glob::Rules::default()
        };
        let pattern = Pattern::new(pattern, rules, &|| self.collation());
        names.iter().map(|name| pattern.matches(name)).collect()
    }

    // Output, and errors.

    pub fn write(&self, text: &[u8]) {
        self.out.text.borrow_mut().extend_from_slice(text);
        if self.out.direct.get() || self.out.text.borrow().len() >= ROOM {
            self.flush();
        }
    }
    /// Write what gathered, before anybody else writes to the same place.
    pub fn flush(&self) {
        let text = std::mem::take(&mut *self.out.text.borrow_mut());
        if text.is_empty() || self.out.failed.get() {
            return;
        }
        self.leave_line();
        if let Err(error) = write_all(1, &text) {
            // Once is enough.
            self.out.failed.set(true);
            let trapped = self.ignores_pipe.get() || self.trap(SIGPIPE).is_some();
            if error.kind() == io::ErrorKind::BrokenPipe && !trapped {
                // Like any program whose reader is gone, it ends without a word.
                let _ = bu_sys::end_by_sigpipe();
                let _ = signal::kill(std::process::id() as i32, SIGPIPE);
            }
            self.complain(&format!("write error: {}", file_error(&error)));
            if self.strict.get() {
                self.leaving.set(Some(1));
            }
        }
    }
    /// Whether all of the output came to its place.
    pub fn is_written(&self) -> bool {
        self.flush();
        !self.out.failed.get()
    }
    pub fn error_text(&self, text: &[u8]) {
        if let Some(caught) = &mut *self.caught.borrow_mut() {
            caught.extend(text);
            return;
        }
        self.flush();
        self.leave_line();
        // There is nowhere else to say it.
        let _ = write_all(2, text);
    }
    fn leave_line(&self) {
        if self.below.take() {
            // The editor writes to the same place.
            let _ = write_all(2, b"\n");
        }
    }
    pub fn complain(&self, message: &str) {
        self.error_text(format!("bsh: {message}\n").as_bytes());
    }

    /// Read a line of standard input and nothing after it, which can be for a program.
    pub fn read_plain_line(&self) -> io::Result<Option<Bytes>> {
        let mut line = Bytes::new();
        let mut byte = [0];
        loop {
            match sys::read(0, &mut byte) {
                Ok(0) => return Ok(Some(line).filter(|line| !line.is_empty())),
                Ok(_) if byte[0] == b'\n' => return Ok(Some(line)),
                Ok(_) => line.push(byte[0]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if self.is_interrupted() {
                        return Ok(None);
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
    /// Remember where a script is, for the modules that it names.
    pub fn remember_place(&self, name: &[u8]) {
        if !name.starts_with(b"/") {
            let full = path(&self.directory.borrow()).join(path(name));
            let name = String::from_utf8_lossy(name).into_owned();
            self.places.borrow_mut().insert(name, full);
        }
    }

    // Signals.

    /// Choose what signals do. A program that starts from here has the usual actions again.
    pub fn follow_signals(&self) {
        // The runtime ignores this one, and a program that reads no more must not end the shell.
        bu_sys::restore_sigpipe();
        let mut now = Sigaction::default_action();
        let known = sigaction(SIGPIPE, None, Some(&mut now));
        self.ignores_pipe
            .set(known.is_ok() && now.handler == SIG_IGN);
        let _ = sigaction(SIGPIPE, Some(&Sigaction::ignore()), None);
        let set = |number: i32, action: Sigaction| {
            // Each of these can have an action.
            let _ = sigaction(number, Some(&action), None);
        };
        set(SIGCHLD, Sigaction::counted());
        if self.interactive.get() {
            for number in [SIGQUIT, SIGTERM, SIGTSTP, SIGTTIN, SIGTTOU] {
                set(number, Sigaction::ignore());
            }
            set(SIGWINCH, Sigaction::counted());
            set(SIGINT, Sigaction::counted());
            return;
        }
        let mut now = Sigaction::default_action();
        let known = sigaction(SIGINT, None, Some(&mut now));
        if known.is_ok() && now.handler != SIG_IGN {
            set(SIGINT, Sigaction::counted());
        }
    }
    /// Whether Ctrl-C came since the last look, or a signal that ends the shell.
    pub fn is_interrupted(&self) -> bool {
        caught(SIGINT) != self.seen.get() && !self.keeps_on() || self.last_signal().is_some()
    }
    pub fn forget_interrupt(&self) {
        self.seen.set(caught(SIGINT));
    }

    // Time.

    /// Ask the zone about a time in milliseconds.
    fn local<T>(&self, utc: f64, answer: impl Fn(f64, &str) -> T) -> T {
        let seconds = (utc / 1000.0).floor() as i64;
        let set = self.variable(b"TZ");
        let mut zone = self.zone.borrow_mut();
        let mut asked = self.asked.borrow_mut();
        if zone.as_ref().is_none_or(|(of, _)| *of != set) {
            let name = set
                .as_ref()
                .map(|name| String::from_utf8_lossy(name).into_owned());
            let found = Zone::load(name.as_deref()).unwrap_or_else(|_| Zone::utc());
            *zone = Some((set, found));
            asked.0 = i64::MIN;
        }
        if asked.0 != seconds {
            let text = zone.as_ref().and_then(|(_, zone)| {
                let time = Timestamp::new(seconds, 0).ok()?;
                zone.format(time, "%::z %Z").ok()
            });
            let text = text.unwrap_or_else(|| "+00:00:00 UTC".into());
            let (offset, name) = text.split_once(' ').unwrap_or((&text, ""));
            let sign = if offset.starts_with('-') { -1.0 } else { 1.0 };
            let parts = offset[1..].split(':').map(|part| part.parse::<f64>());
            let total = parts.fold(0.0, |sum, part| sum * 60.0 + part.unwrap_or(0.0));
            *asked = (seconds, sign * total * 1000.0, name.to_owned());
        }
        answer(asked.1, &asked.2)
    }
}

impl Host for Shell {
    fn now(&self) -> f64 {
        let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        since.unwrap_or_default().as_millis() as f64
    }
    fn elapsed(&self) -> Duration {
        self.begun.elapsed()
    }
    fn random(&self) -> u64 {
        use std::hash::{BuildHasher, Hasher};
        // The standard library gets the keys of its hashers from the system.
        std::hash::RandomState::new().build_hasher().finish()
    }
    fn offset(&self, utc: f64) -> f64 {
        self.local(utc, |offset, _| offset)
    }
    fn zone(&self, utc: f64) -> String {
        self.local(utc, |_, name| name.to_owned())
    }
    fn interrupted(&self) -> bool {
        self.is_interrupted() || self.leaving.get().is_some()
    }
    fn module(&self, specifier: &str, from: &str, _kind: Option<&str>) -> Result<Module, String> {
        let name = from_js(&JsStr::from(specifier));
        if ![&b"/"[..], b"./", b"../"]
            .iter()
            .any(|start| name.starts_with(start))
        {
            return Err(format!(
                "there is no module {specifier}: write the path of a file, such as ./{specifier}"
            ));
        }
        let places = self.places.borrow();
        let base = if let Some(place) = places.get(from) {
            place.with_file_name("")
        } else if from.starts_with('/') {
            Path::new(from).with_file_name("")
        } else {
            path(&self.directory.borrow()).to_owned()
        };
        let mut place = PathBuf::new();
        for part in base.join(path(&name)).components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => drop(place.pop()),
                part => place.push(part),
            }
        }
        // One file is one module, whatever the way to it.
        let place = fs::canonicalize(&place).unwrap_or(place);
        let text = fs::read(&place)
            .map_err(|error| format!("{}: {}", place.display(), file_error(&error)))?;
        Ok(Module {
            name: place.to_string_lossy().into_owned(),
            text: text.into(),
        })
    }
}
