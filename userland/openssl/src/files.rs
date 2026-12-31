//! Files, streams, and passwords.
use super::{fail, fault, Result};
use bu_sys::{
    accounts::session::{read_password, Secret},
    handlers::caught,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGXFSZ, SIG_IGN},
    Entry, ScratchFile,
};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File, Metadata, Permissions},
    io::{self, IsTerminal, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// The most that is read of a file with keys, certificates, or settings.
const LIMIT: u64 = 1 << 26;

/// A file of any size, or standard input, to read bit by bit. A hyphen is standard input too.
pub fn source(path: Option<&OsStr>) -> io::Result<Box<dyn Read>> {
    Ok(match path.filter(|own| *own != "-") {
        Some(path) => Box::new(File::open(path)?),
        None => Box::new(bu_sys::stdin_file()?),
    })
}
/// All of a file, or of standard input. There is room for a key at first, so that no piece of it
/// stays behind in memory that was too small.
pub fn read(path: Option<&OsStr>) -> io::Result<Vec<u8>> {
    read_most(path, LIMIT)
}
/// The same up to so many bytes.
pub fn read_most(path: Option<&OsStr>, limit: u64) -> io::Result<Vec<u8>> {
    let mut raw = Vec::with_capacity(1 << 16);
    source(path)?.take(limit + 1).read_to_end(&mut raw)?;
    match raw.len() as u64 > limit {
        true => Err(io::ErrorKind::FileTooLarge.into()),
        false => Ok(raw),
    }
}
/// The same up to the end of the first object of PEM that `fits`, or with `der` of the first one
/// of DER. Nothing behind it is waited for, since a pipe or a terminal may stay open.
pub fn first(
    path: Option<&OsStr>,
    der: bool,
    mut fits: impl FnMut(&[u8]) -> bool,
) -> io::Result<Vec<u8>> {
    let mut from = source(path)?;
    let mut raw: Vec<u8> = Vec::with_capacity(1 << 16);
    // Where the object, its last line, and what was not looked at yet begin.
    let (mut start, mut line, mut at) = (0, 0, 0);
    loop {
        let had = raw.len();
        raw.resize(had + (1 << 14), 0);
        let taken = from.read(&mut raw[had..]);
        raw.truncate(had + taken.as_ref().map_or(0, |own| *own));
        match taken {
            Ok(0) => return Ok(raw),
            Ok(_) if raw.len() as u64 > LIMIT => return Err(io::ErrorKind::FileTooLarge.into()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        if let Some(size) = extent(&raw).filter(|_| der) {
            if raw.len() >= size {
                raw.truncate(size);
                return Ok(raw);
            }
            continue;
        }
        loop {
            let end = raw[at..].iter().position(|b| *b == b'\n');
            let own = &raw[line..end.map_or(raw.len(), |end| at + end + 1)];
            let last = own.strip_prefix(b"-----END ");
            let whole = last.is_some_and(|own| own.windows(5).any(|own| own == b"-----"));
            if whole {
                let end = line + own.len();
                if fits(&raw[start..end]) {
                    raw.truncate(end);
                    return Ok(raw);
                }
                start = end;
            }
            let Some(end) = end else {
                at = raw.len();
                break;
            };
            at += end + 1;
            line = at;
        }
    }
}
/// How many bytes a value of DER has, a sequence or a name, as its first ones tell it.
fn extent(raw: &[u8]) -> Option<usize> {
    let (6 | 48, size) = (*raw.first()?, *raw.get(1)?) else {
        return None;
    };
    match size {
        0..=127 => Some(2 + usize::from(size)),
        129..=132 => {
            let bytes = raw.get(2..2 + usize::from(size & 127))?;
            let own = bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b));
            own.checked_add(2 + bytes.len())
        }
        _ => None,
    }
}

/// Where a command writes: a file, or standard output. What is in the buffer goes out when it is
/// closed, and an error is one of the command.
///
/// A file gets its new content only then: until a command has succeeded, that is in a file beside
/// it, which an error or a signal removes. So the old one stays as it was when something fails,
/// and it can be what the command reads. Pipes, terminals, and devices are written at once.
pub struct Out {
    buffer: Vec<u8>,
    to: To,
    failed: Option<io::Error>,
    /// Whether something private went into it.
    private: bool,
    /// The first bytes of a character from another machine, whose others are not there yet.
    cut: Vec<u8>,
    /// Nothing goes out before it is closed, however much there is.
    held: bool,
}
enum To {
    Standard,
    Straight(File),
    Beside(Box<Beside>),
}
struct Beside {
    scratch: ScratchFile,
    file: File,
    target: PathBuf,
    /// What was there before, whose owner and rights stay, but for `rights`.
    old: Option<Metadata>,
    /// Whether the new file can take the place of the old one. One with several names, or with an
    /// owner that nobody can give away, is written over instead.
    moves: bool,
}
/// A new file beside the target, or among the temporary ones. Nobody can guess its name, and
/// nobody else can read it, whatever goes into it.
fn scratch(folder: &Path) -> io::Result<(ScratchFile, File)> {
    let random = bu_cipher::random::<16>()?;
    let name = format!(".openssl-{:032x}", u128::from_be_bytes(random));
    let name = Path::new(&name);
    let within = Entry {
        parent: None,
        name: folder,
    };
    let within = within.pin_directory()?;
    let parent = Some(&within);
    ScratchFile::create_at(&Entry { parent, name }, folder.join(name))
}
/// The rights of a file with new content, from those of the old one. With something private in it,
/// the group of an old file keeps its rights, others have none, and a new file is for its owner.
fn rights(old: Option<&Metadata>, private: bool) -> u32 {
    // The umask can only be read by setting it.
    static MASK: OnceLock<u32> = OnceLock::new();
    match old {
        Some(own) if private => own.mode() & 0o7770,
        Some(own) => own.mode() & 0o7777,
        None => {
            let mask = MASK.get_or_init(|| {
                let own = bu_sys::replace_umask(0o077);
                bu_sys::replace_umask(own);
                own
            });
            !mask & if private { 0o600 } else { 0o666 }
        }
    }
}
/// While it lives, the signals that would end the command are only counted.
struct Signals(Vec<(i32, Sigaction, u32)>);
impl Signals {
    fn hold() -> Self {
        let hold = |sig| {
            let mut old = Sigaction::default();
            sigaction(sig, None, Some(&mut old)).ok()?;
            let had = caught(sig);
            let held = old.handler != SIG_IGN;
            (held && sigaction(sig, Some(&Sigaction::counted()), None).is_ok())
                .then_some((sig, old, had))
        };
        let all = [SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGXFSZ];
        Self(all.into_iter().filter_map(hold).collect())
    }
    /// One that came.
    fn came(&self) -> Option<i32> {
        let mut all = self.0.iter();
        all.find(|own| caught(own.0) != own.2).map(|own| own.0)
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        for (sig, old, _) in &self.0 {
            let _ = sigaction(*sig, Some(old), None);
        }
    }
}
/// The file that a path leads to behind all links, whether it is there or not. None for what
/// stands for an open descriptor, which someone else may be writing to as well.
pub fn behind(path: &Path) -> Option<PathBuf> {
    let mut own = path.to_owned();
    for _ in 0..40 {
        let open = [
            "/dev/fd",
            "/dev/stdin",
            "/dev/stdout",
            "/dev/stderr",
            "/proc",
        ];
        if open.iter().any(|name| own.starts_with(name)) {
            return None;
        }
        let Ok(next) = fs::read_link(&own) else {
            break;
        };
        own = own
            .parent()
            .map_or(next.clone(), |folder| folder.join(next));
    }
    let name = own.file_name()?;
    let folder = own.parent().filter(|own| *own != Path::new(""));
    let folder = folder.unwrap_or(Path::new("."));
    Some(folder.canonicalize().unwrap_or(folder.into()).join(name))
}
impl To {
    fn open(path: &OsStr) -> io::Result<Self> {
        let told = fs::metadata(path);
        let is_file = told.as_ref().map_or(true, Metadata::is_file);
        let target =
            behind(Path::new(path)).filter(|_| is_file && !path.as_bytes().ends_with(b"/"));
        let Some(target) = target else {
            let mut options = File::options();
            options.write(true).create(true).truncate(true).mode(0o666);
            return options.open(path).map(Self::Straight);
        };
        let old = match told {
            Ok(own) => Some(own),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if old.is_some() {
            File::options().write(true).open(&target)?;
        }
        let near = scratch(target.parent().unwrap_or(Path::new("/")));
        let (mut moves, (scratch, file)) = match near {
            Ok(own) => (true, own),
            Err(e) if old.is_none() => return Err(e),
            Err(_) => (false, scratch(&std::env::temp_dir())?),
        };
        if let Some(old) = &old {
            let now = file.metadata()?;
            let same = (old.uid(), old.gid()) == (now.uid(), now.gid());
            moves &= old.nlink() < 2;
            moves = moves && (same || fchown(&file, Some(old.uid()), Some(old.gid())).is_ok());
        }
        Ok(Self::Beside(Box::new(Beside {
            scratch,
            file,
            target,
            old,
            moves,
        })))
    }
    fn write(&mut self, raw: &[u8]) -> io::Result<()> {
        match self {
            Self::Standard => bu_sys::Stdout.write_all(raw),
            Self::Straight(file) => file.write_all(raw),
            Self::Beside(own) => own.file.write_all(raw),
        }
    }
    /// Whether both are the same file, or both are standard output.
    fn is(&self, other: &Self) -> bool {
        let id = |own: Metadata| (own.dev(), own.ino());
        match (self, other) {
            (Self::Standard, Self::Standard) => true,
            (Self::Straight(own), Self::Straight(other)) => {
                let own = own.metadata().ok().map(id);
                own.is_some() && own == other.metadata().ok().map(id)
            }
            (Self::Beside(own), Self::Beside(other)) => {
                let old = own.old.clone().map(id);
                own.target == other.target || old.is_some() && old == other.old.clone().map(id)
            }
            _ => false,
        }
    }
}
impl Beside {
    /// Give the file its new content. `had` are those that this command has written, one of which
    /// can turn out to be this one under another name: then it holds both parts.
    fn settle(self, private: bool, had: &mut Vec<(u64, u64)>) -> Result<()> {
        let now = fs::metadata(&self.target).ok();
        let again = now.is_some_and(|own| had.contains(&(own.dev(), own.ino())));
        if again || !self.moves {
            return self.over(private, again);
        }
        let mode = Permissions::from_mode(rights(self.old.as_ref(), private));
        let moved = || {
            let own = self.file.metadata()?;
            self.file.set_permissions(mode)?;
            fs::rename(self.scratch.path(), &self.target)?;
            Ok((own.dev(), own.ino()))
        };
        match moved() {
            Ok(own) => {
                had.push(own);
                self.scratch.keep().or_else(|e| unwritten(&e))
            }
            // What is mounted on its own can only be written over.
            Err(_) if self.old.is_some() => self.over(private, false),
            Err(e) => unwritten(&e),
        }
    }
    /// Write the new content over the old one, or `behind` it. Until all of it is there, it stays
    /// where it was too, and an error says where that is.
    fn over(self, private: bool, behind: bool) -> Result<()> {
        let path = self.scratch.path().to_owned();
        let open = || {
            // An error up to here leaves the old content as it was.
            self.file.set_permissions(Permissions::from_mode(0o600))?;
            self.file.sync_all()?;
            let folder = path.parent().and_then(|own| File::open(own).ok());
            let _ = folder.map(|own| own.sync_all());
            let from = File::open(&path)?;
            let mut options = File::options();
            let to = options.write(true).append(behind).open(&self.target)?;
            let now = to.metadata()?;
            let mode = match self.old {
                None if private => now.mode() & 0o600,
                _ => rights(Some(&now), private),
            };
            if mode != now.mode() & 0o7777 {
                to.set_permissions(Permissions::from_mode(mode))?;
            }
            Ok((from, to))
        };
        let (mut from, mut to) = open().or_else(|e| unwritten(&e))?;
        let signals = Signals::hold();
        self.scratch.keep().or_else(|e| unwritten(&e))?;
        let mut copy = || {
            if !behind {
                to.set_len(0)?;
            }
            let mut buffer = Secret(vec![0; 1 << 16]);
            loop {
                if signals.came().is_some() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                match from.read(&mut buffer.0)? {
                    0 => return to.sync_all(),
                    size => to.write_all(&buffer.0[..size])?,
                }
            }
        };
        let copied = copy();
        let came = signals.came();
        let told = match copied {
            Ok(()) => fs::remove_file(&path).or_else(|e| unwritten(&e)),
            Err(e) => fail(format!(
                "Error writing output: {}\nThe new content is in {}",
                bu_diag::file_error(&e),
                path.display()
            )),
        };
        drop(signals);
        let Some(sig) = came else {
            return told;
        };
        // The command ends by the signal all the same, once it has said what there is to say.
        if let Err(own) = &told {
            bu_sys::eprintln!("{}", own.text);
        }
        let _ = bu_sys::signal::kill(std::process::id() as i32, sig);
        told.or_else(|_| fail(""))
    }
}
impl Out {
    fn to(to: To) -> Self {
        Self {
            buffer: Vec::new(),
            to,
            failed: None,
            private: false,
            cut: Vec::new(),
            held: false,
        }
    }
    pub fn standard() -> Self {
        Self::to(To::Standard)
    }
    /// Make a file, or take standard output without a name.
    pub fn open(name: &str, path: Option<&OsStr>) -> Result<Self> {
        let Some(path) = path.filter(|own| *own != "-") else {
            return Ok(Self::standard());
        };
        To::open(path).map(Self::to).or_else(|e| {
            let (path, why) = (path.to_string_lossy(), bu_diag::file_error(&e));
            let name = match name {
                "" => String::new(),
                name => format!("{name}: "),
            };
            fail(format!("{name}Can't open \"{path}\" for writing, {why}"))
        })
    }
    pub fn line(&mut self, text: impl AsRef<[u8]>) {
        self.add(text);
        self.add(b"\n");
    }
    pub fn add(&mut self, text: impl AsRef<[u8]>) {
        self.buffer.extend(text.as_ref());
        if self.buffer.len() > 1 << 16 && !self.held {
            self.pass();
        }
    }
    /// The same for a private key, or for what has one, which decides about the rights of a file.
    pub fn secret(&mut self, text: impl AsRef<[u8]>) {
        self.private = true;
        self.add(text);
    }
    /// Write a large piece without a copy of it. An error ends the command.
    pub fn direct(&mut self, raw: &[u8]) -> Result<()> {
        if raw.len() < 1 << 12 {
            self.add(raw);
            return Ok(());
        }
        self.finished()?;
        self.failed = self.to.write(raw).err();
        self.finished()
    }
    /// What another machine sent. A terminal would take some of it for commands, so it gets those
    /// characters as \1B, and a file or a pipe gets all of it as it is.
    pub fn foreign(&mut self, raw: &[u8]) -> Result<()> {
        if !matches!(self.to, To::Standard) || !io::stdout().is_terminal() {
            return self.direct(raw);
        }
        self.cut.extend(raw);
        let near = self.cut.len().saturating_sub(3);
        let first = self.cut[near..].iter().rposition(|b| *b >= 0xc0);
        let whole = first.map(|at| near + at).filter(|at| {
            let size = self.cut[*at].leading_ones() as usize;
            self.cut.len() - at < size.min(4)
        });
        let rest = self.cut.split_off(whole.unwrap_or(self.cut.len()));
        let own = std::mem::replace(&mut self.cut, rest);
        self.add(visible(&own));
        Ok(())
    }
    fn pass(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        let sent = self.to.write(&self.buffer);
        bu_sys::wipe(&mut self.buffer);
        self.buffer.clear();
        self.failed = self.failed.take().or(sent.err());
    }
    /// Write the rest, tell what went wrong, and put a file in its place.
    pub fn close(self) -> Result<()> {
        self.settle(&mut Vec::new())
    }
    fn settle(mut self, had: &mut Vec<(u64, u64)>) -> Result<()> {
        self.finished()?;
        match std::mem::replace(&mut self.to, To::Standard) {
            To::Beside(own) => own.settle(self.private, had),
            _ => Ok(()),
        }
    }
    pub fn finished(&mut self) -> Result<()> {
        self.pass();
        self.failed.take().map_or(Ok(()), |e| unwritten(&e))
    }
}
/// Text without what a terminal takes for a command.
pub fn visible(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in raw.split_inclusive(|b| matches!(b, b'\n' | b'\r' | b'\t')) {
        let (own, end) = match part.split_last() {
            Some((last @ (b'\n' | b'\r' | b'\t'), own)) => (own, vec![*last]),
            _ => (part, Vec::new()),
        };
        out.extend(bu_tls::printable(own));
        out.extend(end);
    }
    out
}
fn unwritten<T>(e: &io::Error) -> Result<T> {
    fail(format!("Error writing output: {}", bu_diag::file_error(e)))
}
impl Drop for Out {
    /// What a command wrote ahead of an error is there all the same, but for a file.
    fn drop(&mut self) {
        match self.to {
            To::Beside(_) => bu_sys::wipe(&mut self.buffer),
            _ => self.pass(),
        }
    }
}
/// The outputs of a command that has several. Two that lead to the same file are one, with both
/// parts, and all of them get their content when all of it is there.
#[derive(Default)]
pub struct Outs {
    all: Vec<Out>,
    /// The numbers of those that wait until all before them are on the disk.
    turns: Vec<usize>,
}
impl Outs {
    /// Open one more, and give its number.
    pub fn open(&mut self, name: &str, path: Option<&OsStr>) -> Result<usize> {
        let mut own = Out::open(name, path)?;
        if let Some(at) = self.all.iter().position(|had| had.to.is(&own.to)) {
            return Ok(at);
        }
        own.held = !self.turns.is_empty();
        self.all.push(own);
        Ok(self.all.len() - 1)
    }
    /// What is opened from here on gets its content only when all before it is on the disk for
    /// good, whatever ends the command or the machine.
    pub fn then(&mut self) {
        self.turns.push(self.all.len());
    }
    pub fn close(mut self) -> Result<()> {
        for own in &mut self.all {
            // What is written straight cannot be taken back, so that waits for its turn.
            if !own.held || matches!(own.to, To::Beside(_)) {
                own.finished()?;
            }
            if let (false, To::Beside(own)) = (self.turns.is_empty(), &own.to) {
                own.file.sync_all().or_else(|e| unwritten(&e))?;
            }
        }
        let mut had = Vec::new();
        let mut folders = BTreeSet::new();
        // A file system that cannot do this for a folder has nothing better.
        let settled = |folders: &mut BTreeSet<PathBuf>| {
            for own in std::mem::take(folders) {
                let _ = File::open(own).and_then(|own| own.sync_all());
            }
        };
        for (at, own) in self.all.into_iter().enumerate() {
            if self.turns.contains(&at) {
                settled(&mut folders);
            }
            if let (false, To::Beside(own)) = (self.turns.is_empty(), &own.to) {
                folders.extend(own.target.parent().map(Path::to_owned));
            }
            #[cfg(test)]
            if LEFT.replace(LEFT.get().saturating_sub(1)) == 0 {
                return fail("ended");
            }
            own.settle(&mut had)?;
        }
        settled(&mut folders);
        Ok(())
    }
}
#[cfg(test)]
thread_local! {
    /// How many more files get their content before the command ends, for tests of what it leaves.
    pub static LEFT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}
impl std::ops::Index<usize> for Outs {
    type Output = Out;
    fn index(&self, at: usize) -> &Out {
        &self.all[at]
    }
}
impl std::ops::IndexMut<usize> for Outs {
    fn index_mut(&mut self, at: usize) -> &mut Out {
        &mut self.all[at]
    }
}

/// A line from an open descriptor, one byte at a time, since what follows it can be for another
/// reader. The other part is whether there was nothing at all.
pub fn line(mut from: impl Read) -> io::Result<(Secret, bool)> {
    let mut own = Secret(Vec::with_capacity(bu_sys::accounts::session::MAX_PASSWORD));
    let mut byte = [0];
    let mut ended = true;
    loop {
        match from.read(&mut byte) {
            Ok(1) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Ok(_) => break,
            Err(e) => return Err(e),
        }
        ended = false;
        if byte[0] == b'\n' {
            break;
        }
        if own.0.len() == own.0.capacity() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        own.0.push(byte[0]);
    }
    if own.0.last() == Some(&b'\r') {
        own.0.pop();
    }
    Ok((own, ended))
}
/// A line for a password, which has to be there.
fn told(from: impl Read) -> Result<Secret> {
    match line(from) {
        Ok((own, false)) => Ok(own),
        _ => Err(fault("Error reading password from BIO")),
    }
}
fn standard_line() -> io::Result<(Secret, bool)> {
    line(bu_sys::stdin_file()?)
}

/// The passwords of openssl-passphrase-options(1ssl): one to read with, and one to write with.
/// Where both come from the same file, they are its first two lines.
pub fn passwords(first: Option<&str>, second: Option<&str>) -> Result<[Option<Secret>; 2]> {
    let mut own = [None, None];
    let mut open: Option<(&str, File)> = None;
    for (at, source) in [first, second].into_iter().enumerate() {
        let Some(source) = source else {
            continue;
        };
        let stuck = |text: String| fail(format!("{text}\nError getting passwords"));
        if open.as_ref().is_some_and(|own| own.0 != source) {
            open = None;
        }
        let mut next = |path: &str, missing: String| {
            if open.is_none() {
                match File::open(path) {
                    Ok(file) => open = Some((source, file)),
                    Err(_) => return Err(fault(missing)),
                }
            }
            open.as_ref()
                .map_or_else(|| fail(""), |(_, file)| told(file))
        };
        let found = if source == "stdin" {
            let own = bu_sys::stdin_file();
            own.map_or_else(|_| fail(""), told)
        } else if let Some(text) = source.strip_prefix("pass:") {
            Ok(Secret(text.as_bytes().to_vec()))
        } else if let Some(name) = source.strip_prefix("env:") {
            use std::os::unix::ffi::OsStringExt;
            match std::env::var_os(name) {
                Some(text) => Ok(Secret(text.into_vec())),
                None => fail(format!("No environment variable {name}")),
            }
        } else if let Some(path) = source.strip_prefix("file:") {
            next(path, format!("Can't open file {path}"))
        } else if let Some(number) = source.strip_prefix("fd:") {
            let missing = format!("Can't access file descriptor {number}");
            match number.parse().ok().and_then(bu_sys::descriptor_path) {
                Some(path) => next(&path, missing),
                None => fail(missing),
            }
        } else if !source.bytes().take(5).any(|b| b == b':') {
            fail("Invalid password argument, missing ':' within the first 5 chars")
        } else {
            fail("Invalid password argument, starting with an unknown word")
        };
        own[at] = match found {
            Ok(own) => Some(own),
            Err(own) => return stuck(own.text),
        };
    }
    Ok(own)
}

/// Ask for a password on the terminal, which does not show it, and once more where a wrong one
/// would lock something up for good. Without a terminal, standard input has it.
pub fn ask(prompt: &str, twice: bool) -> Result<Secret> {
    let tty = File::options().read(true).write(true).open("/dev/tty");
    let one = |prompt: &str| match &tty {
        Ok(tty) => read_password(tty.as_fd(), prompt).ok(),
        Err(_) => {
            bu_sys::eprint!("{prompt}");
            let own = standard_line().ok().filter(|own| !own.1);
            bu_sys::eprintln!();
            own.map(|own| own.0)
        }
    };
    let Some(first) = one(prompt) else {
        return fail("");
    };
    if twice {
        let second = one(&format!("Verifying - {prompt}"));
        if second.is_none_or(|own| own.0 != first.0) {
            // Where the question stood is where the answer goes.
            let said = tty.is_ok_and(|mut own| own.write_all(b"Verify failure\n").is_ok());
            return fail(if said { "" } else { "Verify failure" });
        }
    }
    Ok(first)
}
/// The fewest bytes that the password of a new file can have.
pub const FEWEST: usize = 4;
/// A password for a new private key.
pub fn new_password(given: Option<Secret>) -> Result<Secret> {
    match given {
        Some(own) => Ok(own),
        None => match ask("Enter PEM pass phrase:", true)? {
            own if own.0.len() < FEWEST => {
                fail(format!("The password needs at least {FEWEST} characters"))
            }
            own => Ok(own),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let own = std::env::temp_dir().join(format!("openssl-{name}-{}", std::process::id()));
            fs::create_dir(&own).unwrap();
            Self(own)
        }
        fn write(&self, name: &str, text: &str) -> PathBuf {
            let own = self.0.join(name);
            fs::write(&own, text).unwrap();
            own
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_changes_only_at_the_end() {
        let folder = Folder::new("end");
        let old = folder.write("old", "old");
        fs::set_permissions(&old, Permissions::from_mode(0o604)).unwrap();
        let mut out = Out::open("", Some(old.as_os_str())).unwrap();
        out.add("new");
        out.finished().unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"old");
        drop(out);
        assert_eq!(fs::read(&old).unwrap(), b"old");
        // Nothing stays beside it.
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);

        let mut out = Out::open("", Some(old.as_os_str())).unwrap();
        out.secret("new");
        out.close().unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"new");
        assert_eq!(fs::metadata(&old).unwrap().mode() & 0o777, 0o600);
        let new = folder.0.join("new");
        let mut out = Out::open("", Some(new.as_os_str())).unwrap();
        out.secret("key");
        out.close().unwrap();
        assert_eq!(fs::metadata(&new).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn two_names_of_one_file() {
        let folder = Folder::new("names");
        let old = folder.write("old", "old");
        let (link, hard) = (folder.0.join("link"), folder.0.join("hard"));
        std::os::unix::fs::symlink("old", &link).unwrap();
        fs::hard_link(&old, &hard).unwrap();
        for other in [&old, &link, &hard, &folder.0.join("../").join(&old)] {
            let mut outs = Outs::default();
            let first = outs.open("", Some(old.as_os_str())).unwrap();
            let second = outs.open("", Some(other.as_os_str())).unwrap();
            outs[first].add("one ");
            outs[second].add("two");
            outs.close().unwrap();
            assert_eq!(fs::read(&old).unwrap(), b"one two");
            assert_eq!(fs::read(&hard).unwrap(), b"one two");
        }
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    }

    #[test]
    fn passwords_from_one_file() {
        let folder = Folder::new("passwords");
        let source =
            |name: &str, text: &str| format!("file:{}", folder.write(name, text).to_str().unwrap());
        let two = source("two", "one\r\ntwo\nmore\n");
        let [first, second] = passwords(Some(&two), Some(&two)).unwrap();
        assert_eq!(first.unwrap().0, b"one");
        assert_eq!(second.unwrap().0, b"two");
        // An empty line is a password, and a line that is not there is none.
        let empty = source("empty", "\n");
        assert_eq!(
            passwords(Some(&empty), None).unwrap()[0]
                .as_ref()
                .unwrap()
                .0,
            b""
        );
        assert!(passwords(Some(&empty), Some(&empty)).is_err());
        assert!(passwords(Some(&source("nothing", "")), None).is_err());
    }

    #[test]
    fn objects_end_where_they_end() {
        let folder = Folder::new("objects");
        let one = "-----BEGIN A-----\nAA==\n-----END A-----\n";
        let two = "-----BEGIN B-----\r\nAA==\r\n-----END B-----";
        let own = folder.write("own", &format!("{one}{two} more\nand more"));
        let has = |what: &'static str| move |raw: &[u8]| raw.starts_with(what.as_bytes());
        let found = first(Some(own.as_os_str()), false, has("-----BEGIN B")).unwrap();
        assert!(found.starts_with(format!("{one}{two}").as_bytes()));
        assert!(!found.ends_with(b"and more"));
        let der = folder.write("der", "\x30\x02ab and more");
        assert_eq!(
            first(Some(der.as_os_str()), true, |_| false).unwrap(),
            b"0\x02ab"
        );
    }

    #[test]
    fn what_a_terminal_does_not_get() {
        let raw = "a\x1b[31m\r\n\tb\u{e9}\x7f\n".as_bytes();
        assert_eq!(visible(raw), "a\\1B[31m\r\n\tb\u{e9}\\7F\n".as_bytes());
    }
}
