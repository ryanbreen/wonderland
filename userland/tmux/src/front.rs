//! The client: it finds or starts the server, says what is wanted, and lends its terminal.
use crate::{
    text,
    wire::{self, Fields, Frames, Kind, Taken},
};
use bu_sys::{
    accounts::session::close_from,
    events::{Interest, Poller},
    handlers, process, shell,
    signal::{self, Sigaction, Signal, SignalSet},
    terminal::{cfmakeraw, window_size, TCSANOW},
    Termios,
};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal, Read, Write},
    os::{
        fd::{AsFd, IntoRawFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{Duration, Instant},
};

const USAGE: &str = "usage: tmux [-2DlNuV] [-c shell-command] [-f file] [-L socket-name]\n            [-S socket-path] [-T features] [command [flags]]\n";

/// What a client is, in the first number that it sends.
pub const UTF8: u32 = 1;
pub const CONTROL: u32 = 2;
pub const CONTROL_QUIET: u32 = 4;
pub const COLORS_256: u32 = 8;
pub const TERMINAL: u32 = 16;
pub const SHELL: u32 = 32;
pub const LOGIN: u32 = 64;

#[derive(Default)]
struct Options {
    flags: u32,
    stays: bool,
    starts_none: bool,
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
                bu_sys::println!("{}", bu_diag::version_line("tmux", env!("CARGO_PKG_VERSION")));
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
                let value = if rest.is_empty() { words.next() } else { Some(rest) };
                value.ok_or_else(|| {
                    bu_sys::eprint!("tmux: option requires an argument -- {letter}\n{USAGE}");
                    ExitCode::FAILURE
                })
            };
            match letter {
                '2' => own.flags |= COLORS_256,
                'C' => own.flags |= if own.flags & CONTROL != 0 { CONTROL_QUIET } else { CONTROL },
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
                'v' => return Err(fail("tmux: -v is not supported")),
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
    if let Some(path) = &own.path { return Ok(path.clone()); }
    if own.label.is_none() {
        let set = env::var_os("TMUX").filter(|value| !value.is_empty());
        if let Some(path) = set.as_ref().and_then(|value| value.as_bytes().split(|&byte| byte == b',').next()) {
            if !path.is_empty() { return Ok(PathBuf::from(OsStr::from_bytes(path))); }
        }
    }
    let base = env::var_os("TMUX_TMPDIR").filter(|dir| !dir.is_empty() && Path::new(dir).is_dir()).unwrap_or_else(|| "/tmp".into());
    let base = fs::canonicalize(&base).unwrap_or_else(|_| base.into());
    let uid = bu_sys::user_ids().0;
    let folder = base.join(format!("tmux-{uid}"));
    let failed = |what: &str, error: &io::Error| format!("{what} {} ({})", folder.display(), bu_diag::file_error(error));
    match fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(failed("couldn't create directory", &error)),
        _ => {}
    }
    let about = fs::symlink_metadata(&folder).map_err(|error| failed("couldn't read directory", &error))?;
    if !about.is_dir() { return Err(format!("{} is not a directory", folder.display())); }
    if about.uid() != uid || about.permissions().mode() & 0o007 != 0 { return Err(format!("directory {} has unsafe permissions", folder.display())); }
    Ok(folder.join(own.label.as_deref().unwrap_or("default")))
}

/// Whether one of the commands can start the server. With a mistake in them, nothing starts.
fn starts(words: &[String]) -> bool {
    struct Alone;
    impl crate::config::World for Alone {
        fn variable(&self, _: &str) -> Option<String> { None }
        fn assign(&mut self, _: &str, _: &str, _: bool) {}
        fn holds(&mut self, _: &str) -> bool { false }
        fn home(&self, _: &str) -> Option<String> { None }
        fn alias(&self, name: &str) -> Option<String> { crate::options::usual_alias(name) }
    }
    let words: Vec<_> = words.iter().map(|word| crate::command::Arg::Text(word.clone())).collect();
    let Ok(list) = crate::config::from_words(&words, &mut Alone) else { return false };
    list.0.iter().flatten().any(|command| matches!(command.name(), "new-session" | "start-server" | "attach-session"))
}

/// Make the socket. One that nobody listens on goes away first, and nothing else does, a link to one included.
fn listen(path: &Path) -> Result<UnixListener, String> {
    let failed = |error: io::Error| format!("error creating {} ({})", path.display(), bu_diag::file_error(&error));
    match fs::symlink_metadata(path) {
        Ok(about) if about.file_type().is_socket() => fs::remove_file(path).map_err(failed)?,
        Ok(_) => return Err(format!("{} is not a socket", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed(error)),
    }
    let listener = UnixListener::bind(path).map_err(failed)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(failed)?;
    Ok(listener)
}

/// Start the server, unless someone else did meanwhile. Only who has the lock looks at the socket and changes it.
fn start(own: &Options, path: &Path) -> Result<UnixStream, String> {
    let failed = |error: io::Error| format!("error creating {} ({})", path.display(), bu_diag::file_error(&error));
    // This process becomes the server, and the programs in its panes get nothing that is open here.
    if own.stays { close_from(3).map_err(failed)?; }
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let open = |fresh: bool| fs::File::options().create(true).create_new(fresh).append(true).mode(0o600).open(&lock_path);
    let (lock, is_ours) = loop {
        let (lock, is_ours) = match open(true) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (open(false).map_err(failed)?, false),
            lock => (lock.map_err(failed)?, true),
        };
        lock.lock().map_err(failed)?;
        // Whoever had it before may have removed it, and then it locks nothing.
        let own = lock.metadata().map_err(failed)?;
        if fs::metadata(&lock_path).is_ok_and(|about| (about.dev(), about.ino()) == (own.dev(), own.ino())) { break (lock, is_ours); }
    };
    let unlock = || if is_ours { let _ = fs::remove_file(&lock_path); };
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
        std::process::exit(i32::from(crate::server::run(listener, path, files, true).is_err()));
    }
    match shell::fork().map_err(failed)? {
        shell::Fork::Child => {
            drop(lock);
            let result = leave_terminal(listener).and_then(|listener| crate::server::run(listener, path, files, false));
            std::process::exit(i32::from(result.is_err()));
        }
        shell::Fork::Parent(_) => {}
    }
    drop(listener);
    unlock();
    UnixStream::connect(path).map_err(|error| format!("error connecting to {} ({})", path.display(), bu_diag::file_error(&error)))
}

/// The server has no terminal, and of what the client has open only the socket.
fn leave_terminal(listener: UnixListener) -> io::Result<UnixListener> {
    process::setsid()?;
    // The socket takes the place of the standard input while all from 3 up is closed.
    bu_sys::launch::redirect(&listener.as_fd(), 0)?;
    let _ = listener.into_raw_fd();
    close_from(3)?;
    let listener = UnixListener::from(io::stdin().as_fd().try_clone_to_owned()?);
    let null = fs::File::options().read(true).write(true).open("/dev/null")?;
    for number in 0..3 { bu_sys::launch::redirect(&null.as_fd(), number)?; }
    Ok(listener)
}

fn hello(own: &Options) -> Vec<u8> {
    let mut fields = Fields::default();
    fields.put(wire::GREETING.as_bytes());
    let stdin = io::stdin();
    let is_terminal = stdin.is_terminal();
    let mut flags = own.flags;
    if is_terminal { flags |= TERMINAL; }
    if own.shell_command.is_some() { flags |= SHELL; }
    let set = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let locale = set("LC_ALL").or_else(|| set("LC_CTYPE")).or_else(|| set("LANG")).unwrap_or_default().to_uppercase();
    if locale.contains("UTF-8") || locale.contains("UTF8") || env::var_os("TMUX").is_some() { flags |= UTF8; }
    fields.number(flags);
    fields.put(env::var_os("TERM").unwrap_or_default().as_bytes());
    fields.put(own.features.as_bytes());
    let tty = if is_terminal { bu_sys::identity::session::terminal_name(0) } else { None };
    fields.put(&tty.map_or(Vec::new(), |name| Path::new("/dev").join(name).into_os_string().into_vec()));
    let folder = env::current_dir().or_else(|_| env::var_os("HOME").map(PathBuf::from).ok_or(io::ErrorKind::NotFound.into()));
    fields.put(folder.unwrap_or_else(|_: io::Error| "/".into()).as_os_str().as_bytes());
    fields.number(std::process::id());
    for number in size() { fields.number(number); }
    let all: Vec<(OsString, OsString)> = env::vars_os().collect();
    fields.number(all.len() as u32);
    for (name, value) in all {
        fields.put(name.as_bytes());
        fields.put(value.as_bytes());
    }
    fields.number(own.words.len() as u32);
    for word in &own.words { fields.put(&text::to_bytes(word)); }
    fields.0
}

/// Columns and rows, and the size in pixels.
fn size() -> [u32; 4] {
    match window_size(io::stdin().as_fd()) {
        Ok(size) => [size.ws_col, size.ws_row, size.ws_xpixel, size.ws_ypixel].map(u32::from),
        Err(_) => [0; 4],
    }
}

/// The terminal while it is the server's.
#[derive(Default)]
struct Lent {
    /// What it was before.
    before: Option<Termios>,
    /// The server draws on it, and has not put it right again.
    is_drawn: bool,
}

impl Lent {
    fn raw(&mut self) {
        self.is_drawn = true;
        if self.before.is_some() { return; }
        let stdin = io::stdin();
        let Ok(before) = bu_sys::terminal_attributes(stdin.as_fd()) else { return };
        let mut raw = before;
        let _ = cfmakeraw(&mut raw);
        // Breaks are ignored, and nothing is done to the output.
        (raw.c_iflag, raw.c_oflag) = (1, 0);
        raw.c_lflag &= bu_sys::terminal::lflag::ECHOK;
        let _ = bu_sys::set_terminal_attributes(stdin.as_fd(), TCSANOW, &raw);
        self.before = Some(before);
    }

    /// The server has put the terminal right, and gives it back.
    fn returned(&mut self) {
        self.is_drawn = false;
        self.give_back();
    }

    fn give_back(&mut self) {
        if std::mem::take(&mut self.is_drawn) { let _ = write_out(RESET); }
        if let Some(before) = self.before.take() { let _ = bu_sys::set_terminal_attributes(io::stdin().as_fd(), TCSANOW, &before); }
    }
}

impl Drop for Lent {
    fn drop(&mut self) { self.give_back(); }
}

fn write_out(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(bytes)?;
    out.flush()
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let mut own = match options(argv) { Ok(own) => own, Err(status) => return status };
    let path = match socket(&own) { Ok(path) => path, Err(message) => return fail(&message) };
    if own.words.is_empty() && own.shell_command.is_none() { own.words.push("new-session".to_owned()); }
    if own.stays { return match start(&own, &path) { Ok(_) => fail("server already running"), Err(message) => fail(&message) }; }
    let stream = match UnixStream::connect(&path) {
        Ok(stream) => stream,
        Err(error) => {
            let refused = error.kind() == io::ErrorKind::ConnectionRefused;
            let none = refused || error.kind() == io::ErrorKind::NotFound;
            if none && !own.starts_none && (own.shell_command.is_some() || starts(&own.words)) {
                match start(&own, &path) { Ok(stream) => stream, Err(message) => return fail(&message) }
            } else if refused {
                return fail(&format!("no server running on {}", path.display()));
            } else {
                return fail(&format!("error connecting to {} ({})", path.display(), bu_diag::file_error(&error)));
            }
        }
    };
    let frames = match meet(&stream, &path) { Ok(frames) => frames, Err(message) => return fail(&message) };
    match talk(&own, &stream, frames) {
        Ok(status) => status,
        Err(_) => fail("server exited unexpectedly"),
    }
}

/// Wait for the server's greeting before a word is said. Debian's tmux has the same socket, and its server
/// ends, with every session in it, when it hears something that it does not know.
fn meet(stream: &UnixStream, path: &Path) -> Result<Frames, String> {
    let gone = |_| "server exited unexpectedly".to_owned();
    let mut poller = Poller::new().map_err(gone)?;
    poller.add(stream.as_fd(), 0, Interest::Read).map_err(gone)?;
    let (mut events, mut frames) = (Vec::new(), Frames::default());
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let known = match frames.next() { Ok(Some((Kind::Welcome, body))) if body == wire::GREETING.as_bytes() => return Ok(frames), Ok(None) => true, _ => false };
        let left = end.saturating_duration_since(Instant::now());
        if !known || left.is_zero() {
            return Err(format!("the server on {} is of another tmux: leave it with that one, or start one of your own with -L name", path.display()));
        }
        poller.wait(&mut events, Some(left), SignalSet::default()).map_err(gone)?;
        if !events.is_empty() && frames.read(stream).map_err(gone)? == 0 { return Err(gone(io::ErrorKind::UnexpectedEof.into())); }
    }
}

fn talk(own: &Options, stream: &UnixStream, mut frames: Frames) -> io::Result<ExitCode> {
    const INPUT: u64 = 1;
    const SERVER: u64 = 2;
    wire::send(stream, Kind::Hello, &hello(own))?;
    let mut lent = Lent::default();
    // When the server is gone, reading finds that out, after what it said last.
    let tell = |kind: Kind, body: &[u8]| { let _ = wire::send(stream, kind, body); };
    let mut poller = Poller::new()?;
    poller.add(stream.as_fd(), SERVER, Interest::Read)?;
    let mut events = Vec::new();
    let mut welcome = SignalSet::default();
    let mut resized = 0;
    let mut attached = false;
    let mut watches = false;
    let mut stopped_by = [0; 2];
    const ENDS: [i32; 2] = [signal::SIGTERM, signal::SIGHUP];
    loop {
        while let Some((kind, body)) = frames.next()? {
            match kind {
                Kind::Print => { let _ = write_out(&body); }
                Kind::PrintError => { let _ = io::stderr().write_all(&body); }
                Kind::Output => {
                    write_out(&body)?;
                    tell(Kind::Shown, &(body.len() as u32).to_le_bytes());
                }
                Kind::Attach => {
                    attached = true;
                    if io::stdin().is_terminal() { lent.raw(); }
                    for signal in [Signal::WINCH, Signal::TERM, Signal::HUP] {
                        welcome.insert(signal);
                        signal::sigaction(signal.number(), Some(&Sigaction::counted()), None)?;
                    }
                    welcome.block()?;
                    resized = handlers::caught(signal::SIGWINCH);
                    stopped_by = ENDS.map(handlers::caught);
                    if !watches { poller.add(io::stdin().as_fd(), INPUT, Interest::Read)?; }
                    watches = true;
                    tell(Kind::Size, &numbers(size()));
                }
                Kind::Read => { let _ = send_file(stream, OsStr::from_bytes(&body)); }
                Kind::Write => if let Some(result) = save(&body) {
                    tell(Kind::DataEnd, result.err().map(|error| bu_diag::file_error(&error).to_string()).unwrap_or_default().as_bytes());
                },
                Kind::Stop => {
                    lent.returned();
                    signal::kill(std::process::id() as i32, signal::SIGSTOP)?;
                    lent.raw();
                    tell(Kind::Size, &numbers(size()));
                    tell(Kind::Back, b"");
                }
                Kind::HangUp => {
                    let parent = bu_sys::shell::parent_id();
                    if parent > 1 { signal::kill(parent as i32, signal::SIGHUP)?; }
                }
                Kind::Lock => {
                    lent.returned();
                    let mut child = Command::new("/bin/sh");
                    child.arg("-c").arg(OsStr::from_bytes(&body));
                    bu_sys::launch::ordinary(&mut child, 0, None);
                    let _ = child.status();
                    lent.raw();
                    tell(Kind::Size, &numbers(size()));
                    tell(Kind::Back, b"");
                }
                Kind::Exit => {
                    lent.returned();
                    let mut fields = Taken(&body);
                    let status = fields.number().unwrap_or(1);
                    let message = fields.bytes().unwrap_or_default();
                    if !message.is_empty() { write_out(&[message, b"\n"].concat())?; }
                    return Ok(ExitCode::from(status as u8));
                }
                Kind::Exec => {
                    lent.returned();
                    let mut fields = Taken(&body);
                    let program = fields.text().unwrap_or_default();
                    let command = own.shell_command.clone().or_else(|| fields.text()).unwrap_or_default();
                    if attached { SignalSet::default().restore()?; }
                    let name = program.rsplit('/').next().unwrap_or_default();
                    let name = if own.flags & LOGIN != 0 { format!("-{name}") } else { name.to_owned() };
                    let error = Command::new(&program).arg0(name).arg("-c").arg(OsString::from_vec(text::to_bytes(&command))).exec();
                    return Ok(fail(&format!("{program}: {}", bu_diag::file_error(&error))));
                }
                _ => {}
            }
        }
        poller.wait(&mut events, None, welcome)?;
        if attached {
            let now = handlers::caught(signal::SIGWINCH);
            if now != resized {
                resized = now;
                tell(Kind::Size, &numbers(size()));
            }
            if ENDS.map(handlers::caught) != stopped_by {
                lent.give_back();
                let _ = write_out(b"[terminated]\n");
                return Ok(ExitCode::FAILURE);
            }
        }
        for event in &events {
            if event.token == SERVER {
                let is_gone = match frames.read(stream) { Ok(count) => count == 0, Err(error) => error.kind() != io::ErrorKind::Interrupted };
                if is_gone {
                    if !attached { return Err(io::ErrorKind::UnexpectedEof.into()); }
                    lent.give_back();
                    let _ = write_out(b"[server exited unexpectedly]\n");
                    return Ok(ExitCode::FAILURE);
                }
            } else {
                let mut buffer = [0; 4096];
                match bu_sys::shell::read(0, &mut buffer) {
                    Ok(0) => {
                        poller.remove(io::stdin().as_fd())?;
                        tell(Kind::DataEnd, b"");
                    }
                    Ok(count) => tell(Kind::Input, &buffer[..count]),
                    Err(error) if matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) => {}
                    Err(_) => {
                        poller.remove(io::stdin().as_fd())?;
                        tell(Kind::DataEnd, b"");
                    }
                }
            }
        }
    }
}

/// What makes a terminal usable again when the server cannot do it.
const RESET: &[u8] = b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1004l\x1b[?2004l\x1b[>4m\x1b[?1l\x1b>\x1b[?25h\x1b[m\x1b[r\x1b[?1049l";

fn numbers(all: [u32; 4]) -> Vec<u8> {
    let mut fields = Fields::default();
    for number in all { fields.number(number); }
    fields.0
}

/// Give the server a file, or standard input.
fn send_file(stream: &UnixStream, path: &OsStr) -> io::Result<()> {
    let result = if path.is_empty() { send_all(stream, io::stdin().lock()) } else { fs::File::open(path).map_or_else(|error| Ok(Err(error)), |file| send_all(stream, file)) }?;
    wire::send(stream, Kind::DataEnd, result.err().map(|error| bu_diag::file_error(&error).to_string()).unwrap_or_default().as_bytes())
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
    let result = if path == b"-" { write_out(data) } else {
        let appends = flags & 1 != 0;
        fs::File::options().create(true).write(true).append(appends).truncate(!appends).open(OsStr::from_bytes(path)).and_then(|mut file| file.write_all(data))
    };
    (flags & 2 != 0 || result.is_err()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_socket_goes_away() {
        let folder = env::temp_dir().join(format!("tmux-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let (path, other) = (folder.join("s"), folder.join("o"));
        drop(listen(&path).unwrap());
        drop(listen(&path).unwrap());
        fs::rename(&path, &other).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(listen(&path).is_err());
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        fs::remove_file(&path).unwrap();
        fs::write(&path, "kept").unwrap();
        assert!(listen(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"kept");
        fs::remove_dir_all(&folder).unwrap();
    }
}
