//! The terminal, which the screen and the question about a file that another editor has open
//! share: a command that opens a file asks in the middle of its work, and goes on with the
//! answer.
use crate::notice;
use bu_lines::{Answer, Asks, Opener};
use bu_screen::{Decoder, Event, Input, InputMode, Screen, Terminal};
use bu_sys::signal::{SIGINT, SIGQUIT};
use std::{
    cell::{RefCell, RefMut},
    fs::File,
    io::{self, Write},
    process::ExitCode,
    time::Duration,
};

pub(crate) type Display = Screen<io::BufWriter<io::StdoutLock<'static>>>;

pub(crate) struct Parts {
    /// None while the output of a shell command is on the terminal.
    pub screen: Option<Display>,
    pub tty: Terminal,
    pub decoder: Decoder,
    /// What ends the program, though a question was open.
    pub signal: Option<i32>,
}

pub(crate) struct Console {
    /// What the screen has while it is there.
    parts: RefCell<Option<Parts>>,
    /// Keys that come before those of the terminal, from the option -s.
    keys: RefCell<Vec<u8>>,
    /// Where typed keys go, for the options -w and -W.
    record: Option<File>,
}

fn enter() -> io::Result<Display> {
    let mut screen = Screen::new(io::BufWriter::new(io::stdout().lock()), false)?;
    screen.bracketed_paste(true)?;
    Ok(screen)
}

impl Console {
    pub fn new(keys: Vec<u8>, record: Option<File>) -> Self {
        Self {
            parts: RefCell::default(),
            keys: keys.into(),
            record,
        }
    }

    /// The terminal and the screen, which start with the first use.
    pub fn parts(&self) -> io::Result<RefMut<'_, Parts>> {
        let mut parts = self.parts.borrow_mut();
        let own = match parts.take() {
            Some(own) => own,
            None => {
                let mut decoder = Decoder::default();
                decoder.push(&self.keys.take());
                let tty = Terminal::open_in(InputMode::Editor)?;
                Parts {
                    screen: Some(enter()?),
                    tty,
                    decoder,
                    signal: None,
                }
            }
        };
        Ok(RefMut::map(parts, |parts| parts.insert(own)))
    }

    /// Leave the screen, and give the terminal back.
    pub fn close(&self) {
        self.parts.take();
    }

    /// Leave it because the first file was not opened. Returns how the program ends if the
    /// user said so, and not the file.
    pub fn end(&self, error: &str) -> Option<ExitCode> {
        let signal = self.parts.take().and_then(|parts| parts.signal);
        match signal {
            Some(signal) => Some(die(signal)),
            None => (error == bu_lines::REFUSED).then_some(ExitCode::FAILURE),
        }
    }

    /// The next key, or what else comes, for as long as `limit` says.
    pub fn input(&self, parts: &mut Parts, limit: Duration) -> io::Result<Input> {
        read_input(
            &mut parts.decoder,
            &mut parts.tty,
            self.record.as_ref(),
            limit,
        )
    }

    fn question(&self, long: bool, name: &[u8], opener: &Opener) -> io::Result<Answer> {
        let mut parts = self.parts()?;
        if long {
            parts.tty.raw()?;
        }
        // Keys that were typed before the question was there are no answer to it.
        parts.tty.discard_input()?;
        loop {
            parts.resume()?;
            let (rows, cols) = parts.tty.size();
            let (lines, row, col) = notice::question(name, opener, rows, cols);
            if let Some(screen) = &mut parts.screen {
                screen.draw_at(rows, cols, &lines, row, col)?;
            }
            match self.input(&mut parts, Duration::MAX)? {
                Input::Key(key) => {
                    if let Some(answer) = notice::answer(&key, opener) {
                        return Ok(answer);
                    }
                }
                Input::Signal(SIGINT | SIGQUIT) => {
                    parts.tty.raw()?;
                    return Ok(Answer::Quit);
                }
                Input::Signal(signal) => {
                    parts.signal = Some(signal);
                    return Ok(Answer::Abort);
                }
                Input::Suspend => parts.suspend()?,
                Input::Eof => return Ok(Answer::Abort),
                Input::Resize | Input::Timeout => {}
            }
        }
    }
}

impl Asks for Console {
    fn ask(&self, name: &[u8], opener: &Opener) -> Answer {
        // Nobody can say yes where there is no terminal.
        bu_lines::rest(|long| self.question(long, name, opener)).unwrap_or(Answer::Abort)
    }
}

impl Parts {
    /// Show the screen again after the output of a shell command.
    pub fn resume(&mut self) -> io::Result<()> {
        if self.screen.is_none() {
            // The primary screen remembers its cursor across alternate-screen visits.
            io::stdout().write_all(b"\r\n")?;
            self.screen = Some(enter()?);
        }
        Ok(())
    }

    pub fn suspend(&mut self) -> io::Result<()> {
        match &mut self.screen {
            Some(active) => active.suspend(&self.tty, true),
            None => self.tty.suspend(),
        }
    }
}

/// End by a signal. The terminal and the signal actions are as they were already.
pub(crate) fn die(signal: i32) -> ExitCode {
    let _ = io::stderr().write_all(b"\r\n");
    let _ = bu_sys::process::kill(std::process::id() as i32, signal);
    ExitCode::FAILURE
}

// bu-lines flushes ex output before starting a shell, including read and
// write pipes. Drop the alternate screen at that boundary and retain the
// signal handlers while the child uses the original terminal settings.
pub(crate) struct ExOutput<'a> {
    pub text: Vec<u8>,
    pub console: &'a Console,
}

impl Write for ExOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.text.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        let mut parts = self.console.parts()?;
        if parts.screen.take().is_some() {
            parts.tty.restore()?;
            let mut stdout = io::stdout().lock();
            stdout.write_all(b"\r\n")?;
            stdout.write_all(&std::mem::take(&mut self.text))?;
            stdout.flush()?;
        }
        Ok(())
    }
}

// With -w FILE or -W FILE, each byte read from the terminal is also written
// to the script output before it is decoded. The 50 ms Escape wait matches
// Decoder::read.
fn read_input(
    decoder: &mut Decoder,
    tty: &mut Terminal,
    record: Option<&File>,
    limit: Duration,
) -> io::Result<Input> {
    let Some(mut file) = record else {
        return decoder.read_distinct_lf(tty, limit);
    };
    let mut expired = false;
    loop {
        if let Some(key) = decoder.take_distinct_lf(expired) {
            return Ok(Input::Key(key));
        }
        let wait = if decoder.is_waiting() {
            Duration::from_millis(50)
        } else {
            limit
        };
        match tty.wait(wait)? {
            Event::Key(b) => {
                file.write_all(&[b])?;
                decoder.push(&[b]);
                expired = false;
            }
            Event::Timeout if !decoder.is_waiting() => return Ok(Input::Timeout),
            Event::Timeout => expired = true,
            Event::Resize => return Ok(Input::Resize),
            Event::Suspend => return Ok(Input::Suspend),
            Event::Signal(n) => return Ok(Input::Signal(n)),
            Event::Eof => {
                return Ok(decoder
                    .take_distinct_lf(true)
                    .map_or(Input::Eof, Input::Key))
            }
        }
    }
}
