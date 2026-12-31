//! The files of rules, as pam.conf(5) describes them. What the page leaves open, such as
//! what a mistake in a control means, is as Debian 13's libpam was seen to take it, and
//! where that is unsafe, the answer here is no.
use crate::{code::Code, modules::Module};
use std::{
    ffi::OsStr,
    fs, io,
    io::Read,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

/// The folders with a file for each service, the administrator's first.
pub const FOLDERS: [&str; 2] = ["etc/pam.d", "usr/lib/pam.d"];
/// The file with the rules of all services, for a system without those folders.
pub const FILE: &str = "etc/pam.conf";
/// The service that stands for each one without rules of its own.
const OTHER: &str = "other";
/// How deep files may name others.
const DEEPEST: usize = 15;
/// The most rules, and the largest file, that count as rules.
const MOST_RULES: usize = 10_000;
const LARGEST: u64 = 1 << 20;

/// The four kinds of rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Auth,
    Account,
    Session,
    Password,
}
impl Kind {
    pub(crate) const ALL: [Kind; 4] = [Kind::Auth, Kind::Account, Kind::Session, Kind::Password];
    pub(crate) fn word(self) -> &'static str {
        ["auth", "account", "session", "password"][self as usize]
    }
}

/// What an answer of a module does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Ignore,
    Ok,
    Done,
    Bad,
    Die,
    Reset,
    /// Leave out this many of the following rules.
    Jump(usize),
}
/// The action for each code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Control([Action; Code::ALL.len()]);
impl Control {
    /// What a control with a mistake means: nothing satisfies it.
    const FAULTY: Control = Control([Action::Bad; Code::ALL.len()]);
    pub fn new(named: &[(Code, Action)], rest: Action) -> Self {
        let mut all = [rest; Code::ALL.len()];
        for (code, action) in named {
            all[*code as usize] = *action;
        }
        Self(all)
    }
    pub fn of(&self, code: Code) -> Action {
        self.0[code as usize]
    }
    /// One of the old words.
    pub fn word(word: &[u8]) -> Option<Self> {
        use Action::{Bad, Die, Done, Ignore, Ok};
        let is = |known: &str| word.eq_ignore_ascii_case(known.as_bytes());
        let good = |action| [(Code::Success, action), (Code::NewAuthtokReqd, action), (Code::Ignore, Ignore)];
        Some(match () {
            () if is("required") => Self::new(&good(Ok), Bad),
            () if is("requisite") => Self::new(&good(Ok), Die),
            () if is("sufficient") => Self::new(&good(Done), Ignore),
            () if is("optional") => Self::new(&good(Ok), Ignore),
            () => return None,
        })
    }
    /// The inside of the brackets. The error is what is wrong with them.
    fn bracket(text: &[u8]) -> Result<Self, &'static str> {
        let mut actions = [None; Code::ALL.len()];
        let mut rest = Action::Bad;
        let mut text = unblank(text);
        while !text.is_empty() {
            let end = text.iter().position(|b| !b.is_ascii_lowercase() && *b != b'_').unwrap_or(text.len());
            let (name, after) = text.split_at(end);
            let code = Code::named(name);
            if code.is_none() && name != b"default" {
                return Err("an answer that pam.conf(5) does not have");
            }
            let after = unblank(after).strip_prefix(b"=").ok_or("an answer without = behind it")?;
            let after = unblank(after);
            let end = after.iter().position(blank).unwrap_or(after.len());
            let (word, after) = after.split_at(end);
            let action = match word {
                b"ignore" => Action::Ignore,
                b"ok" => Action::Ok,
                b"done" => Action::Done,
                b"bad" => Action::Bad,
                b"die" => Action::Die,
                b"reset" => Action::Reset,
                _ => {
                    let number = std::str::from_utf8(word).ok().filter(|w| w.bytes().all(|b| b.is_ascii_digit()));
                    let number = number.and_then(|w| w.parse::<u32>().ok()).filter(|n| (1..=1 << 30).contains(n));
                    Action::Jump(number.ok_or("an action that pam.conf(5) does not have")? as usize)
                }
            };
            match code {
                Some(code) => actions[code as usize] = Some(action),
                None => rest = action,
            }
            text = unblank(after);
        }
        Ok(Self(actions.map(|own| own.unwrap_or(rest))))
    }
}

/// What a rule names.
#[derive(Clone, Copy)]
pub(crate) enum Target {
    Module(&'static Module),
    /// A module that nobody here has.
    Unknown,
    /// No module at all: the rule is damaged, and says no.
    Nothing,
}
pub(crate) struct Rule {
    pub control: Control,
    pub target: Target,
    /// The module as the file names it.
    pub name: String,
    pub args: Vec<Vec<u8>>,
    /// The type has a dash: a module that is not there is no news.
    pub quiet: bool,
    /// What the first call of a pair made of the rule, and the answer that it had.
    pub chosen: Option<(Action, Code)>,
}
impl Rule {
    fn damaged() -> Self {
        Self {
            control: Control::FAULTY,
            target: Target::Nothing,
            name: String::new(),
            args: Vec::new(),
            quiet: false,
            chosen: None,
        }
    }
}
pub(crate) enum Step {
    Rule(Rule),
    /// The rules of a file that `substack` names.
    Stack(Vec<Step>),
}
/// The rules of a service, by their kind.
#[derive(Default)]
pub(crate) struct Stacks(pub [Vec<Step>; 4]);

/// Finds a module by its name, without the folder and with `.so`.
pub type Find = fn(&str) -> Option<&'static Module>;

fn blank(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}
fn unblank(text: &[u8]) -> &[u8] {
    &text[text.iter().take_while(|b| blank(b)).count()..]
}
fn word(text: &[u8]) -> (&[u8], &[u8]) {
    let text = unblank(text);
    let end = text.iter().position(blank).unwrap_or(text.len());
    text.split_at(end)
}

/// The next word, or what is in brackets, where only `\]` is not the end.
fn item(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let text = unblank(text);
    let Some(inner) = text.strip_prefix(b"[") else {
        let (word, rest) = word(text);
        return (!word.is_empty()).then(|| (word.to_vec(), rest));
    };
    let mut found = Vec::new();
    let mut at = 0;
    while at < inner.len() {
        match inner[at..] {
            [b'\\', b']', ..] => at += 1,
            [b']', ..] => return Some((found, &inner[at + 1..])),
            _ => {}
        }
        found.push(inner[at]);
        at += 1;
    }
    Some((found, &[]))
}

/// The lines of a file without comments, where a backslash at the end joins a line with
/// the next one. Nothing if the last line asks for one more, or a byte is zero, which no
/// editor writes: the file is damaged.
fn lines(text: &[u8]) -> Option<Vec<Vec<u8>>> {
    if text.contains(&0) {
        return None;
    }
    let mut found = Vec::new();
    let mut whole: Option<Vec<u8>> = None;
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.iter().position(|&b| b == b'\n').map_or(rest.len(), |at| at + 1);
        let (line, after) = rest.split_at(end);
        rest = after;
        let comment = line.iter().position(|&b| b == b'#');
        let line = &line[..comment.unwrap_or(line.len())];
        let end = line.iter().rposition(|b| !blank(b)).map_or(0, |last| last + 1);
        let joined = if comment.is_none() { line[..end].strip_suffix(b"\\") } else { None };
        let own = whole.get_or_insert_with(Vec::new);
        own.extend_from_slice(joined.unwrap_or(&line[..end]));
        own.push(b' ');
        if joined.is_none() {
            found.extend(whole.take());
        }
    }
    whole.is_none().then_some(found)
}

/// Why there are no rules at all, and so no answer but no.
pub(crate) struct Refused(pub String);

pub(crate) struct Reader<'a> {
    root: &'a Path,
    find: Find,
    count: usize,
    /// What the log has to know.
    pub said: Vec<String>,
}
type Read_<T> = Result<T, Refused>;

/// Where a system has its rules.
enum Place {
    Folders,
    File,
}
/// The place that the reader reads, or nothing for a system without rules. A place that
/// cannot be told, or that is not what it should be, is there, and what is wrong with it
/// lets nobody in.
fn place(root: &Path) -> Option<Place> {
    if FOLDERS.iter().any(|folder| root.join(folder).is_dir()) {
        return Some(Place::Folders);
    }
    let there = |name: &str| !fs::symlink_metadata(root.join(name)).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    FOLDERS.into_iter().chain([FILE]).any(there).then_some(Place::File)
}
/// Whether this system has rules at all.
pub fn governs(root: &Path) -> bool {
    place(root).is_some()
}

/// The bytes of a file, or nothing if it is not there. One that is there and cannot be read
/// is an error, where the original goes on as if it were not.
pub(crate) fn bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    // A FIFO in the place of a file must not hold up a login.
    match fs::OpenOptions::new().read(true).custom_flags(NONBLOCK).open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        file => whole(file?).map(Some),
    }
}
/// For the open files of modules.
pub(crate) const NONBLOCK: i32 = bu_sys::OpenFlags::NONBLOCK as i32;
pub(crate) const NOFOLLOW: i32 = bu_sys::OpenFlags::NOFOLLOW as i32;
/// All the bytes of a regular file, which are not too many.
pub(crate) fn whole(file: fs::File) -> io::Result<Vec<u8>> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut text = Vec::new();
    file.take(LARGEST + 1).read_to_end(&mut text)?;
    if text.len() as u64 > LARGEST {
        return Err(io::Error::other("too large"));
    }
    Ok(text)
}

impl<'a> Reader<'a> {
    pub fn new(root: &'a Path, find: Find) -> Self {
        Self { root, find, count: 0, said: Vec::new() }
    }
    /// The rules of a service and those of `other`.
    pub fn read(&mut self, service: &str) -> Read_<[Stacks; 2]> {
        let folders = FOLDERS.map(|folder| self.root.join(folder));
        let mut both = [Stacks::default(), Stacks::default()];
        if !matches!(place(self.root), Some(Place::Folders)) {
            let path = self.root.join(FILE);
            let text = self.text(&path)?.ok_or_else(|| Refused(format!("{}: there are no rules", path.display())))?;
            for line in self.lines(&path, &text)? {
                let (owner, rest) = word(&line);
                let owner = owner.to_ascii_lowercase();
                let owns = [service, OTHER].map(|name| owner == name.as_bytes());
                if owner.starts_with(b"@") {
                    return Err(Refused(format!("{}: @include has no place here", path.display())));
                }
                if let Some(at) = owns.iter().position(|own| *own) {
                    self.line(&path, rest, None, &mut both[at], 0)?;
                }
            }
            return Ok(both);
        }
        let mut found = false;
        for (at, name) in [service, OTHER].into_iter().enumerate() {
            // A name of a service that would lead elsewhere, such as "..", has no file.
            if name.is_empty() || name.starts_with('.') || name.contains('/') || at == 1 && service == OTHER {
                continue;
            }
            for path in folders.iter().map(|folder| folder.join(name)) {
                if let Some(text) = self.text(&path)? {
                    self.file(&path, &text, None, &mut both[at], 0)?;
                    found = true;
                    break;
                }
            }
        }
        if !found {
            return Err(Refused(format!("no rules for {} and none for {OTHER}", service.escape_debug())));
        }
        Ok(both)
    }
    fn text(&self, path: &Path) -> Read_<Option<Vec<u8>>> {
        bytes(path).map_err(|e| Refused(format!("{}: {}", path.display(), bu_diag::file_error(&e))))
    }
    fn lines(&self, path: &Path, text: &[u8]) -> Read_<Vec<Vec<u8>>> {
        lines(text).ok_or_else(|| Refused(format!("{}: the file is damaged or cut", path.display())))
    }
    /// The rules of a file, of one kind or of all.
    fn file(&mut self, path: &Path, text: &[u8], only: Option<Kind>, into: &mut Stacks, depth: usize) -> Read_<()> {
        for line in self.lines(path, text)? {
            self.line(path, &line, only, into, depth)?;
        }
        Ok(())
    }
    /// The file that a rule names, by its whole path or by its name in the administrator's folder.
    /// A name in the package's folder alone is not found, as in the original.
    fn named(&self, name: &[u8]) -> PathBuf {
        // A path that is not absolute goes on from the folder.
        self.root.join(FOLDERS[0]).join(OsStr::from_bytes(name))
    }
    fn line(&mut self, path: &Path, line: &[u8], only: Option<Kind>, into: &mut Stacks, depth: usize) -> Read_<()> {
        let (kind, rest) = word(line);
        if kind.is_empty() {
            return Ok(());
        }
        let at = path.display().to_string();
        if kind.eq_ignore_ascii_case(b"@include") {
            let (name, _) = word(rest);
            let other = self.named(name);
            let text = if name.is_empty() || depth >= DEEPEST { Ok(None) } else { self.text(&other) };
            let read = text.and_then(|text| match text {
                Some(text) => self.file(&other, &text, only, into, depth + 1),
                None => Err(Refused(format!("{at}: cannot include {}", name.escape_ascii()))),
            });
            return match (read, only) {
                // In a file for one kind of rules, only that kind then says no.
                (Err(why), Some(kind)) if self.count <= MOST_RULES => {
                    self.said.push(why.0);
                    into.0[kind as usize].push(Step::Rule(Rule::damaged()));
                    Ok(())
                }
                (read, _) => read,
            };
        }
        self.count += 1;
        if self.count > MOST_RULES {
            return Err(Refused(format!("{at}: more than {MOST_RULES} rules")));
        }
        let quiet = kind.starts_with(b"-");
        let bare = kind.strip_prefix(b"-").unwrap_or(kind);
        let known = Kind::ALL.into_iter().find(|kind| bare.eq_ignore_ascii_case(kind.word().as_bytes()));
        if known.is_none() {
            self.said.push(format!("{at}: unknown type {}", bare.escape_ascii()));
        }
        // As in the original, a rule of no known type is one of auth, or of the type that is
        // wanted here, and says no.
        let kind = known.or(only).unwrap_or(Kind::Auth);
        if only.is_some_and(|only| only != kind) {
            return Ok(());
        }
        let steps = &mut into.0[kind as usize];
        let (first, after) = word(rest);
        let nested = first.eq_ignore_ascii_case(b"substack");
        if known.is_some() && (nested || first.eq_ignore_ascii_case(b"include")) {
            let (name, _) = word(after);
            let other = self.named(name);
            let text = if name.is_empty() || depth >= DEEPEST { Ok(None) } else { bytes(&other) };
            let mut inner = Stacks::default();
            match text {
                Ok(Some(text)) => {
                    // A file that is cut says no, for this kind.
                    if let Err(why) = self.file(&other, &text, Some(kind), &mut inner, depth + 1) {
                        if self.count > MOST_RULES {
                            return Err(why);
                        }
                        self.said.push(why.0);
                        inner.0[kind as usize].push(Step::Rule(Rule::damaged()));
                    }
                }
                missing => {
                    let why = missing.err().map_or("there is no such file".into(), |e| bu_diag::file_error(&e));
                    self.said.push(format!("{at}: cannot include {}: {why}", name.escape_ascii()));
                    // For a jump, the original counts two rules in place of a substack.
                    if nested {
                        steps.push(Step::Stack(Vec::new()));
                    }
                    steps.push(Step::Rule(Rule::damaged()));
                    return Ok(());
                }
            }
            let inner = std::mem::take(&mut inner.0[kind as usize]);
            match nested {
                true => steps.push(Step::Stack(inner)),
                false => steps.extend(inner),
            }
            return Ok(());
        }
        let start = unblank(rest);
        let (control, rest) = item(start).unwrap_or_default();
        // Who says what a missing module means knows that it can be missing.
        let expected = control.split(blank).any(|word| word == b"module_unknown=ignore");
        let mut rule = Rule { quiet: quiet || expected, ..Rule::damaged() };
        let read = match start.starts_with(b"[") {
            true => Control::bracket(&control),
            false => Control::word(&control).ok_or("no control that pam.conf(5) has"),
        };
        match read {
            Ok(control) => rule.control = control,
            Err(why) => self.said.push(format!("{at}: {why}: {}", control.escape_ascii())),
        }
        match item(rest) {
            None => self.said.push(format!("{at}: a rule without a module")),
            Some((name, mut rest)) => {
                rule.name = String::from_utf8_lossy(&name).into_owned();
                if known.is_some() {
                    rule.target = self.module(&rule.name).map_or(Target::Unknown, Target::Module);
                }
                while let Some((arg, after)) = item(rest) {
                    rule.args.push(arg);
                    rest = after;
                }
            }
        }
        steps.push(Step::Rule(rule));
        Ok(())
    }
    /// Our own module for a name in a rule: the bare name, or that in a folder for modules
    /// of PAM. The file of that name in another folder is somebody else's.
    fn module(&self, name: &str) -> Option<&'static Module> {
        let bare = match name.rsplit_once('/') {
            None => name,
            Some((folder, bare)) => {
                let folder = folder.trim_end_matches('/');
                (folder.starts_with('/') && folder.ends_with("/security")).then_some(bare)?
            }
        };
        (self.find)(bare)
    }
}
