//! Copies with the older protocol: a scp at each end, and records of `bu_ssh::scp` between them.
//!
//! No target is emptied when it is opened. The copy goes over what is there, and the target gets its
//! length once all of the copy is in it, so one that breaks off leaves a file as long as it was.
use bu_diag::file_error;
use bu_glob::{Pattern, Text, QUOTED};
use bu_sftp::{
    copy::{fits, kept, less, How, FOLDER, OWN, RIGHTS},
    local,
    meter::Meter,
    paths, shown, stop,
};
use bu_ssh::{
    log,
    scp::{answer, line, Answer, Record},
    sftp::Carrier,
};
use std::{
    fs::{self, DirBuilder, File, FileTimes, OpenOptions, Permissions},
    io::{self, ErrorKind, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

/// The two sides can say nothing more to one another. The user knows why.
#[derive(Debug)]
pub struct Over;
type Result<T> = std::result::Result<T, Over>;

/// How much of a file is read at once.
const ROOM: usize = 64 << 10;
const MISMATCH: &str = "protocol error: filename does not match request";
/// The most names that braces can make.
const MOST: usize = 10_000;

/// The names that a path can have, as the shell of the server reads it.
pub struct Names {
    /// Whether each can be hidden, its pattern, and the name that it is where no file fits that.
    all: Vec<(bool, Pattern, Vec<u8>)>,
    /// Whether the path can stand for what is in a folder, and not for the folder.
    inside: bool,
}
impl Names {
    /// None if the braces stand for too many.
    pub fn new(path: &[u8]) -> Option<Self> {
        let mut inside = false;
        let mut name = |path: Text| {
            let bytes = path.bytes();
            let end = bytes
                .iter()
                .rposition(|b| *b != b'/')
                .map_or(0, |at| at + 1);
            let start = bytes[..end].iter().rposition(|b| *b == b'/');
            let name = path.range(start.map_or(0, |at| at + 1)..end);
            if paths::inner(name.bytes()).is_none() {
                inside = true;
                return None;
            }
            // Only the server knows what the name of a home folder is, or that of a variable.
            let home = start.is_none() && name.bytes().first() == Some(&b'~') && !name.is_quoted(0);
            let dot = name.bytes().first() == Some(&b'.');
            (!home).then(|| (dot, paths::one(&name), name.bytes))
        };
        let path = unquoted(path);
        let mut paths = path.braces(MOST)?;
        // Not every shell knows braces.
        paths.push(path);
        let all = paths.into_iter().filter_map(&mut name).collect();
        Some(Self { all, inside })
    }
    fn has(&self, name: &[u8]) -> bool {
        if name == b"." {
            return self.inside;
        }
        // As in a shell, * does not stand for a hidden file.
        let hidden = name.starts_with(b".");
        let mut all = self.all.iter();
        all.any(|(dot, pattern, own)| name == own || (*dot || !hidden) && pattern.matches(name))
    }
}
/// Whether a word of the shell stands for paths that begin in the current folder, as far as the word
/// tells: a value that the shell puts in its place can be any path. None if its braces stand for
/// paths of both kinds, or for too many.
pub fn begins_here(word: &[u8]) -> Option<bool> {
    let word = word.trim_ascii_start();
    let here = |path: &Text| {
        let start = path.bytes().split(|b| *b == b'/').next();
        match start.and_then(|start| start.first()) {
            None => false,
            Some(b'$' | b'`') => path.is_quoted(0),
            // No user has a colon in the name.
            Some(b'~') => path.is_quoted(0) || start.is_some_and(|start| start.contains(&b':')),
            Some(_) => true,
        }
    };
    let word = unquoted(word);
    let mut paths = word.braces(MOST)?;
    // A shell can take braces for letters, and scp then what is before a colon for a host.
    let mut start = word.bytes().split(|b| *b == b'/');
    if start.next().is_some_and(|start| start.contains(&b':')) {
        paths.push(word);
    }
    let first = paths.first().is_some_and(here);
    paths
        .iter()
        .all(|path| here(path) == first)
        .then_some(first)
}
/// A word of the shell, with the bytes marked that a quote takes the meaning from.
pub fn unquoted(word: &[u8]) -> Text {
    let mut text = Text::default();
    let mut quote = None;
    let mut bytes = word.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match (quote, byte) {
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(open), _) if open == byte => quote = None,
            (None, b'\\') => text.push(bytes.next().unwrap_or(byte), QUOTED),
            (Some(b'"'), b'\\') => {
                let next = bytes.next_if(|next| b"\\\"$`".contains(next));
                text.push(next.unwrap_or(byte), QUOTED);
            }
            // These keep their meaning there.
            (Some(b'"'), b'$' | b'`') => text.push(byte, 0),
            (quote, byte) => text.push(byte, if quote.is_some() { QUOTED } else { 0 }),
        }
    }
    text
}

/// One end of a copy.
pub struct End<'a, C> {
    pub peer: &'a mut C,
    /// Another scp started this one, and tells the user what is wrong.
    pub far: bool,
    pub how: How,
    pub meter: &'a mut Meter,
    /// Whether nothing went wrong so far.
    pub fine: bool,
}
/// A time that a system can have.
fn time(seconds: u64) -> Option<std::time::SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}
fn failed(path: &Path, error: &io::Error) -> String {
    format!("{}: {}", local(path), file_error(error))
}
impl<C: Carrier> End<'_, C> {
    fn tell(&self, text: &[u8]) {
        if !self.far {
            log::plain(&shown(text));
        }
    }
    /// Something is wrong with one file: tell this side's user and the other side.
    pub fn trouble(&mut self, text: &str) -> Result<()> {
        self.fine = false;
        self.tell(text.as_bytes());
        let text = format!("scp: {}", shown(text.as_bytes()));
        self.send(&Record::Warning(text.into()).line())
    }
    /// The same with all of it.
    fn wrong<T>(&mut self, text: &str) -> Result<T> {
        self.trouble(text)?;
        self.done(|peer| peer.flush())?;
        Err(Over)
    }
    /// Whether a step with the other side went well. If not, the two have lost one another.
    fn done<T>(&mut self, step: impl FnOnce(&mut C) -> bu_ssh::Result<T>) -> Result<T> {
        step(self.peer).map_err(|_| self.lost())
    }
    fn lost(&self) -> Over {
        if !stop::ends() {
            self.tell(b"lost connection");
        }
        Over
    }
    fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.done(|peer| peer.write(bytes))
    }
    /// Whether the other side takes what it was told. The reason against it has been told.
    pub fn agreed(&mut self) -> Result<bool> {
        match self.done(|peer| answer(peer))? {
            Some(Answer::Yes) => Ok(true),
            Some(Answer::No(why)) => {
                self.fine = false;
                self.tell(&why);
                Ok(false)
            }
            Some(Answer::Fatal(why)) => {
                self.tell(&why);
                Err(Over)
            }
            None => Err(self.lost()),
        }
    }

    /// Send a file or a folder.
    pub fn give(&mut self, path: &Path, deep: usize) -> Result<()> {
        // A pipe that nobody writes to does not hold the program up.
        let mut options = OpenOptions::new();
        options.read(true);
        options.custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
        let opened = options.open(path);
        let (mut file, status) = match opened.and_then(|file| Ok((file.metadata()?, file))) {
            Ok((status, file)) => (file, status),
            Err(error) => return self.trouble(&failed(path, &error)),
        };
        let folder = status.is_dir() && self.how.recurses;
        if !status.is_file() && !folder {
            return self.trouble(&format!("{}: not a regular file", local(path)));
        }
        if !fits(deep) {
            return self.trouble(&format!(
                "{}: too many folders within one another",
                local(path)
            ));
        }
        let entries = match folder.then(|| fs::read_dir(path)) {
            Some(Err(error)) => return self.trouble(&failed(path, &error)),
            Some(Ok(entries)) => Some(entries),
            None => None,
        };
        let known = kept(&status);
        if let (true, Some((accessed, modified))) = (self.how.keeps, known.times) {
            let (modified, accessed) = (modified.into(), accessed.into());
            self.send(&Record::Times { modified, accessed }.line())?;
            if !self.agreed()? {
                return Ok(());
            }
        }
        // What is in a folder goes to the target itself where the path has no name for a copy.
        let name = paths::inner(path.as_os_str().as_bytes()).unwrap_or(b".");
        let name = name.to_vec();
        let (mode, size) = (known.mode.unwrap_or(0), status.len());
        let Some(entries) = entries else {
            self.send(&Record::File { mode, size, name }.line())?;
            if self.agreed()? {
                self.meter
                    .begin(paths::base(path.as_os_str().as_bytes()), 0, size);
                let sent = self.pour(&mut file, size);
                self.meter.end();
                match sent? {
                    Ok(()) => self.send(&[0])?,
                    Err(error) => self.trouble(&failed(path, &error))?,
                }
                self.agreed()?;
            }
            return Ok(());
        };
        self.send(&Record::Folder { mode, name }.line())?;
        if !self.agreed()? {
            return Ok(());
        }
        for entry in entries {
            match entry {
                Ok(entry) => self.give(&entry.path(), deep + 1)?,
                Err(error) => {
                    self.trouble(&failed(path, &error))?;
                    break;
                }
            }
        }
        self.send(&Record::End.line())?;
        self.agreed().map(drop)
    }
    /// Send as many bytes as the other side was told. Zeros stand for those that cannot be read, and
    /// the error follows them.
    fn pour(&mut self, file: &mut File, size: u64) -> Result<io::Result<()>> {
        let mut buffer = vec![0; ROOM];
        let (mut left, mut result) = (size, Ok(()));
        while left > 0 {
            let most = usize::try_from(left).unwrap_or(ROOM).min(ROOM);
            let mut size = most;
            if result.is_ok() {
                match file.read(&mut buffer[..most]) {
                    Ok(0) => result = Err(io::Error::other("the file ended before its size")),
                    Ok(read) => size = read,
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) => result = Err(error),
                }
                if result.is_err() {
                    buffer.fill(0);
                }
            }
            self.done(|peer| peer.write_both(&[], &buffer[..size]))?;
            left -= size as u64;
            self.meter.add(size);
        }
        Ok(result)
    }

    /// Receive all that comes. `names` has what this side asked for. False says that nothing came.
    pub fn take(&mut self, to: &Path, names: Option<&Names>) -> Result<bool> {
        let folder = to.is_dir();
        let mut first = true;
        while self.next(to, folder, names, first, 0)? {
            first = false;
        }
        Ok(!first)
    }
    /// Receive the next file or folder, for a folder or in the place of `to`. False says that there
    /// is none.
    fn next(
        &mut self,
        to: &Path,
        folder: bool,
        names: Option<&Names>,
        first: bool,
        deep: usize,
    ) -> Result<bool> {
        let mut times = None;
        loop {
            let Some(line) = self.done(|peer| line(peer))? else {
                // It can end only where nothing is open.
                return if deep == 0 {
                    Ok(false)
                } else {
                    Err(self.lost())
                };
            };
            let (mode, size, name) = match Record::read(&line) {
                Ok(Record::Warning(why)) => {
                    self.fine = false;
                    self.tell(&why);
                    continue;
                }
                Ok(Record::Fatal(why)) => {
                    self.tell(&why);
                    return Err(Over);
                }
                Ok(Record::Times { modified, accessed }) => {
                    let both = time(accessed).zip(time(modified));
                    times = both.map(|(accessed, modified)| {
                        FileTimes::new()
                            .set_accessed(accessed)
                            .set_modified(modified)
                    });
                    self.send(&[0])?;
                    continue;
                }
                // The one who opened the folder answers.
                Ok(Record::End) if deep > 0 => return Ok(false),
                Ok(Record::End) => {
                    self.send(&[0])?;
                    return Ok(false);
                }
                Ok(Record::Folder { .. }) if !self.how.recurses => {
                    return self.wrong("protocol error: received directory without -r");
                }
                Ok(Record::Folder { mode, name }) if deep == 0 || name != b"." => {
                    (mode, None, name)
                }
                Ok(Record::Folder { .. }) => return self.wrong("error: unexpected filename: ."),
                Ok(Record::File { mode, size, name }) => (mode, Some(size), name),
                Err(why) => return self.wrong(&why),
            };
            // The name of a folder that gets another one here can be any.
            if names.is_some_and(|names| (folder || size.is_some()) && !names.has(&name)) {
                return self.wrong(MISMATCH);
            }
            let to = match folder && name != b"." {
                true => to.join(bu_sys::os_str(&name)),
                false => to.to_owned(),
            };
            if !folder && !first {
                // The second of two files would take the place of the first.
                self.trouble(&format!("{}: Not a directory", local(&to)))?;
            } else if let Some(size) = size {
                self.fill(&to, &name, mode & RIGHTS, size, times)?;
            } else {
                self.unpack(&to, mode & FOLDER, times, deep)?;
            }
            return Ok(true);
        }
    }
    fn unpack(
        &mut self,
        to: &Path,
        mode: u32,
        times: Option<FileTimes>,
        deep: usize,
    ) -> Result<()> {
        if !fits(deep) {
            return self.trouble(&format!(
                "{}: too many folders within one another",
                local(to)
            ));
        }
        let made = DirBuilder::new().mode(mode | OWN).create(to);
        // One that is there already gets the files.
        if let (Err(error), false) = (&made, to.is_dir()) {
            return self.trouble(&match error.kind() {
                ErrorKind::AlreadyExists => format!("{}: Not a directory", local(to)),
                _ => failed(to, error),
            });
        }
        self.send(&[0])?;
        while self.next(to, true, None, true, deep + 1)? {}
        let finish = || -> io::Result<()> {
            if let Some(times) = times {
                File::open(to)?.set_times(times)?;
            }
            // Without -p, a folder that was there keeps its rights.
            let rights = match (self.how.keeps, made.is_ok()) {
                (true, _) => Some(mode),
                (false, true) => less(fs::metadata(to)?.permissions().mode(), mode),
                (false, false) => None,
            };
            match rights {
                Some(rights) => fs::set_permissions(to, Permissions::from_mode(rights)),
                None => Ok(()),
            }
        };
        match finish() {
            Ok(()) => self.send(&[0]),
            Err(error) => self.trouble(&failed(to, &error)),
        }
    }
    fn fill(
        &mut self,
        to: &Path,
        name: &[u8],
        mode: u32,
        size: u64,
        times: Option<FileTimes>,
    ) -> Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        let opened = options.mode(mode | 0o200).open(to);
        // A file that was no longer than the copy has only what others add behind it.
        let (own, longer) = match opened.and_then(|own| Ok((own.metadata()?, own))) {
            Ok((status, own)) => (own, status.is_file() && status.len() > size),
            Err(error) => return self.trouble(&failed(to, &error)),
        };
        self.send(&[0])?;
        self.meter.begin(name, 0, size);
        let written = self.drain(&own, size);
        self.meter.end();
        let written = written?;
        // What the other side could not read, it says now. Then the file keeps its length.
        let whole = self.agreed()?;
        let finish = || -> io::Result<()> {
            written?;
            if whole && longer {
                own.set_len(size)?;
            }
            if whole && self.how.keeps {
                own.set_permissions(Permissions::from_mode(mode))?;
            }
            match times {
                Some(times) if whole => own.set_times(times),
                _ => Ok(()),
            }
        };
        match finish() {
            Ok(()) => self.send(&[0]),
            Err(error) => self.trouble(&failed(to, &error)),
        }
    }
    /// Write what comes to a file. After an error, the rest is read all the same.
    fn drain(&mut self, mut own: &File, size: u64) -> Result<io::Result<()>> {
        let (mut left, mut result) = (size, Ok(()));
        while left > 0 {
            let there = match self.peer.wait(1) {
                Ok(there) if !there.is_empty() => there,
                _ => return Err(self.lost()),
            };
            let size = usize::try_from(left).map_or(there.len(), |left| left.min(there.len()));
            if result.is_ok() {
                result = own.write_all(&there[..size]);
            }
            self.done(|peer| peer.done(size))?;
            left -= size as u64;
            self.meter.add(size);
        }
        Ok(result)
    }

    /// Hand all that comes on to another computer.
    pub fn pass<D: Carrier>(&mut self, two: &mut End<'_, D>, names: Option<&Names>) -> Result<()> {
        let mut deep = 0;
        loop {
            let Some(line) = self.done(|peer| line(peer))? else {
                return if deep == 0 { Ok(()) } else { Err(self.lost()) };
            };
            let record = match Record::read(&line) {
                Ok(Record::Warning(why)) => {
                    self.fine = false;
                    self.tell(&why);
                    continue;
                }
                Ok(Record::Fatal(why)) => {
                    self.tell(&why);
                    return Err(Over);
                }
                Ok(record) => record,
                Err(why) => return self.wrong(&why),
            };
            match &record {
                Record::End if deep == 0 => {
                    return self.wrong("protocol error: E without a folder")
                }
                Record::Folder { name, .. } | Record::File { name, .. }
                    if deep == 0 && names.is_some_and(|names| !names.has(name)) =>
                {
                    return self.wrong(MISMATCH);
                }
                _ => {}
            }
            two.send(&record.line())?;
            let taken = two.agreed()?;
            match (&record, taken) {
                (Record::Folder { .. }, true) => deep += 1,
                (Record::End, _) => deep -= 1,
                _ => {}
            }
            match taken {
                true => self.send(&[0])?,
                false => self.send(&Record::Warning(b"scp: not taken".to_vec()).line())?,
            }
            let (Record::File { size, name, .. }, true) = (&record, taken) else {
                continue;
            };
            self.meter.begin(name, 0, *size);
            let mut left = *size;
            while left > 0 {
                let there = match self.peer.wait(1) {
                    Ok(there) if !there.is_empty() => there,
                    _ => return Err(self.lost()),
                };
                let size = usize::try_from(left).map_or(there.len(), |left| left.min(there.len()));
                two.done(|peer| peer.write_both(&[], &there[..size]))?;
                self.done(|peer| peer.done(size))?;
                left -= size as u64;
                self.meter.add(size);
            }
            self.meter.end();
            match self.agreed()? {
                true => two.send(&[0])?,
                false => two.send(&Record::Warning(b"scp: not whole".to_vec()).line())?,
            }
            two.agreed()?;
            self.send(&[0])?;
        }
    }
}

#[test]
fn a_server_gives_only_names_that_were_asked_for() {
    let has = |path: &str, name: &str| {
        let names = Names::new(path.as_bytes()).unwrap();
        names.has(name.as_bytes())
    };
    for (path, name) in [
        ("a/o?/", "ox"),
        ("'my file'", "my file"),
        ("\"my \\\"file\"", "my \"file"),
        ("my\\ file", "my file"),
        ("{a,b}/{c,d*}", "dx"),
        ("~una/x", "x"),
        (".*", ".x"),
        ("'~'", "~"),
        ("'*'", "*"),
        // A shell leaves what fits no file as it is, and some know no braces.
        ("a/photo[1].jpg", "photo[1].jpg"),
        ("a/photo[1].jpg", "photo1.jpg"),
        ("x{1,2}", "x{1,2}"),
        ("", "."),
        ("a/.", "."),
        ("a/../", "."),
    ] {
        assert!(has(path, name), "{path} {name}");
    }
    for (path, name) in [
        ("a", "b"),
        ("*", ".ssh"),
        ("'*'", "x"),
        ("~", "una"),
        ("~", "~"),
        ("", "x"),
        ("a b", "b"),
        ("a", "."),
        (".*", "."),
        ("~", "."),
        ("photo[1].jpg", "photo[2].jpg"),
    ] {
        assert!(!has(path, name), "{path} {name}");
    }
}
#[test]
fn a_word_tells_whether_its_paths_begin_in_the_current_folder() {
    for word in [
        "a",
        "-a",
        "'-a'",
        "a:b",
        "*",
        "[ab]:c",
        "'~'",
        "'$a'",
        "\\$a",
        "\"\\$a\"",
        "{a,\\$b}.c",
        "~:a",
        "{a,b:c}",
        ".",
    ] {
        assert_eq!(begins_here(word.as_bytes()), Some(true), "{word}");
    }
    for word in [
        "",
        "/a",
        "'/a:b'",
        "~",
        "~una/a:b",
        "$a",
        "\"$a\":b",
        "{/a,/b:c}",
        "/{a,b:c}",
        " /a",
    ] {
        assert_eq!(begins_here(word.as_bytes()), Some(false), "{word}");
    }
    for word in [
        "{/a,b}",
        "{/a,b:c}",
        "{~,b:c}",
        "{$a,$b}:c",
        "{\\$a,$b}",
        "{,a:b}",
    ] {
        assert_eq!(begins_here(word.as_bytes()), None, "{word}");
    }
}
