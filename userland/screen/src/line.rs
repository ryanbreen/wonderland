//! Windows for a line of the computer, such as /dev/ttyUSB0, and the breaks that they send.
use crate::{
    model::{Context, Id, Session, Window},
    server::WINDOW,
};
use bu_mux::text;
use bu_sys::{
    serial::{self, flag},
    terminal::{cc, iflag, lflag, Termios, TCSANOW},
};
use std::{fs::File, os::fd::AsFd, os::unix::fs::FileTypeExt, path::PathBuf, sync::mpsc, thread, time::Duration};

/// The ways to send a break, as `breaktype` calls them. Here, all are the same: the line is told to begin one and to end it.
const TYPES: [&str; 3] = ["TIOCSBRK", "TCSBRK", "tcsendbreak"];
/// The last of them is what a session begins with.
pub const USUAL: usize = 2;
/// A break is this long for each number that is asked for, and never longer than `LONGEST` numbers.
const UNIT: Duration = Duration::from_millis(250);
const LONGEST: u32 = 60;
/// How long the server waits to hear that a break began, or that a line is closed. Either can take as long as the other
/// end of the line takes nothing, and goes on by itself then.
const SOON: Duration = Duration::from_millis(100);

/// A break, which a thread of its own begins and ends: what still waits to be sent comes before it.
pub struct Break {
    /// It ends when this is dropped.
    _goes_on: mpsc::Sender<()>,
    thread: thread::JoinHandle<()>,
}

impl Break {
    fn begin(line: File, time: Duration, before: Option<Self>) -> std::io::Result<Self> {
        let (goes_on, ended) = mpsc::channel();
        let (say, began) = mpsc::channel();
        let thread = thread::Builder::new().spawn(move || {
            // Its end would be the end of this one.
            if let Some(Self { _goes_on, thread }) = before { drop(_goes_on); let _ = thread.join(); }
            let result = serial::set_break(line.as_fd(), true);
            let is_on = result.is_ok();
            let _ = say.send(result);
            if is_on {
                let _: Result<(), _> = ended.recv_timeout(time);
                let _ = serial::set_break(line.as_fd(), false);
            }
        })?;
        began.recv_timeout(SOON).unwrap_or(Ok(()))?;
        Ok(Self { _goes_on: goes_on, thread })
    }
}

/// End a break and close its line in a thread of its own: the system first sends what still waits. That is mostly done at once.
fn close(line: File, last: Option<Break>) {
    let (say, closed) = mpsc::channel::<()>();
    let _ = thread::Builder::new().spawn(move || {
        if let Some(Break { _goes_on, thread }) = last { drop(_goes_on); let _ = thread.join(); }
        drop(line);
        drop(say);
    });
    let _ = closed.recv_timeout(SOON);
}

/// Whether the first word for a new window is a line: a device below /dev, or what is not there.
pub fn is_line(word: &str) -> bool {
    word.starts_with("/dev/") && std::fs::metadata(path(word)).map_or(true, |found| found.file_type().is_char_device())
}

fn path(word: &str) -> PathBuf { PathBuf::from(bu_sys::os_string(text::to_bytes(word))) }

/// The modes of a line, from those it has. Words that say nothing here are passed over.
fn settle(modes: &mut Termios, words: &str) {
    modes.c_iflag = modes.c_iflag & iflag::IXON | serial::BREAK_INTERRUPTS | serial::NO_BAD_PARITY;
    modes.c_oflag = 0;
    modes.c_lflag &= !(lflag::ISIG | lflag::ICANON | lflag::ECHO);
    // The upper bits have the rate on Linux.
    modes.c_cflag = flag::EIGHT | flag::READ | flag::LOCAL;
    serial::set_rate(modes, 9600);
    (modes.c_cc[cc::VMIN], modes.c_cc[cc::VTIME]) = (100, 2);
    for word in words.split(',') {
        let (on, name) = word.strip_prefix('-').map_or((true, word), |name| (false, name));
        let mut put = |of_input: bool, bits: u32| {
            let field = if of_input { &mut modes.c_iflag } else { &mut modes.c_cflag };
            *field = if on { *field | bits } else { *field & !bits };
        };
        match name {
            "cstopb" => put(false, flag::TWO_STOPS),
            "parenb" => put(false, flag::PARITY),
            "parodd" => put(false, flag::ODD),
            "ixon" => put(true, serial::STOPS_OUTPUT),
            "ixoff" => put(true, serial::STOPS_INPUT),
            "istrip" => put(true, serial::SEVEN_BITS),
            "cs7" if on => modes.c_cflag = modes.c_cflag & !flag::WORD_SIZE | flag::SEVEN,
            "cs8" if on => modes.c_cflag = modes.c_cflag & !flag::WORD_SIZE | flag::EIGHT,
            _ => if let Some(rate) = word.parse().ok().filter(|_| on) { serial::set_rate(modes, rate); },
        }
    }
}

/// Open the line that the words of a window ask for.
pub fn open(words: &[String]) -> std::io::Result<File> {
    let line = serial::open(&path(words.first().map_or("", String::as_str)))?;
    let mut modes = bu_sys::terminal_attributes(line.as_fd())?;
    settle(&mut modes, words.get(1).map_or("", String::as_str));
    bu_sys::set_terminal_attributes(line.as_fd(), TCSANOW, &modes)?;
    Ok(line)
}

/// What `info` says about the modem of a line: `!` is for a signal that is not there.
fn modem(signals: Option<u32>, modes: u32) -> String {
    let is_local = modes & flag::LOCAL != 0;
    let mut words = Vec::new();
    if signals.is_none() { words.push("NO-TTY?".to_owned()); }
    let all = [(serial::RTS, "RTS", false), (serial::CTS, "CTS", modes & flag::HARD_FLOW != 0), (serial::DTR, "DTR", false), (serial::DSR, "DSR", false), (serial::CARRIER, "CD", is_local), (serial::RING, "RI", false)];
    for (bit, name, by_system) in all {
        // A line without signals has a carrier nevertheless, if the system says so.
        let Some(is_on) = signals.map_or(by_system.then_some(true), |signals| Some(signals & bit != 0)) else { continue };
        let name = if is_on { name.to_owned() } else { format!("!{name}") };
        words.push(if by_system { format!("({name})") } else { name });
    }
    let words = words.join(" ");
    if is_local { format!("{{{words}}}") } else { words }
}

impl Window {
    /// The text about the modem for `info`, if this is a line.
    pub fn modem(&self) -> Option<String> {
        let line = self.program.as_ref().filter(|_| self.is_line)?;
        let modes = bu_sys::terminal_attributes(line.as_fd()).map_or(0, |modes| modes.c_cflag);
        Some(modem(serial::signals(line.as_fd()).ok(), modes))
    }

    /// Close what the window has open: the terminal of its program, or its line, with an end of a break there.
    pub fn close(&mut self) {
        let last = self.breaks.take();
        if let Some(line) = self.program.take().filter(|_| self.is_line) { close(line, last); }
    }
}

impl Session {
    /// Send a break. With `again`, the line is opened anew first.
    pub fn send_break(&mut self, context: &Context, id: Id, count: Option<u32>, again: bool) {
        let Some(window) = self.windows.get_mut(&id).filter(|window| window.is_line && !window.is_zombie) else { return };
        if again {
            if let Some(line) = &window.program {
                let _ = self.poller.remove(line.as_fd());
                // The line is opened at once, and it is for nobody else until it is closed.
                let _ = serial::discard_output(line.as_fd());
            }
            window.close();
            window.reader = Default::default();
            let opened = open(&window.words).and_then(|line| {
                window.typed.join(&line, &mut self.poller, WINDOW | u64::from(id))?;
                window.program = Some(line);
                Ok(())
            });
            if let Err(error) = opened {
                let message = format!("pow_break: {}: {}", window.tty, bu_diag::file_error(&error));
                self.program_ended(id);
                return self.complain(context, &message);
            }
        }
        let Some(line) = &window.program else { return };
        let time = UNIT * count.unwrap_or(1).clamp(1, LONGEST);
        match line.try_clone().and_then(|line| Break::begin(line, time, window.breaks.take())) {
            Ok(own) => window.breaks = Some(own),
            Err(error) => {
                let message = format!("break: {}: {}", window.tty, bu_diag::file_error(&error));
                self.complain(context, &message);
            }
        }
    }

    /// `breaktype` and `defbreaktype`, which are for all windows.
    pub fn choose_break(&mut self, context: &Context, name: &str, word: Option<&String>) {
        let done = match word {
            None => "is",
            Some(word) => match TYPES.iter().position(|own| own.eq_ignore_ascii_case(word)) {
                Some(kind) => { self.settings.break_type = kind; "set to" }
                None => return self.complain(context, &format!("{name}: one of tcsendbreak, TIOCSBRK, or TCSBRK expected")),
            },
        };
        let kind = self.settings.break_type;
        self.say(context, &format!("breaktype {done} ({kind}) {}", TYPES[kind]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settled(words: &str) -> Termios {
        let mut modes = Termios { c_iflag: !0, c_oflag: 5, c_lflag: !0, ..Termios::default() };
        settle(&mut modes, words);
        modes
    }

    #[test]
    fn words_set_a_line() {
        let usual = settled("");
        assert_eq!((usual.c_iflag, usual.c_oflag), (iflag::IXON | 6, 0));
        assert_eq!(usual.c_lflag & (lflag::ISIG | lflag::ICANON | lflag::ECHO), 0);
        assert_eq!((usual.c_cc[cc::VMIN], usual.c_cc[cc::VTIME]), (100, 2));
        let mut fast = usual;
        assert!(serial::set_rate(&mut fast, 115_200) && !serial::set_rate(&mut fast, 115_201));
        assert_eq!(settled("115200,cs8,-parenb,-cs7,nothing,,-9600,99999999999"), fast);
        assert_ne!(fast, usual);
        let other = settled("cs7,cstopb,parenb,parodd,-ixon,ixoff,istrip");
        assert_eq!(other.c_cflag ^ usual.c_cflag, flag::SEVEN ^ flag::EIGHT | flag::TWO_STOPS | flag::PARITY | flag::ODD);
        assert_eq!(other.c_iflag, 6 | serial::STOPS_INPUT | serial::SEVEN_BITS);
    }

    #[test]
    fn signals_of_a_modem() {
        assert_eq!(modem(None, flag::LOCAL), "{NO-TTY? (CD)}");
        assert_eq!(modem(Some(serial::RTS | serial::DTR), flag::HARD_FLOW), "RTS (!CTS) DTR !DSR !CD !RI");
        assert_eq!(modem(Some(serial::CARRIER | serial::CTS), flag::LOCAL), "{!RTS CTS !DTR !DSR (CD) !RI}");
    }
}
