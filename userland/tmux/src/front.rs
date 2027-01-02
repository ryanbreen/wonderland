//! The client: it finds or starts the server, says what is wanted, and lends its terminal.
use crate::{
    text,
    wire::{self, Fields, Kind, Taken},
};
use bu_mux::front::{self, leave_terminal, listen, size, write_out, Front, Lent};
use bu_sys::{accounts::session::close_from, shell, signal::SignalSet, Termios};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const USAGE: &str = "usage: tmux [-2CDlNuVv] [-c shell-command] [-f file] [-L socket-name]\n            [-S socket-path] [-T features] [command [flags]]\n";

/// What a client is, in the first number that it sends.
pub const UTF8: u32 = 1;
pub const CONTROL: u32 = 2;
pub const CONTROL_QUIET: u32 = 4;
pub const COLORS_256: u32 = 8;
pub const TERMINAL: u32 = 16;
pub const SHELL: u32 = 32;
pub const LOGIN: u32 = 64;

#[derive(Default)]
pub struct Options {
    flags: u32,
    stays: bool,
    starts_none: bool,
    /// How often `-v` was given.
    logs: u8,
    files: Vec<String>,
    label: Option<String>,
    path: Option<PathBuf>,
    features: String,
    shell_command: Option<String>,
    words: Vec<String>,
}

fn fail(message: &str) -> ExitCode {
    let _ = writeln!(io::stderr(), "{message}");
    ExitCode::FAILURE
}

fn options(argv: impl Iterator<Item = OsString>) -> Result<Options, ExitCode> {
    let mut words = argv.map(|word| text::from_bytes(word.as_bytes()));
    let _name = words.next();
    let mut own = Options::default();
    while let Some(word) = words.next() {
        match &word[..] {
            "--help" => {
                let _ = io::stdout().write_all(include_str!("help.txt").as_bytes());
                return Err(ExitCode::SUCCESS);
            }
            "--version" => {
                bu_sys::println!(
                    "{}",
                    bu_diag::version_line("tmux", env!("CARGO_PKG_VERSION"))
                );
                return Err(ExitCode::SUCCESS);
            }
            "--" => break,
            _ => {}
        }
        let Some(letters) = word.strip_prefix('-').filter(|letters| !letters.is_empty()) else {
            own.words.push(word);
            break;
        };
        let mut letters = letters.chars();
        while let Some(letter) = letters.next() {
            let mut value = || {
                let rest = letters.as_str().to_owned();
                letters = "".chars();
                let value = if rest.is_empty() {
                    words.next()
                } else {
                    Some(rest)
                };
                value.ok_or_else(|| {
                    bu_sys::eprint!("tmux: option requires an argument -- {letter}\n{USAGE}");
                    ExitCode::FAILURE
                })
            };
            match letter {
                '2' => own.flags |= COLORS_256,
                'C' => {
                    own.flags |= if own.flags & CONTROL != 0 {
                        CONTROL_QUIET
                    } else {
                        CONTROL
                    }
                }
                'D' => own.stays = true,
                'l' => own.flags |= LOGIN,
                'N' => own.starts_none = true,
                // It does nothing in the original either.
                'q' => {}
                'u' => own.flags |= UTF8,
                'V' => {
                    bu_sys::println!("tmux 3.5a");
                    return Err(ExitCode::SUCCESS);
                }
                'c' => own.shell_command = Some(value()?),
                'f' => own.files.push(value()?),
                'L' => own.label = Some(value()?),
                'S' => own.path = Some(PathBuf::from(value()?)),
                'T' => own.features = value()?,
                'v' => own.logs = own.logs.saturating_add(1),
                _ => {
                    bu_sys::eprint!("tmux: unknown option -- {letter}\n{USAGE}");
                    return Err(ExitCode::FAILURE);
                }
            }
        }
    }
    own.words.extend(words);
    if own.shell_command.is_some() && !own.words.is_empty() {
        bu_sys::eprint!("{USAGE}");
        return Err(ExitCode::FAILURE);
    }
    Ok(own)
}

/// Where the socket is. Its folder belongs to the user alone.
fn socket(own: &Options) -> Result<PathBuf, String> {
    if let Some(path) = &own.path {
        return Ok(path.clone());
    }
    if own.label.is_none() {
        let set = env::var_os("TMUX").filter(|value| !value.is_empty());
        if let Some(path) = set
            .as_ref()
            .and_then(|value| value.as_bytes().split(|&byte| byte == b',').next())
        {
            if !path.is_empty() {
                return Ok(PathBuf::from(OsStr::from_bytes(path)));
            }
        }
    }
    let base = env::var_os("TMUX_TMPDIR")
        .filter(|dir| !dir.is_empty() && Path::new(dir).is_dir())
        .unwrap_or_else(|| "/tmp".into());
    let base = fs::canonicalize(&base).unwrap_or_else(|_| base.into());
    let uid = bu_sys::user_ids().0;
    let folder = base.join(format!("tmux-{uid}"));
    let failed = |what: &str, error: &io::Error| {
        format!(
            "{what} {} ({})",
            folder.display(),
            bu_diag::file_error(error)
        )
    };
    match fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
            return Err(failed("couldn't create directory", &error))
        }
        _ => {}
    }
    let about =
        fs::symlink_metadata(&folder).map_err(|error| failed("couldn't read directory", &error))?;
    if !about.is_dir() {
        return Err(format!("{} is not a directory", folder.display()));
    }
    if about.uid() != uid || about.permissions().mode() & 0o007 != 0 {
        return Err(format!(
            "directory {} has unsafe permissions",
            folder.display()
        ));
    }
    Ok(folder.join(own.label.as_deref().unwrap_or("default")))
}

/// Whether one of the commands can start the server. With a mistake in them, nothing starts.
fn starts(words: &[String]) -> bool {
    struct Alone;
    impl crate::config::World for Alone {
        fn variable(&self, _: &str) -> Option<String> {
            None
        }
        fn assign(&mut self, _: &str, _: &str, _: bool) {}
        fn holds(&mut self, _: &str) -> bool {
            false
        }
        fn home(&self, _: &str) -> Option<String> {
            None
        }
        fn alias(&self, name: &str) -> Option<String> {
            crate::options::usual_alias(name)
        }
    }
    let words: Vec<_> = words
        .iter()
        .map(|word| crate::command::Arg::Text(word.clone()))
        .collect();
    let Ok(list) = crate::config::from_words(&words, &mut Alone) else {
        return false;
    };
    list.0.iter().flatten().any(|command| {
        matches!(
            command.name(),
            "new-session" | "start-server" | "attach-session"
        )
    })
}

/// Start the server, unless someone else did meanwhile. Only who has the lock looks at the socket and changes it.
fn start(own: &Options, path: &Path) -> Result<UnixStream, String> {
    let failed = |error: io::Error| {
        format!(
            "error creating {} ({})",
            path.display(),
            bu_diag::file_error(&error)
        )
    };
    // This process becomes the server, and the programs in its panes get nothing that is open here.
    if own.stays {
        close_from(3).map_err(failed)?;
    }
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let open = |fresh: bool| {
        fs::File::options()
            .create(true)
            .create_new(fresh)
            .append(true)
            .mode(0o600)
            .open(&lock_path)
    };
    let (lock, is_ours) = loop {
        let (lock, is_ours) = match open(true) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                (open(false).map_err(failed)?, false)
            }
            lock => (lock.map_err(failed)?, true),
        };
        lock.lock().map_err(failed)?;
        // Whoever had it before may have removed it, and then it locks nothing.
        let own = lock.metadata().map_err(failed)?;
        if fs::metadata(&lock_path)
            .is_ok_and(|about| (about.dev(), about.ino()) == (own.dev(), own.ino()))
        {
            break (lock, is_ours);
        }
    };
    let unlock = || {
        if is_ours {
            let _ = fs::remove_file(&lock_path);
        }
    };
    if let Ok(stream) = UnixStream::connect(path) {
        unlock();
        return Ok(stream);
    }
    let listener = match listen(path) {
        Ok(listener) => listener,
        Err(message) => {
            unlock();
            return Err(message);
        }
    };
    let files = own.files.clone();
    if own.stays {
        unlock();
        drop(lock);
        crate::log::open("server", own.logs);
        std::process::exit(i32::from(
            crate::server::run(listener, path, files, true).is_err(),
        ));
    }
    match shell::fork().map_err(failed)? {
        shell::Fork::Child => {
            drop(lock);
            // All that is open here is closed there, so the log of the client is given up before.
            crate::log::open("server", 0);
            let result = leave_terminal(listener).and_then(|listener| {
                crate::log::open("server", own.logs);
                crate::server::run(listener, path, files, false)
            });
            std::process::exit(i32::from(result.is_err()));
        }
        shell::Fork::Parent(_) => {}
    }
    drop(listener);
    unlock();
    UnixStream::connect(path).map_err(|error| {
        format!(
            "error connecting to {} ({})",
            path.display(),
            bu_diag::file_error(&error)
        )
    })
}

/// The last two fields are the modes of the terminal now, and those that the client sets itself. An older server does not
/// look at them.
fn hello(own: &Options, before: Option<Termios>, quiet: Option<Termios>) -> Vec<u8> {
    let mut fields = Fields::default();
    fields.put(wire::GREETING.as_bytes());
    let stdin = io::stdin();
    let is_terminal = stdin.is_terminal();
    let mut flags = own.flags;
    if is_terminal {
        flags |= TERMINAL;
    }
    if own.shell_command.is_some() {
        flags |= SHELL;
    }
    let set = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let locale = set("LC_ALL")
        .or_else(|| set("LC_CTYPE"))
        .or_else(|| set("LANG"))
        .unwrap_or_default()
        .to_uppercase();
    if locale.contains("UTF-8") || locale.contains("UTF8") || env::var_os("TMUX").is_some() {
        flags |= UTF8;
    }
    fields.number(flags);
    fields.put(env::var_os("TERM").unwrap_or_default().as_bytes());
    fields.put(own.features.as_bytes());
    let tty = if is_terminal {
        bu_sys::identity::session::terminal_name(0)
    } else {
        None
    };
    fields.put(&tty.map_or(Vec::new(), |name| {
        Path::new("/dev").join(name).into_os_string().into_vec()
    }));
    let folder = env::current_dir().or_else(|_| {
        env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or(io::ErrorKind::NotFound.into())
    });
    fields.put(
        folder
            .unwrap_or_else(|_: io::Error| "/".into())
            .as_os_str()
            .as_bytes(),
    );
    fields.number(std::process::id());
    for number in size() {
        fields.number(number);
    }
    let all: Vec<(OsString, OsString)> = env::vars_os().collect();
    fields.number(all.len() as u32);
    for (name, value) in all {
        fields.put(name.as_bytes());
        fields.put(value.as_bytes());
    }
    fields.number(own.words.len() as u32);
    for word in &own.words {
        fields.put(&text::to_bytes(word));
    }
    fields.modes(before);
    fields.modes(quiet);
    fields.0
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let mut own = match options(argv) {
        Ok(own) => own,
        Err(status) => return status,
    };
    let path = match socket(&own) {
        Ok(path) => path,
        Err(message) => return fail(&message),
    };
    if own.words.is_empty() && own.shell_command.is_none() {
        own.words.push("new-session".to_owned());
    }
    if !own.stays {
        crate::log::open("client", own.logs.min(1));
    }
    log!("socket {}, words {:?}", path.display(), own.words);
    if own.stays {
        return match start(&own, &path) {
            Ok(_) => fail("server already running"),
            Err(message) => fail(&message),
        };
    }
    let stream = match UnixStream::connect(&path) {
        Ok(stream) => stream,
        Err(error) => {
            let refused = error.kind() == io::ErrorKind::ConnectionRefused;
            let none = refused || error.kind() == io::ErrorKind::NotFound;
            if none && !own.starts_none && (own.shell_command.is_some() || starts(&own.words)) {
                match start(&own, &path) {
                    Ok(stream) => stream,
                    Err(message) => return fail(&message),
                }
            } else if refused {
                return fail(&format!("no server running on {}", path.display()));
            } else {
                return fail(&format!(
                    "error connecting to {} ({})",
                    path.display(),
                    bu_diag::file_error(&error)
                ));
            }
        }
    };
    // Only a socket that is named by hand can be one of another user.
    if own.path.is_none() && !front::is_server_of(&stream, bu_sys::user_ids().0) {
        return fail(&format!(
            "the server on {} is another user's: name it with -S if it is the one you want",
            path.display()
        ));
    }
    // Debian's tmux has the same socket and another protocol. So the server speaks first, and one that does not is left alone.
    let frames = match front::meet(&stream, wire::GREETING) {
        Ok(Some(frames)) => {
            log!("the server answers");
            frames
        }
        Ok(None) => return fail(&format!("the server on {} is of another tmux: leave it with that one, or start one of your own with -L name", path.display())),
        Err(_) => return fail("server exited unexpectedly"),
    };
    let talk = |mut own: Options| {
        let lent = Lent::new(Options::make_raw);
        let before = lent.before();
        if own.flags & CONTROL_QUIET != 0 {
            let Some(before) = before else {
                let error = bu_sys::terminal_attributes(io::stdin().as_fd())
                    .err()
                    .unwrap_or(io::ErrorKind::Other.into());
                return Ok(fail(&format!(
                    "tcgetattr failed: {}",
                    bu_diag::file_error(&error)
                )));
            };
            let quiet = crate::front_control::quiet_modes(before);
            // The server has the terminal only to put it right if this client is ended before it can do that.
            front::greet(&stream, &hello(&own, Some(before), Some(quiet)))?;
            return crate::front_control::carry(&mut own, &stream, frames, lent, Some(quiet));
        }
        if own.flags & CONTROL != 0 {
            wire::send(&stream, Kind::Hello, &hello(&own, before, None))?;
            return crate::front_control::carry(&mut own, &stream, frames, lent, None);
        }
        front::greet(&stream, &hello(&own, before, None))?;
        front::lend(&mut own, &stream, frames, lent)
    };
    match talk(own) {
        Ok(status) => {
            log!("the client ends");
            status
        }
        Err(_) => fail("server exited unexpectedly"),
    }
}

impl Front for Options {
    const LOST: &'static [u8] = b"[server exited unexpectedly]\n";
    const ENDED: &'static [u8] = b"[terminated]\n";
    const IS_INTERRUPTED: bool = false;

    fn make_raw(modes: &mut Termios) {
        let _ = bu_sys::terminal::cfmakeraw(modes);
        // Breaks are ignored, and nothing is done to the output.
        (modes.c_iflag, modes.c_oflag) = (1, 0);
        modes.c_lflag &= bu_sys::terminal::lflag::ECHOK;
    }

    fn heed(
        &mut self,
        stream: &UnixStream,
        lent: &mut Lent,
        kind: Kind,
        body: &[u8],
    ) -> io::Result<Option<ExitCode>> {
        let tell = |kind: Kind, body: &[u8]| {
            let _ = wire::send(stream, kind, body);
        };
        log!("the server asks for {kind:?}, {} bytes", body.len());
        match kind {
            Kind::Read => {
                let _ = send_file(stream, OsStr::from_bytes(body));
            }
            Kind::Write => {
                if let Some(result) = save(body) {
                    tell(
                        Kind::DataEnd,
                        result
                            .err()
                            .map(|error| bu_diag::file_error(&error).to_string())
                            .unwrap_or_default()
                            .as_bytes(),
                    );
                }
            }
            Kind::Lock => {
                lent.returned(stream);
                let mut child = Command::new("/bin/sh");
                child.arg("-c").arg(OsStr::from_bytes(body));
                bu_sys::launch::ordinary(&mut child, 0, None);
                let _ = child.status();
                lent.go_on(stream);
            }
            Kind::Exec => {
                lent.returned(stream);
                let mut fields = Taken(body);
                let program = fields.text().unwrap_or_default();
                let command = self
                    .shell_command
                    .clone()
                    .or_else(|| fields.text())
                    .unwrap_or_default();
                if lent.attached {
                    SignalSet::default().restore()?;
                }
                let name = program.rsplit('/').next().unwrap_or_default();
                let name = if self.flags & LOGIN != 0 {
                    format!("-{name}")
                } else {
                    name.to_owned()
                };
                let error = Command::new(&program)
                    .arg0(name)
                    .arg("-c")
                    .arg(OsString::from_vec(text::to_bytes(&command)))
                    .exec();
                return Ok(Some(fail(&format!(
                    "{program}: {}",
                    bu_diag::file_error(&error)
                ))));
            }
            _ => {}
        }
        Ok(None)
    }
}

/// Give the server a file, or standard input.
fn send_file(stream: &UnixStream, path: &OsStr) -> io::Result<()> {
    let result = if path.is_empty() {
        send_all(stream, io::stdin().lock())
    } else {
        fs::File::open(path).map_or_else(|error| Ok(Err(error)), |file| send_all(stream, file))
    }?;
    wire::send(
        stream,
        Kind::DataEnd,
        result
            .err()
            .map(|error| bu_diag::file_error(&error).to_string())
            .unwrap_or_default()
            .as_bytes(),
    )
}

/// The outer error is that of the server, and the inner one that of the file.
fn send_all(stream: &UnixStream, mut from: impl Read) -> io::Result<io::Result<()>> {
    let mut buffer = vec![0; 65536];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(Ok(())),
            Ok(count) => wire::send(stream, Kind::Data, &buffer[..count])?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Ok(Err(error)),
        }
    }
}

/// Write a part of a file. With the last part, or an error, there is something to tell.
fn save(body: &[u8]) -> Option<io::Result<()>> {
    let mut fields = Taken(body);
    let (flags, path, data) = (fields.number()?, fields.bytes()?, fields.bytes()?);
    let result = if path == b"-" {
        write_out(data)
    } else {
        let appends = flags & 1 != 0;
        fs::File::options()
            .create(true)
            .write(true)
            .append(appends)
            .truncate(!appends)
            .open(OsStr::from_bytes(path))
            .and_then(|mut file| file.write_all(data))
    };
    (flags & 2 != 0 || result.is_err()).then_some(result)
}
