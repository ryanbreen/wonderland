//! Files, streams, and passwords.
use super::{fail, Result};
use bu_sys::accounts::session::{read_password, Secret};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::{fd::AsFd, unix::fs::OpenOptionsExt},
};

/// The most that is read of a file with keys, certificates, or settings.
const LIMIT: u64 = 1 << 26;

/// All of a file, or of standard input. There is room for a key at first, so that no piece of it
/// stays behind in memory that was too small.
pub fn read(path: Option<&OsStr>) -> io::Result<Vec<u8>> {
    let mut raw = Vec::with_capacity(1 << 16);
    match path {
        Some(path) => File::open(path)?.take(LIMIT + 1).read_to_end(&mut raw)?,
        None => bu_sys::stdin()?.take(LIMIT + 1).read_to_end(&mut raw)?,
    };
    if raw.len() as u64 > LIMIT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(raw)
}

/// A file of any size, or standard input, to read bit by bit.
pub fn source(path: Option<&OsStr>) -> io::Result<Box<dyn Read>> {
    Ok(match path {
        Some(path) => Box::new(File::open(path)?),
        None => Box::new(bu_sys::stdin()?),
    })
}

/// Where a command writes: a file, or standard output. What is in the buffer goes out when it is
/// closed, and an error is one of the command.
pub struct Out {
    buffer: Vec<u8>,
    to: Option<File>,
    failed: Option<io::Error>,
}
impl Out {
    pub fn standard() -> Self {
        Self {
            buffer: Vec::new(),
            to: None,
            failed: None,
        }
    }
    /// Make a file, or take standard output without a name. A file for a private key is for its
    /// owner alone, also where it was there before with more rights.
    pub fn open(name: &str, path: Option<&OsStr>, private: bool) -> Result<Self> {
        let mut own = Self::standard();
        let Some(path) = path.filter(|own| *own != "-") else {
            return Ok(own);
        };
        let mut options = File::options();
        options.write(true).create(true).truncate(true);
        options.mode(if private { 0o600 } else { 0o666 });
        let file = options.open(path).and_then(|file| {
            if private && file.metadata()?.is_file() {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            Ok(file)
        });
        match file {
            Ok(file) => {
                own.to = Some(file);
                Ok(own)
            }
            Err(e) => {
                let (path, why) = (path.to_string_lossy(), bu_diag::file_error(&e));
                let name = match name {
                    "" => String::new(),
                    name => format!("{name}: "),
                };
                fail(format!("{name}Can't open \"{path}\" for writing, {why}"))
            }
        }
    }
    /// Go on at the end of a file that this command has just written a key to.
    pub fn append(path: Option<&OsStr>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::standard());
        };
        let mut own = Self::standard();
        match File::options().append(true).open(path) {
            Ok(file) => own.to = Some(file),
            Err(e) => {
                let (path, why) = (path.to_string_lossy(), bu_diag::file_error(&e));
                return fail(format!("Can't open \"{path}\" for writing, {why}"));
            }
        }
        Ok(own)
    }
    pub fn line(&mut self, text: impl AsRef<[u8]>) {
        self.add(text);
        self.add(b"\n");
    }
    pub fn add(&mut self, text: impl AsRef<[u8]>) {
        self.buffer.extend(text.as_ref());
        if self.buffer.len() > 1 << 16 {
            self.pass();
        }
    }
    /// Write a large piece without a copy of it. An error ends the command.
    pub fn direct(&mut self, raw: &[u8]) -> Result<()> {
        if raw.len() < 1 << 12 {
            self.add(raw);
            return Ok(());
        }
        self.finished()?;
        let sent = match &mut self.to {
            Some(file) => file.write_all(raw),
            None => bu_sys::Stdout.write_all(raw),
        };
        self.failed = sent.err();
        self.finished()
    }
    fn pass(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        let sent = match &mut self.to {
            Some(file) => file.write_all(&self.buffer),
            None => bu_sys::Stdout.write_all(&self.buffer),
        };
        bu_sys::wipe(&mut self.buffer);
        self.buffer.clear();
        self.failed = self.failed.take().or(sent.err());
    }
    /// Write the rest, and tell what went wrong.
    pub fn close(mut self) -> Result<()> {
        self.finished()
    }
    pub fn finished(&mut self) -> Result<()> {
        self.pass();
        match self.failed.take() {
            Some(e) => fail(format!("Error writing output: {}", bu_diag::file_error(&e))),
            None => Ok(()),
        }
    }
}
impl Drop for Out {
    /// What a command wrote ahead of an error is there all the same.
    fn drop(&mut self) {
        self.pass();
    }
}

/// A line from an open descriptor, one byte at a time, since what follows it can be for another
/// reader. The other part is whether there was nothing at all.
fn line(mut from: impl Read) -> io::Result<(Secret, bool)> {
    let mut own = Secret(Vec::with_capacity(bu_sys::accounts::session::MAX_PASSWORD));
    let mut byte = [0];
    let mut ended = true;
    while from.read(&mut byte)? == 1 {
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
fn standard_line() -> io::Result<(Secret, bool)> {
    line(File::from(io::stdin().as_fd().try_clone_to_owned()?))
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
        let read = |path: &str, open: &mut Option<(&str, File)>| {
            let mut file = match open.take() {
                Some((_, file)) => file,
                None => File::open(path)?,
            };
            let (text, _) = line(&mut file)?;
            Ok::<_, io::Error>((text, file))
        };
        let stuck = |text: String| fail(format!("{text}\nError getting passwords"));
        let same = open.as_ref().is_some_and(|own| own.0 == source);
        if !same {
            open = None;
        }
        own[at] = Some(if source == "stdin" {
            match standard_line() {
                Ok((own, _)) => own,
                Err(_) => return stuck("Error reading password from BIO".into()),
            }
        } else if let Some(text) = source.strip_prefix("pass:") {
            Secret(text.as_bytes().to_vec())
        } else if let Some(name) = source.strip_prefix("env:") {
            use std::os::unix::ffi::OsStringExt;
            match std::env::var_os(name) {
                Some(text) => Secret(text.into_vec()),
                None => return stuck(format!("No environment variable {name}")),
            }
        } else if let Some(path) = source.strip_prefix("file:") {
            match read(path, &mut open) {
                Ok((text, file)) => {
                    open = Some((source, file));
                    text
                }
                Err(_) => return stuck(format!("Can't open file {path}")),
            }
        } else if let Some(number) = source.strip_prefix("fd:") {
            let path = number.parse().ok().and_then(bu_sys::descriptor_path);
            match path.and_then(|path| read(&path, &mut open).ok()) {
                Some((text, file)) => {
                    open = Some((source, file));
                    text
                }
                None => return stuck(format!("Can't access file descriptor {number}")),
            }
        } else if !source.bytes().take(5).any(|b| b == b':') {
            return stuck("Invalid password argument, missing ':' within the first 5 chars".into());
        } else {
            return stuck("Invalid password argument, starting with an unknown word".into());
        });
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
