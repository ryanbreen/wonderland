//! How far a check is: lines for another program, or a bar on the terminal. And
//! what the user asks of a check while it runs, with a key or a signal.
use bu_ext2::Halt;
use bu_sys::{
    handlers::caught,
    screen::{read_input, ECHO, ICANON, VMIN, VTIME},
    set_terminal_attributes,
    signal::{sigaction, Sigaction, SIGINT, SIGTERM, SIGUSR1, SIGUSR2},
    terminal::TCSANOW,
    terminal_attributes,
};
use std::{
    fs::File,
    io::{self, Error, ErrorKind, IsTerminal, Result, Write},
    os::fd::AsFd,
    time::SystemTime,
};

/// How much of the whole is behind the check when each of the passes begins.
const PARTS: [f64; 6] = [0., 70., 90., 92., 95., 100.];
/// The end of the bar, which turns with every change.
const TURNS: [char; 4] = ['|', '/', '-', '\\'];
/// The room of a line for the name and the bar.
const ROOM: usize = 66;

enum Sink {
    /// A bar on standard output.
    Bar,
    /// Lines to standard output, among those of the check.
    Lines,
    /// Lines to another descriptor.
    Other(File),
}
pub struct Progress {
    sink: Sink,
    on: bool,
    /// How often each of the signals came that turn it on and off.
    seen: [u32; 2],
    /// Whether a bar stands on the line.
    shown: bool,
    turn: usize,
    /// The share in thousandths and the eighth of a second of the last bar.
    last: (u32, u64),
    terminal: bool,
}
impl Progress {
    /// Show it in the way that -C asks for: 0 is a bar, and any other number is a
    /// descriptor. With a minus sign, nothing is shown until SIGUSR1 comes.
    pub fn new(asked: Option<i32>) -> Result<Self> {
        for sig in [SIGINT, SIGTERM, SIGUSR1, SIGUSR2] {
            sigaction(sig, Some(&Sigaction::counted()), None)?;
        }
        let sink = match asked.map_or(0, i32::unsigned_abs) {
            0 => Sink::Bar,
            1 => Sink::Lines,
            fd => Sink::Other(File::from(bu_sys::shell::duplicate_number(fd as i32)?)),
        };
        Ok(Self {
            sink,
            on: asked.is_some_and(|fd| fd >= 0),
            seen: [0; 2],
            shown: false,
            turn: 0,
            last: (0, 0),
            terminal: io::stdout().is_terminal(),
        })
    }
    pub fn at(
        &mut self,
        out: &mut impl Write,
        name: &[u8],
        pass: u8,
        done: usize,
        all: usize,
    ) -> Result<()> {
        let seen = [SIGUSR1, SIGUSR2].map(caught);
        if seen != self.seen {
            self.on = seen[0] != self.seen[0];
            self.seen = seen;
            if !self.on {
                self.clear(out)?;
            }
        }
        if !self.on {
            return Ok(());
        }
        let line = || [format!("{pass} {done} {all} ").as_bytes(), name, b"\n"].concat();
        match &mut self.sink {
            Sink::Lines => return out.write_all(&line()),
            Sink::Other(file) => return file.write_all(&line()),
            Sink::Bar => {}
        }
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let eighth = (now.unwrap_or_default().as_millis() / 125) as u64;
        let Some(bar) = self.bar(name.len(), pass, done, all, eighth) else {
            return Ok(());
        };
        self.shown = true;
        self.put(out, &[name, bar.as_bytes()].concat())
    }
    /// What stands behind the name, unless it changed too little or too lately.
    fn bar(
        &mut self,
        name: usize,
        pass: u8,
        done: usize,
        all: usize,
        eighth: u64,
    ) -> Option<String> {
        let [from, to] = [pass - 1, pass].map(|i| PARTS[usize::from(i)]);
        let part = if all == 0 {
            1.
        } else {
            done as f64 / all as f64
        };
        let share = from + (to - from) * part;
        let end = share >= 100.;
        let tenths = (share * 10.).round() as u32;
        if tenths == self.last.0 || eighth == self.last.1 && !end {
            return None;
        }
        self.last = (tenths, eighth);
        let width = ROOM.saturating_sub(name) & !7;
        let full = (share * width as f64 / 100.).round() as usize;
        let turn = if end { 0 } else { self.turn };
        self.turn = (self.turn + 1) % TURNS.len();
        let (turn, bar) = (TURNS[turn], "=".repeat(full));
        Some(format!(": |{bar:width$}{turn} {share:4.1}%   \r"))
    }
    /// Take the bar away before something else is said.
    pub fn clear(&mut self, out: &mut impl Write) -> Result<()> {
        if std::mem::take(&mut self.shown) {
            self.put(out, format!("{:79}\r", "").as_bytes())?;
        }
        Ok(())
    }
    /// A program that reads the output finds the bar between two marks.
    fn put(&self, out: &mut impl Write, text: &[u8]) -> Result<()> {
        if self.terminal {
            out.write_all(text)?;
        } else {
            out.write_all(&[b"\x01", text, b"\x02"].concat())?;
        }
        out.flush()
    }
}

/// End the check when a signal asked for that.
pub fn wanted() -> Result<()> {
    if caught(SIGINT) | caught(SIGTERM) != 0 {
        return Err(Error::other(Halt::Canceled));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Yes,
    No,
    /// Yes, and to all that is asked after this.
    All,
}
impl Answer {
    /// What a key means, if anything.
    fn of(key: u8) -> Option<Self> {
        match key {
            // A space, Enter, and Escape take what is offered.
            b'y' | b'Y' | b' ' | b'\n' | b'\r' | 0x1b => Some(Self::Yes),
            // Control and D is the end of the input.
            b'n' | b'N' | 4 => Some(Self::No),
            b'a' | b'A' => Some(Self::All),
            _ => None,
        }
    }
}
/// Wait for a key that is an answer. The terminal gives it at once, and has its
/// modes back afterwards.
pub fn answer() -> Result<Answer> {
    let input = io::stdin();
    let fd = input.as_fd();
    let modes = terminal_attributes(fd)?;
    let mut keys = modes;
    keys.c_lflag &= !(ICANON | ECHO);
    keys.c_cc[VMIN] = 1;
    keys.c_cc[VTIME] = 0;
    set_terminal_attributes(fd, TCSANOW, &keys)?;
    let mut key = [0];
    let found = loop {
        if let Err(e) = wanted() {
            break Err(e);
        }
        match read_input(fd, &mut key) {
            // Without an answer nothing is changed.
            Ok(0) => break Ok(Answer::No),
            Ok(_) => {
                if let Some(answer) = Answer::of(key[0]) {
                    break Ok(answer);
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => break Err(e),
        }
    };
    set_terminal_attributes(fd, TCSANOW, &modes)?;
    found
}

#[test]
fn a_bar_shows_each_tenth_once_and_not_too_often() {
    let mut progress = Progress::new(None).unwrap();
    let mut bar = |name, pass, done, all, eighth| progress.bar(name, pass, done, all, eighth);
    // What the original shows for groups of a small volume.
    assert_eq!(bar(1, 1, 0, 3, 1), None);
    let first = bar(1, 1, 1, 3, 2).unwrap();
    assert_eq!(first, format!(": |{:64}| 23.3%   \r", "=".repeat(15)));
    assert_eq!(bar(1, 1, 2, 3, 2), None);
    let next = bar(6, 2, 0, 9, 3).unwrap();
    assert_eq!(next, format!(": |{:56}/ 70.0%   \r", "=".repeat(39)));
    assert_eq!(bar(6, 2, 0, 9, 4), None);
    let last = bar(63, 5, 6, 6, 3).unwrap();
    assert_eq!(last, ": || 100.0%   \r");
}
