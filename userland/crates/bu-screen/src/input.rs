use bu_sys::{
    handlers::guard,
    isatty,
    screen::{
        self, ECHO, ECHOCTL, ECHOE, ECHONL, ICANON, ICRNL, ISIG, ONLCR, OPOST, VLNEXT, VMIN, VTIME,
    },
    set_terminal_attributes,
    signal::*,
    terminal::{cc, iflag, lflag, window_size, Termios, TCSANOW},
    terminal_attributes,
};
use std::{
    fs::File,
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

// The guard holds one terminal.
static OWNED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Key(u8),
    Resize,
    Suspend,
    Timeout,
    Signal(i32),
    Eof,
}

#[derive(Clone, Copy)]
pub enum InputMode {
    /// Keep stdin and its line discipline, including when reading a script.
    Line { catch_term: bool },
    /// Deliver even the terminal's interrupt, quit and suspend bytes.
    Raw,
    /// Raw keystrokes with output processing but no newline expansion.
    Editor,
    /// Raw keystrokes and output like the editor's, with signal generation.
    Reader,
    /// Raw keystrokes and output, where the interrupt, quit, and suspend keys are keys like
    /// the others, and only the flow control stays with the terminal.
    Boxes,
    /// Single keys, with signal generation and literal CR and LF.
    Cbreak,
    /// The same, with the keys from stdin even where that is a pipe or a file.
    Stream,
    /// Single keys, with signal generation and normal line endings.
    Prompt,
}

pub struct Terminal {
    input: Option<File>,
    stdin: io::Stdin,
    change_mask: u64,
    mode: InputMode,
    saved: Termios,
    actions: Vec<(i32, Sigaction)>,
    eof: bool,
}
impl Terminal {
    pub fn open() -> io::Result<Self> {
        Self::open_in(InputMode::Raw)
    }
    pub fn open_in(mode: InputMode) -> io::Result<Self> {
        if std::env::var_os("TERM").is_some_and(|term| {
            term.to_str()
                .and_then(super::entry)
                .is_some_and(|entry| entry.is_dumb())
        }) {
            return Err(io::Error::other(
                "dumb terminal: cursor addressing unavailable",
            ));
        }
        Self::open_input(mode)
    }

    /// The same for a program that is of no use without one, and says what is missing.
    pub fn open_or_say(mode: InputMode) -> io::Result<Self> {
        Self::open_in(mode).map_err(|e| match e.raw_os_error() {
            Some(_) => io::Error::new(e.kind(), "standard input is not a terminal"),
            None => e,
        })
    }

    /// Acquire keys and signal handling for a caller that draws no screen. SIGPIPE ends the
    /// program too, whoever ignored it before: a screen that nobody sees is of no use. A program
    /// that can hold something unsaved calls `with_unsaved` on this.
    pub fn open_input(mode: InputMode) -> io::Result<Self> {
        let stdin = io::stdin();
        let own = matches!(mode, InputMode::Line { .. } | InputMode::Stream);
        let input = if own || isatty(stdin.as_fd()) {
            None
        } else {
            Some(File::options().read(true).write(true).open("/dev/tty")?)
        };
        let signals = screen::signal_mask()?;
        // FreeBSD signal(3) assigns 32 to SIGTHR. sigfillset includes it,
        // but sigaction rejects a handler for it (tests/foreground.rs).
        #[cfg(target_os = "freebsd")]
        let signals = signals & !sigmask(32);
        if OWNED.swap(true, Ordering::AcqRel) {
            return Err(io::Error::other("terminal already in use"));
        }
        let mut tty = Self {
            input,
            stdin,
            // Let a background TCSETS stop the job (POSIX Terminal Access Control).
            change_mask: signals & !sigmask(SIGTTOU),
            mode,
            saved: Termios::default(),
            actions: Vec::new(),
            eof: false,
        };
        let action = guard::action(tty.change_mask);
        if let InputMode::Line { catch_term } = mode {
            // POSIX ed/ex Asynchronous Events. Keep the caller's settings
            // and leave the snapshot slot empty in canonical mode.
            tty.install(SIGINT, action)?;
            tty.install(SIGHUP, action)?;
            if catch_term {
                tty.install(SIGTERM, action)?;
            }
            tty.install(SIGQUIT, Sigaction::ignore())?;
            return Ok(tty);
        }
        // A stream of keys has no settings to change or to give back.
        let settings = !matches!(mode, InputMode::Stream) || isatty(tty.fd());
        if settings {
            tty.saved = terminal_attributes(tty.fd())?;
            guard::restore_at_exit()?;
        }
        // Leave reserved signals, ignored notifications, and
        // continuation alone. No handler can catch SIGSTOP or SIGKILL.
        for sig in 1..=64 {
            if signals & sigmask(sig) == 0
                || matches!(sig, SIGKILL | SIGSTOP | SIGCONT | SIGCHLD | SIGURG)
            {
                continue;
            }
            // Let the kernel stop a background opener and restart TCSETS on fg.
            let handler = if sig == SIGTTOU {
                Sigaction::default_action()
            } else {
                action
            };
            tty.install(sig, handler)?;
        }
        if settings {
            guard::publish(tty.fd(), tty.saved);
            tty.raw()?;
        }
        Ok(tty)
    }
    /// For a program that can hold something unsaved: a command, a FIFO, or a screen whose reader
    /// has gone gives it an error, and does not end it. It stays so after this guard too.
    pub fn with_unsaved(mut self) -> io::Result<Self> {
        bu_sys::ignore_sigpipe()?;
        self.actions.retain(|(sig, _)| *sig != SIGPIPE);
        Ok(self)
    }
    fn install(&mut self, sig: i32, action: Sigaction) -> io::Result<()> {
        let mut old = Sigaction::default();
        sigaction(sig, Some(&action), Some(&mut old))?;
        self.actions.push((sig, old));
        Ok(())
    }
    fn fd(&self) -> BorrowedFd<'_> {
        self.input
            .as_ref()
            .map_or_else(|| self.stdin.as_fd(), AsFd::as_fd)
    }
    fn has_settings(&self) -> bool {
        match self.mode {
            InputMode::Line { .. } => false,
            InputMode::Stream => isatty(self.fd()),
            _ => true,
        }
    }
    /// Give a foreground command the original settings, keeping the signal guards.
    pub fn restore(&self) -> io::Result<()> {
        if !self.has_settings() {
            return Ok(());
        }
        set_terminal_attributes(self.fd(), TCSANOW, &self.saved)
    }
    /// Leave the terminal to a foreground program until this guard is dropped. A hangup and
    /// SIGTERM are still held, for `hung_up` to tell. The interrupt and the quit key are the
    /// program's, and the other signals do what they did before the guard.
    pub fn lend(&self) -> io::Result<()> {
        self.restore()?;
        guard::release();
        for (sig, old) in &self.actions {
            if !matches!(*sig, SIGHUP | SIGTERM | SIGINT | SIGQUIT) {
                sigaction(*sig, Some(old), None)?;
            }
        }
        Ok(())
    }
    /// Whether the terminal hung up, or SIGTERM came. An interrupt before it does not hide it.
    pub fn hung_up(&self) -> bool {
        guard::hung_up()
    }
    /// Reapply the selected input settings after restoring the tty.
    pub fn raw(&self) -> io::Result<()> {
        if !self.has_settings() {
            return Ok(());
        }
        let mut attrs = self.saved;
        // termios(3), TCGETS bits as in stty/src/modes.rs. The two
        // noncanonical profiles follow the watch and top key captures.
        match self.mode {
            InputMode::Line { .. } => return Ok(()),
            InputMode::Raw | InputMode::Editor => {
                screen::raw(&mut attrs)?;
                // termios(3), vi/suite Linux PTY captures. The editor
                // addresses the cursor itself and reads the signal keys.
                if matches!(self.mode, InputMode::Editor) {
                    attrs.c_lflag &= !ECHOE;
                    attrs.c_oflag = (self.saved.c_oflag | OPOST) & !ONLCR;
                }
            }
            InputMode::Reader => {
                // info/suite Linux PTY captures. ^V is a key, and not a quote:
                // the reference moves the quote to a byte that no key sends.
                screen::raw(&mut attrs)?;
                attrs.c_lflag = self.saved.c_lflag & !(ICANON | ECHO | ECHONL) | ISIG;
                attrs.c_oflag = (self.saved.c_oflag | OPOST) & !ONLCR;
                attrs.c_cc[VLNEXT] = u8::MAX;
                // ^Y and ^T are keys too, which these terminals take for themselves.
                #[cfg(any(target_os = "macos", target_os = "freebsd"))]
                for key in [cc::VDSUSP, cc::VSTATUS] {
                    attrs.c_cc[key] = screen::DISABLED;
                }
            }
            InputMode::Boxes => {
                // whiptail/suite Linux PTY captures.
                screen::raw(&mut attrs)?;
                attrs.c_iflag = self.saved.c_iflag & iflag::IXON;
                attrs.c_lflag = ISIG | lflag::NOFLSH;
                for key in [cc::VINTR, cc::VQUIT, cc::VSUSP, VLNEXT] {
                    attrs.c_cc[key] = screen::DISABLED;
                }
                attrs.c_cc[cc::VEOF] = 1;
            }
            InputMode::Cbreak | InputMode::Stream | InputMode::Prompt => {
                attrs.c_lflag &= !(ICANON | ECHO | ECHONL);
                attrs.c_lflag |= ISIG;
                attrs.c_cc[VMIN] = 1;
                attrs.c_cc[VTIME] = 0;
                if !matches!(self.mode, InputMode::Prompt) {
                    attrs.c_iflag &= !ICRNL;
                    attrs.c_oflag &= !ONLCR;
                    if matches!(self.mode, InputMode::Stream) {
                        // Keys that were typed before an interrupt still count.
                        attrs.c_lflag |= lflag::NOFLSH;
                    }
                } else {
                    attrs.c_iflag |= screen::BRKINT;
                    attrs.c_lflag &= !(ECHOE | ECHOCTL);
                    // ^O is a key of top. This terminal takes it to drop the output.
                    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
                    {
                        attrs.c_cc[screen::VDISCARD] = screen::DISABLED;
                    }
                }
            }
        }
        // A stop between the last check and TCSETS must not re-arm raw
        // mode behind the handler's back.
        let mut mask = 0;
        sigprocmask(SIG_SETMASK, Some(&self.change_mask), Some(&mut mask))?;
        let result = if self.stopping() || guard::suspending() {
            Ok(())
        } else {
            set_terminal_attributes(self.fd(), TCSANOW, &attrs)
        };
        sigprocmask(SIG_SETMASK, Some(&mask), None)?;
        result
    }
    pub fn suspend_requested(&self) -> bool {
        guard::take_suspend()
    }
    pub fn suspend(&self) -> io::Result<()> {
        // The guard already restored the foreground terminal before requesting suspension.
        // SIGCONT resumes execution here, outside the signal handler.
        kill(std::process::id() as i32, SIGSTOP)?;
        self.raw()
    }
    pub fn window(&self) -> (usize, usize) {
        let w = window_size(io::stdout().as_fd())
            .or_else(|_| window_size(self.fd()))
            .unwrap_or_default();
        (
            if w.ws_row == 0 { 24 } else { w.ws_row as usize },
            if w.ws_col == 0 { 80 } else { w.ws_col as usize },
        )
    }
    pub fn size(&self) -> (usize, usize) {
        let (height, width) = self.window();
        // watch(1) environment overrides. Default geometry follows btest's PTY.
        let dimension = |key: &str, fallback: usize| {
            std::env::var(key)
                .ok()
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|v| *v > 0)
                .map(usize::from)
                .unwrap_or(fallback)
        };
        (dimension("LINES", height), dimension("COLUMNS", width))
    }
    /// Let these signals end the program in order too, so that it leaves the screen fit for
    /// use. Without this, they end the process at once.
    pub fn end_on(&self, signals: &[i32]) {
        guard::end_on(signals)
    }
    pub fn stopping(&self) -> bool {
        guard::stopping()
    }
    /// Consume the termination request while servicing a command's pipe.
    pub fn take_signal(&self) -> Option<i32> {
        guard::take_stop()
    }
    /// Whether something was typed that nobody has read yet.
    pub fn has_input(&self) -> bool {
        screen::poll_input(Some(self.fd()), Duration::ZERO).unwrap_or(false)
    }
    /// Keep signal handling responsive even when a child holds a silent pipe.
    pub fn readable(&self, pipe: &io::PipeReader) -> io::Result<bool> {
        Self::ready(pipe.as_fd())
    }
    fn ready(fd: BorrowedFd<'_>) -> io::Result<bool> {
        match screen::poll_input(Some(fd), Duration::from_millis(100)) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(false),
            result => result,
        }
    }
    /// A process-directed SIGINT does not flush the unfinished canonical
    /// input line as the terminal's interrupt key does (termios(3)).
    pub fn discard_input(&self) -> io::Result<()> {
        if isatty(self.fd()) {
            screen::discard_input(self.fd())?;
        }
        Ok(())
    }
    pub fn wait(&mut self, timeout: Duration) -> io::Result<Event> {
        // A prompt cannot receive a key once the input stream has ended.
        if self.eof && timeout == Duration::MAX {
            return Ok(Event::Eof);
        }
        self.serve(timeout, !self.eof)
    }
    /// The same without a look at the keys: what is typed stays for the next `wait`.
    pub fn rest(&mut self, time: Duration) -> io::Result<Event> {
        self.serve(time, false)
    }
    fn serve(&mut self, timeout: Duration, keys: bool) -> io::Result<Event> {
        let start = Instant::now();
        loop {
            if let Some(sig) = self.take_signal() {
                return Ok(Event::Signal(sig));
            }
            if self.suspend_requested() {
                return Ok(Event::Suspend);
            }
            if guard::take_resize() {
                return Ok(Event::Resize);
            }
            let active = keys.then(|| self.fd());
            // Bound signal latency if delivery races the transition into poll.
            let left = timeout
                .saturating_sub(start.elapsed())
                .min(Duration::from_millis(100));
            match screen::poll_input(active, left) {
                Ok(false) if start.elapsed() >= timeout => return Ok(Event::Timeout),
                Ok(false) => continue,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
                Ok(true) => {}
            }
            let mut byte = [0];
            match screen::read_input(self.fd(), &mut byte) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(Event::Eof);
                }
                Ok(_) => return Ok(Event::Key(byte[0])),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}
// BufRead retries Interrupted. Return a distinct error to unwind nested
// commands, leaving the signal for the editor. The bounded poll closes
// the same check-to-wait race as wait().
impl io::Read for &Terminal {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        while !self.stopping() {
            if Terminal::ready(self.fd())? && !self.stopping() {
                match bu_sys::shell::read(self.fd().as_raw_fd(), bytes) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => return result,
                }
            }
        }
        Err(io::Error::other("input interrupted"))
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        guard::release();
        for (sig, old) in &self.actions {
            let _ = sigaction(*sig, Some(old), None);
        }
        OWNED.store(false, Ordering::Release);
    }
}
