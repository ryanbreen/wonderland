//! Play one log, with the pauses that it had.
use bu_iolog::{Event, Info, Reader, Stream};
use bu_screen::{Event as Input, InputMode, Terminal};
use bu_sys::{signal::SIGTSTP, terminal::window_size};
use std::{
    io::{self, IsTerminal, Write},
    os::fd::AsFd,
    time::{Duration, Instant},
};

/// How long a terminal gets to take another size.
const PATIENCE: Duration = Duration::from_secs(1);

pub struct Options {
    /// The streams to show.
    pub shown: [bool; 5],
    /// Go on until the log is complete.
    pub follow: bool,
    /// The longest pause, in seconds.
    pub longest: f64,
    /// More than 0.
    pub speed: f64,
    /// Show without a pause what came up to here.
    pub offset: Duration,
    /// Keep the pauses in which the command was stopped.
    pub stopped: bool,
    pub resize: bool,
    pub interactive: bool,
}

pub enum Stop {
    /// Nothing was logged.
    Empty,
    Log(String),
    Output(io::Error),
}
impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Self::Output(e)
    }
}

struct Player {
    options: Options,
    tty: Option<Terminal>,
    /// The size that the terminal had, when it was changed.
    before: Option<(u16, u16)>,
}

/// The lines and columns of standard output.
fn size() -> Option<(u16, u16)> {
    let size = window_size(io::stdout().as_fd()).ok()?;
    Some((size.ws_row, size.ws_col)).filter(|&(lines, columns)| lines > 0 && columns > 0)
}
/// The control sequence of xterm for another size, which others follow too.
fn resize(size: (u16, u16)) -> io::Result<()> {
    let mut out = io::stdout().lock();
    write!(out, "\x1b[8;{};{}t", size.0, size.1)?;
    out.flush()
}

pub fn play(info: &Info, mut log: Reader, options: Options) -> Result<(), Stop> {
    let mut out = io::stdout();
    let head = [b"Replaying sudo session: ", &info.line()[..]].concat();
    out.write_all(&head)?;
    out.flush()?;
    let interactive = options.interactive && io::stdin().is_terminal() && out.is_terminal();
    let xterm = std::env::var("TERM").is_ok_and(|term| term.starts_with("xterm"));
    let mut player = Player {
        tty: match interactive {
            true => Some(Terminal::open_input(InputMode::Cbreak)?),
            false => None,
        },
        options,
        before: None,
    };
    player.options.resize &= interactive && xterm;
    let told = (info.lines, info.columns);
    player.fit(told, PATIENCE)?;
    let real = size().unwrap_or((24, 80));
    let mut end = "\r\n".to_string();
    if real.0 < told.0 || real.1 < told.1 {
        end = format!(
            "Warning: your terminal is too small to properly replay the log.\n\
             Log geometry is {} x {}, your terminal's geometry is {} x {}.\r\n",
            told.0, told.1, real.0, real.1
        );
    }
    // In a file or a pipe, this comes behind the output of the command, as in
    // the original.
    let first = out.is_terminal();
    if first {
        out.write_all(end.as_bytes())?;
        out.flush()?;
    }
    let mut played = player.run(&mut log);
    if let Some(size) = player.before {
        played = played.and(resize(size).map_err(Stop::Output));
    }
    if !first {
        out.write_all(end.as_bytes())?;
        out.flush()?;
    }
    played
}

impl Player {
    fn run(&mut self, log: &mut Reader) -> Result<(), Stop> {
        let (mut at, mut stopped, mut any) = (Duration::ZERO, false, false);
        while let Some(entry) = log.next().map_err(Stop::Log)? {
            any = true;
            at = at.saturating_add(entry.after);
            let mut after = entry.after.min(at.saturating_sub(self.options.offset));
            if stopped && !self.options.stopped {
                after = Duration::ZERO;
            }
            self.pause(after.as_secs_f64())?;
            match entry.event {
                Event::Data(stream, count) => {
                    stopped = false;
                    self.show(log, stream, count)?;
                }
                Event::Size(lines, columns) => self.fit((lines, columns), Duration::ZERO)?,
                Event::Signal(name) => stopped = name != "CONT",
            }
        }
        if any {
            Ok(())
        } else {
            Err(Stop::Empty)
        }
    }

    fn show(&self, log: &mut Reader, stream: Stream, count: usize) -> Result<(), Stop> {
        if !self.options.shown[stream as usize] {
            let left = log.take(stream, count, |_| Ok(()));
            return left.map_err(|e| Stop::Log(format!("{}: {}", stream.name(), told(&e))));
        }
        let mut out = io::stdout().lock();
        // The terminal does not add to the line breaks now, and those of a pipe
        // have never been through one.
        let bare = self.tty.is_some() && stream != Stream::TtyOut;
        let mut failed = None;
        let taken = log.take(stream, count, |bytes| {
            let written = if bare {
                let lines: Vec<_> = bytes.split(|&b| b == b'\n').collect();
                out.write_all(&lines.join(&b"\r\n"[..]))
            } else {
                out.write_all(bytes)
            };
            written.map_err(|e| {
                failed = Some(e);
                io::ErrorKind::Other.into()
            })
        });
        if let Some(e) = failed {
            return Err(Stop::Output(e));
        }
        taken.map_err(|e| Stop::Log(format!("{}: {}", stream.name(), told(&e))))?;
        Ok(out.flush()?)
    }

    /// Give the terminal this size, if it takes one, and wait until it has it.
    fn fit(&mut self, wanted: (u16, u16), patience: Duration) -> io::Result<()> {
        let now = size();
        let Some(now) = now.filter(|&now| self.options.resize && now != wanted) else {
            return Ok(());
        };
        if wanted.0 == 0 || wanted.1 == 0 {
            return Ok(());
        }
        self.before.get_or_insert(now);
        resize(wanted)?;
        let start = Instant::now();
        while size() != Some(wanted) && start.elapsed() < patience {
            self.key(Duration::from_millis(20))?;
        }
        Ok(())
    }

    /// Wait so many seconds of the log.
    fn pause(&mut self, mut seconds: f64) -> io::Result<()> {
        let mut longest = self.options.longest;
        loop {
            // A signal ends a log without pauses too.
            let real = (seconds / self.options.speed).min(longest).max(0.0);
            // No log is longer than some centuries.
            let real = Duration::from_secs_f64(real.min(1e10));
            if self.tty.is_none() {
                std::thread::sleep(real);
                return Ok(());
            }
            let start = Instant::now();
            let speed = self.options.speed;
            let key = self.key(real)?;
            let elapsed = start.elapsed().as_secs_f64();
            seconds -= elapsed * speed;
            longest -= elapsed;
            // The keys are in the manual.
            match key {
                Input::Key(b'\n' | b'\r') | Input::Timeout => return Ok(()),
                Input::Key(b' ') => loop {
                    if let Input::Key(_) | Input::Eof = self.key(Duration::MAX)? {
                        break;
                    }
                },
                Input::Key(b'<') => self.options.speed = (speed / 2.0).max(1e-3),
                Input::Key(b'>') => self.options.speed = (speed * 2.0).min(1e3),
                Input::Eof => self.tty = None,
                _ => (),
            }
        }
    }

    /// Wait for a key. A signal acts as it does without us, once the terminal is
    /// as it was.
    fn key(&mut self, time: Duration) -> io::Result<Input> {
        let Some(tty) = &mut self.tty else {
            return Ok(Input::Eof);
        };
        let event = tty.wait(time)?;
        let signal = match event {
            Input::Signal(signal) => signal,
            Input::Suspend => SIGTSTP,
            _ => return Ok(event),
        };
        let now = size();
        if let Some(size) = self.before {
            resize(size)?;
        }
        self.tty = None;
        bu_sys::process::kill(std::process::id() as i32, signal)?;
        // After a stop, or a signal that is ignored.
        self.tty = Some(Terminal::open_input(InputMode::Cbreak)?);
        if let Some(size) = now.filter(|_| self.before.is_some()) {
            resize(size)?;
        }
        Ok(event)
    }
}

fn told(e: &io::Error) -> String {
    bu_diag::file_error(e)
}
