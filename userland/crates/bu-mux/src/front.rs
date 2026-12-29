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
        fd::{AsFd, IntoRawFd},
        unix::{
            fs::{FileTypeExt, PermissionsExt},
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
    make_raw: fn(&mut Termios),
    /// What it was before.
    before: Option<Termios>,
    /// The server draws on it, and has not put it right again.
    is_drawn: bool,
    /// The client has a session, and waits for some signals.
    pub attached: bool,
}

impl Lent {
    pub fn new(make_raw: fn(&mut Termios)) -> Self { Self { make_raw, before: None, is_drawn: false, attached: false } }

    pub fn raw(&mut self) {
        self.is_drawn = true;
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
pub fn lend<F: Front>(own: &mut F, stream: &UnixStream, mut frames: Frames) -> io::Result<ExitCode> {
    const INPUT: u64 = 1;
    const SERVER: u64 = 2;
    let mut lent = Lent::new(F::make_raw);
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
    loop {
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
                    if !watches { poller.add(io::stdin().as_fd(), INPUT, Interest::Read)?; }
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
                    let mut fields = Taken(&body);
                    let status = fields.number().unwrap_or(1);
                    let message = fields.bytes().unwrap_or_default();
                    if !message.is_empty() { write_out(&[message, b"\n"].concat())?; }
                    return Ok(ExitCode::from(status as u8));
                }
                kind => if let Some(status) = own.heed(stream, &mut lent, kind, &body)? { return Ok(status); },
            }
        }
        poller.wait(&mut events, None, welcome)?;
        if lent.attached {
            let now = handlers::caught(signal::SIGWINCH);
            if now != resized {
                resized = now;
                tell(Kind::Size, &numbers(size()));
            }
            if ENDS.map(handlers::caught) != stopped_by {
                lent.give_back();
                let _ = write_out(F::ENDED);
                return Ok(ExitCode::FAILURE);
            }
        }
        for event in &events {
            if event.token == SERVER {
                let is_gone = match frames.read(stream) { Ok(count) => count == 0, Err(error) => error.kind() != io::ErrorKind::Interrupted };
                if is_gone {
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
