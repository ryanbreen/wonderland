//! The client: how it finds a server, lends it its terminal, and gets the terminal back.
use crate::wire::{self, Fields, Frames, Kind, Taken};
use bu_sys::{
    accounts::session::close_from,
    events::{Interest, Poller},
    handlers, process,
    signal::{self, Sigaction, Signal, SignalSet},
    terminal::{window_size, TCSANOW},
    Termios,
};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    os::{
        fd::{AsFd, BorrowedFd, IntoRawFd},
        unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

/// Make the socket. One that nobody listens on goes away first, and nothing else does, a link to one included.
pub fn listen(path: &Path) -> Result<UnixListener, String> {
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

/// The next client. When this one cannot be let in because the server has too many files open, the server is to leave the
/// socket alone for a time, for it would wake up at once and again.
pub fn accept(listener: &UnixListener) -> Result<Option<UnixStream>, Duration> {
    loop {
        match listener.accept() {
            Ok((stream, _)) => return Ok(Some(stream)),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) if matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted) => {}
            Err(_) => return Err(Duration::from_millis(200)),
        }
    }
}

/// The server has no terminal, and of what the client has open only the socket.
pub fn leave_terminal(listener: UnixListener) -> io::Result<UnixListener> {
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

/// Columns and rows, and the size in pixels.
pub fn size() -> [u32; 4] {
    match window_size(io::stdin().as_fd()) {
        Ok(size) => [size.ws_col, size.ws_row, size.ws_xpixel, size.ws_ypixel].map(u32::from),
        Err(_) => [0; 4],
    }
}

/// The terminal while it is the server's.
pub struct Lent {
    /// The server reads and writes it itself, and sets its modes first. These are the ones before that.
    direct: bool,
    first: Option<Termios>,
    make_raw: fn(&mut Termios),
    /// What it was before.
    before: Option<Termios>,
    /// The server draws on it, and has not put it right again.
    is_drawn: bool,
    /// The client has a session, and waits for some signals.
    pub attached: bool,
}

impl Lent {
    pub fn new(make_raw: fn(&mut Termios)) -> Self { Self { direct: false, first: None, make_raw, before: None, is_drawn: false, attached: false } }

    pub fn raw(&mut self) {
        self.is_drawn = true;
        if self.first.is_some() { self.before = self.first.take(); }
        if self.before.is_some() { return; }
        let stdin = io::stdin();
        let Ok(before) = bu_sys::terminal_attributes(stdin.as_fd()) else { return };
        let mut raw = before;
        (self.make_raw)(&mut raw);
        let _ = bu_sys::set_terminal_attributes(stdin.as_fd(), TCSANOW, &raw);
        self.before = Some(before);
    }

    /// The server has put the terminal right, and gives it back.
    pub fn returned(&mut self) {
        self.is_drawn = false;
        self.give_back();
    }

    pub fn give_back(&mut self) {
        if std::mem::take(&mut self.is_drawn) { let _ = write_out(RESET); }
        if let Some(before) = self.before.take() { let _ = bu_sys::set_terminal_attributes(io::stdin().as_fd(), TCSANOW, &before); }
    }
}

impl Drop for Lent {
    fn drop(&mut self) { self.give_back(); }
}

pub fn write_out(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(bytes)?;
    out.flush()
}

/// Wait for the server's greeting before a word is said: another program can have the same socket. Without
/// one, there is no answer.
pub fn meet(stream: &UnixStream, greeting: &str) -> io::Result<Option<Frames>> {
    let mut poller = Poller::new()?;
    poller.add(stream.as_fd(), 0, Interest::Read)?;
    let (mut events, mut frames) = (Vec::new(), Frames::default());
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let known = match frames.next() { Ok(Some((Kind::Welcome, body))) if body == greeting.as_bytes() => return Ok(Some(frames)), Ok(None) => true, _ => false };
        let left = end.saturating_duration_since(Instant::now());
        if !known || left.is_zero() { return Ok(None); }
        poller.wait(&mut events, Some(left), SignalSet::default())?;
        if !events.is_empty() && frames.read(stream)? == 0 { return Err(io::ErrorKind::UnexpectedEof.into()); }
    }
}


/// The terminal, opened once more so that others who have it do not notice how the server reads it, and how it is now.
/// There is none if input and output are not the same terminal, or if this user may not open it.
fn own_terminal() -> Option<(fs::File, Termios)> {
    let about = |fd: BorrowedFd| Some(fs::File::from(fd.try_clone_to_owned().ok()?).metadata().ok()?.rdev());
    let (input, output) = (io::stdin(), io::stdout());
    if !input.is_terminal() || !output.is_terminal() { return None; }
    let device = about(input.as_fd())?;
    let path = Path::new("/dev").join(bu_sys::identity::session::terminal_name(0)?);
    let file = fs::File::options().read(true).write(true).custom_flags(bu_sys::terminal::O_NOCTTY | bu_sys::OpenFlags::NONBLOCK as i32).open(path).ok()?;
    if about(output.as_fd())? != device || file.metadata().ok()?.rdev() != device { return None; }
    Some((file, bu_sys::terminal_attributes(input.as_fd()).ok()?))
}

/// Say what is wanted, and give the terminal to a server of the same user. Between two users the client stays in the
/// middle: whoever has a terminal can read it later too, and can type on it.
pub fn greet(stream: &UnixStream, hello: &[u8], make_raw: fn(&mut Termios)) -> io::Result<Lent> {
    let mut lent = Lent::new(make_raw);
    let own = bu_sys::user_ids();
    let is_own = own.0 == own.1 && bu_sys::socket::peer_user(stream.as_fd()).is_ok_and(|user| user == own.0);
    let mut bytes = &wire::frame(Kind::Hello, hello)[..];
    if let Some((file, before)) = is_own.then(own_terminal).flatten() {
        if bu_sys::passing::send_file(stream, bytes[0], file.as_fd()).is_ok() {
            bytes = &bytes[1..];
            (lent.direct, lent.first) = (true, Some(before));
        }
    }
    (&*stream).write_all(bytes)?;
    Ok(lent)
}

/// What a program does with its server's words that are its own.
pub trait Front {
    /// The last words of a client whose server is gone, and of one that a signal ends.
    const LOST: &'static [u8];
    const ENDED: &'static [u8];
    /// How the server wants the terminal.
    fn make_raw(modes: &mut Termios);
    /// Whether the server is the user's own. The parent of the client hears nothing from another one.
    fn is_own(&self) -> bool { true }
    /// Do what the server says. The status is that of the client, if it ends with this.
    fn heed(&mut self, stream: &UnixStream, lent: &mut Lent, kind: Kind, body: &[u8]) -> io::Result<Option<ExitCode>>;
}

/// Give the server the terminal, and do what it says until the end.
pub fn lend<F: Front>(own: &mut F, stream: &UnixStream, mut frames: Frames, mut lent: Lent) -> io::Result<ExitCode> {
    const INPUT: u64 = 1;
    const SERVER: u64 = 2;
    // When the server is gone, reading finds that out, after what it said last.
    let tell = |kind: Kind, body: &[u8]| { let _ = wire::send(stream, kind, body); };
    let mut poller = Poller::new()?;
    poller.add(stream.as_fd(), SERVER, Interest::Read)?;
    let mut events = Vec::new();
    let mut welcome = SignalSet::default();
    let mut resized = 0;
    let mut watches = false;
    let mut stopped_by = [0; 2];
    let mut shown = 0;
    const ENDS: [i32; 2] = [signal::SIGTERM, signal::SIGHUP];
    // A signal ends this client, and the server was asked to leave the terminal by then.
    let mut ends_at = None::<Instant>;
    'talk: loop {
        while let Some((kind, body)) = frames.next()? {
            match kind {
                Kind::Print => { let _ = write_out(&body); }
                Kind::PrintError => { let _ = io::stderr().write_all(&body); }
                Kind::Output => {
                    write_out(&body)?;
                    shown += body.len() as u32;
                    if shown as usize >= crate::peer::AHEAD { tell(Kind::Shown, &std::mem::take(&mut shown).to_le_bytes()); }
                }
                Kind::Attach => {
                    lent.attached = true;
                    if io::stdin().is_terminal() { lent.raw(); }
                    for signal in [Signal::WINCH, Signal::TERM, Signal::HUP] {
                        welcome.insert(signal);
                        signal::sigaction(signal.number(), Some(&Sigaction::counted()), None)?;
                    }
                    welcome.block()?;
                    resized = handlers::caught(signal::SIGWINCH);
                    stopped_by = ENDS.map(handlers::caught);
                    if !watches && !lent.direct { poller.add(io::stdin().as_fd(), INPUT, Interest::Read)?; }
                    watches = true;
                    tell(Kind::Size, &numbers(size()));
                }
                Kind::Stop => {
                    lent.returned();
                    signal::kill(std::process::id() as i32, signal::SIGSTOP)?;
                    lent.raw();
                    tell(Kind::Size, &numbers(size()));
                    tell(Kind::Back, b"");
                }
                Kind::HangUp => if own.is_own() {
                    let parent = bu_sys::shell::parent_id();
                    if parent > 1 { signal::kill(parent as i32, signal::SIGHUP)?; }
                }
                Kind::Exit => {
                    lent.returned();
                    if ends_at.is_some() { break 'talk; }
                    let mut fields = Taken(&body);
                    let status = fields.number().unwrap_or(1);
                    let message = fields.bytes().unwrap_or_default();
                    if !message.is_empty() { write_out(&[message, b"\n"].concat())?; }
                    return Ok(ExitCode::from(status as u8));
                }
                kind => if let Some(status) = own.heed(stream, &mut lent, kind, &body)? { return Ok(status); },
            }
        }
        let limit = ends_at.map(|time| time.saturating_duration_since(Instant::now()));
        if limit != Some(Duration::ZERO) { poller.wait(&mut events, limit, welcome)?; }
        if lent.attached {
            let now = handlers::caught(signal::SIGWINCH);
            if now != resized {
                resized = now;
                tell(Kind::Size, &numbers(size()));
            }
            if ends_at.is_none() && ENDS.map(handlers::caught) != stopped_by {
                ends_at = Some(Instant::now());
                if lent.direct {
                    tell(Kind::DataEnd, b"");
                    ends_at = ends_at.map(|now| now + Duration::from_secs(1));
                }
            }
            if ends_at.is_some_and(|time| time <= Instant::now()) { break; }
        }
        for event in &events {
            if event.token == SERVER {
                let is_gone = match frames.read(stream) { Ok(count) => count == 0, Err(error) => error.kind() != io::ErrorKind::Interrupted };
                if is_gone {
                    if ends_at.is_some() { break 'talk; }
                    if !lent.attached { return Err(io::ErrorKind::UnexpectedEof.into()); }
                    lent.give_back();
                    let _ = write_out(F::LOST);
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
    lent.give_back();
    let _ = write_out(F::ENDED);
    Ok(ExitCode::FAILURE)
}

/// What makes a terminal usable again when the server cannot do it.
const RESET: &[u8] = b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1004l\x1b[?2004l\x1b[>4m\x1b[?1l\x1b>\x1b[?25h\x1b[m\x1b[r\x1b[?1049l";

pub fn numbers(all: [u32; 4]) -> Vec<u8> {
    let mut fields = Fields::default();
    for number in all { fields.number(number); }
    fields.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_socket_goes_away() {
        let folder = std::env::temp_dir().join(format!("mux-{}", std::process::id()));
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
