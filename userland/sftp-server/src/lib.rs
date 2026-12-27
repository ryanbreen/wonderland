//! sftp-server(8): the server's side of SFTP (draft-ietf-secsh-filexfer-02), which sshd(8) starts
//! for sftp(1) and scp(1), and which is built into our sshd too.
#![forbid(unsafe_code)]

mod codec;
#[cfg(test)]
mod host_tests;
mod serve;

pub use serve::serve;

use bu_ssh::{
    config::shown,
    letters,
    log::{self, Level},
};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::PathBuf,
    process::ExitCode,
};

/// What the command line asks for.
pub enum Task {
    Serve(Terms),
    /// List the requests that -P and -p know.
    List,
}
/// What the server does, and what it refuses.
#[derive(Default)]
pub struct Terms {
    /// Who is served.
    user: String,
    log: Log,
    reads_only: bool,
    denied: Vec<Vec<u8>>,
    allowed: Option<Vec<Vec<u8>>>,
    mask: Option<u32>,
    start: Option<PathBuf>,
}
impl Terms {
    /// Why a request with this name is refused, if it is.
    fn refuses(&self, name: &str, writes: bool) -> Option<String> {
        let within = |list: &[Vec<u8>]| list.iter().any(|own| own == name.as_bytes());
        Some(match () {
            () if within(&self.denied) => format!("Refusing denylisted {name} request"),
            () if self.allowed.as_deref().is_some_and(|list| !within(list)) => {
                format!("Refusing non-allowlisted {name} request")
            }
            () if self.reads_only && writes => {
                format!("Refusing {name} request in read-only mode")
            }
            () => return None,
        })
    }
}
/// Where the log goes, and how much of it.
struct Log {
    level: Level,
    /// The number of the facility in the system's log, unless standard error gets it all.
    facility: Option<u8>,
}
impl Default for Log {
    fn default() -> Self {
        Self {
            level: Level::Error,
            facility: Some(4),
        }
    }
}
impl Log {
    fn at(&self, level: Level, text: impl FnOnce() -> String) {
        if level > self.level {
            return;
        }
        let text = text();
        match self.facility {
            None => log::write(&text),
            Some(facility) => {
                let grade = match level {
                    Level::Info | Level::Verbose => 6,
                    Level::Debug | Level::Debug2 | Level::Debug3 => 7,
                    _ => 3,
                };
                let tag = format!("sftp-server[{}]", std::process::id());
                // There is nobody to tell when the system has no log.
                let _ = bu_syslog::local(facility * 8 + grade, tag.as_bytes(), text.as_bytes());
            }
        }
    }
}

const USAGE: &str = "\
usage: sftp-server [-ehR] [-d start_directory] [-f log_facility] [-l log_level]
	[-P denied_requests] [-p allowed_requests] [-u umask]
       sftp-server -Q protocol_feature";
/// Take the words of the command line, without the name of the program, or say what is wrong with
/// them, and which status that has. The user is the one who will be served.
pub fn read(words: &[Vec<u8>], user: &str) -> Result<Task, (String, u8)> {
    let usage = || (USAGE.to_owned(), 1);
    let mut terms = Terms {
        user: user.to_owned(),
        ..Terms::default()
    };
    let (given, _) = letters::read(words, b"ehR", b"dflPpQu").ok_or_else(usage)?;
    let mut lists = false;
    let mut facility = 4;
    let mut standard = false;
    for one in &given {
        let text = shown(one.value);
        let upper = one.value.to_ascii_uppercase();
        let names = || {
            let names = one.value.split(|b| *b == b',');
            let names: Vec<_> = names.filter(|name| !name.is_empty()).collect();
            let known = |name: &&[u8]| codec::REQUESTS.iter().any(|own| own.0.as_bytes() == *name);
            match names.iter().find(|name| !known(name)) {
                // Whoever refuses a request and misspells it would not learn that it is allowed.
                Some(name) => Err((format!("Unknown request \"{}\"", shown(name)), 1)),
                None => Ok(names.into_iter().map(<[u8]>::to_vec).collect::<Vec<_>>()),
            }
        };
        match one.letter {
            b'e' => standard = true,
            b'R' => terms.reads_only = true,
            b'd' => terms.start = Some(folder(one.value, user).map_err(|why| (why, 255))?),
            // A second list in the place of the first one would allow what that refused.
            b'P' | b'p' if given.iter().filter(|own| own.letter == one.letter).count() > 1 => {
                let letter = char::from(one.letter);
                return Err((format!("-{letter} can be given only once"), 255));
            }
            b'P' => terms.denied = names()?,
            b'p' => terms.allowed = Some(names()?),
            b'Q' if one.value == b"requests" => lists = true,
            b'Q' => return Err(("Invalid query type".into(), 1)),
            b'l' => {
                terms.log.level = match &upper[..] {
                    b"QUIET" => Level::Quiet,
                    b"FATAL" => Level::Fatal,
                    b"ERROR" => Level::Error,
                    b"INFO" => Level::Info,
                    b"VERBOSE" => Level::Verbose,
                    b"DEBUG" | b"DEBUG1" | b"DEBUG2" | b"DEBUG3" => Level::Debug,
                    _ => return Err((format!("Invalid log level \"{text}\""), 1)),
                };
            }
            b'f' => {
                facility = match &upper[..] {
                    b"USER" => 1,
                    b"DAEMON" => 3,
                    b"AUTH" => 4,
                    [b'L', b'O', b'C', b'A', b'L', digit @ b'0'..=b'7'] => 16 + digit - b'0',
                    _ => return Err((format!("Invalid log facility \"{text}\""), 1)),
                };
            }
            b'u' => {
                let digits = std::str::from_utf8(one.value).unwrap_or_default();
                let mask = u32::from_str_radix(digits, 8);
                let mask = mask
                    .ok()
                    .filter(|mask| *mask <= 0o777 && !digits.starts_with('+'));
                terms.mask = Some(mask.ok_or_else(|| (format!("Invalid umask \"{text}\""), 255))?);
            }
            _ => return Err(usage()),
        }
    }
    terms.log.facility = (!standard).then_some(facility);
    Ok(match lists {
        true => Task::List,
        false => Task::Serve(terms),
    })
}
/// The folder of -d, in which %u is the user, %d the home folder, and %% a percent sign.
fn folder(pattern: &[u8], user: &str) -> Result<PathBuf, String> {
    let mut out = Vec::new();
    let mut bytes = pattern.iter();
    while let Some(byte) = bytes.next() {
        if *byte != b'%' {
            out.push(*byte);
            continue;
        }
        match bytes.next() {
            Some(b'%') => out.push(b'%'),
            Some(b'u') => out.extend(user.as_bytes()),
            Some(b'd') => {
                let account = bu_sys::accounts::user(user.as_bytes());
                out.extend(account.ok_or("the user has no home folder")?.home);
            }
            _ => return Err(format!("unknown token in \"{}\"", shown(pattern))),
        }
    }
    Ok(OsString::from_vec(out).into())
}

/// Serve on standard input and output.
pub fn work(terms: &Terms) -> ExitCode {
    if let Some(mask) = terms.mask {
        bu_sys::replace_umask(mask);
    }
    // SFTP writes each binary frame at once. A file on a duplicate of standard output keeps a frame
    // from being split at a newline.
    let Ok(output) = io::stdout().as_fd().try_clone_to_owned() else {
        return ExitCode::FAILURE;
    };
    let mut stream = Stdio {
        input: io::stdin().lock(),
        output: File::from(output),
    };
    let from = std::env::var_os("SSH_CONNECTION").unwrap_or_default();
    let from = from.as_bytes().split(|b| *b == b' ').next();
    let from = from.filter(|from| !from.is_empty()).unwrap_or(b"UNKNOWN");
    let who = format!("for local user {} from [{}]", terms.user, shown(from));
    terms
        .log
        .at(Level::Info, || format!("session opened {who}"));
    if let Some(start) = &terms.start {
        if let Err(error) = std::env::set_current_dir(start) {
            let why = bu_diag::file_error(&error);
            let start = shown(start.as_os_str().as_bytes());
            terms.log.at(Level::Error, || {
                format!("chdir to \"{start}\" failed: {why}")
            });
        }
    }
    let done = serve(&mut stream, terms);
    if let Err(why) = &done {
        terms.log.at(Level::Error, || why.to_string());
    }
    terms
        .log
        .at(Level::Info, || format!("session closed {who}"));
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(255),
    }
}
/// The channel: standard input, and a file on standard output so each binary frame goes out in one
/// write, not split at a newline.
struct Stdio<'a> {
    input: io::StdinLock<'a>,
    output: File,
}
impl Read for Stdio<'_> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.input.read(data)
    }
}
impl Write for Stdio<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.output.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<Vec<u8>> = argv.skip(1).map(OsStringExt::into_vec).collect();
    let first = words.first().map(|word| OsStr::from_bytes(word));
    let print = |text: &str| {
        let mut out = io::stdout();
        match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                let why = bu_diag::file_error(&error);
                log::plain(&format!("sftp-server: standard output: {why}"));
                ExitCode::FAILURE
            }
        }
    };
    if first.is_some_and(|word| word == "--help") {
        return print(include_str!("help.txt"));
    }
    if first.is_some_and(|word| word == "--version") {
        let line = bu_diag::version_line("sftp-server", env!("CARGO_PKG_VERSION"));
        return print(&format!("{line}\n"));
    }
    let user = bu_sys::user_ids().0;
    let user = bu_sys::owner_name(user).unwrap_or_else(|| user.to_string().into());
    match read(&words, &user.to_string_lossy()) {
        Ok(Task::Serve(terms)) => work(&terms),
        Ok(Task::List) => print(
            &codec::REQUESTS
                .map(|(name, _)| format!("{name}\n"))
                .concat(),
        ),
        Err((why, status)) => {
            log::plain(&why);
            ExitCode::from(status)
        }
    }
}
