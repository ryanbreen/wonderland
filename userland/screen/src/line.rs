//! Windows for a line of the computer, such as /dev/ttyUSB0, and the breaks that they send.
use crate::{
    model::{Context, Id, Session, Timer, Window},
    server::WINDOW,
    windows::FAILED,
};
use bu_mux::text;
use bu_sys::{
    events::Poller,
    serial::{self, flag},
    terminal::{cc, iflag, lflag, Termios, TCSANOW},
};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::PathBuf,
    sync::{
        mpsc::{self, RecvTimeoutError},
        Mutex, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

/// The ways to send a break, as `breaktype` calls them. Here, all are the same: the line is told to begin one and to end it.
const TYPES: [&str; 3] = ["TIOCSBRK", "TCSBRK", "tcsendbreak"];
/// The last of them is what a session begins with.
pub const USUAL: usize = 2;
/// A break is this long for each number that is asked for, and never longer than `LONGEST` numbers.
const UNIT: Duration = Duration::from_millis(250);
const LONGEST: u32 = 60;
/// How often a break that waits for the output before it, and the end of a line, look for what is left of that.
const TURN: Duration = Duration::from_millis(20);
/// Output of which nothing goes out for so long is thrown away at the end. Even slow lines send some of it in this time.
const STILL: Duration = Duration::from_secs(1);
/// A line that takes longer to open is worth a message.
pub const LONG: Duration = Duration::from_secs(1);

/// What the server tells the thread of a line. The end comes when it can tell nothing any more.
enum Order {
    Break(Duration),
    /// Open the line anew, and send a break then.
    Again(Duration),
}
/// What the thread tells the server.
pub enum News {
    /// The line is open, and this is for its bytes.
    Open(File),
    /// It is not, and the thread ends.
    Failed(String),
    Said(String),
}

/// The line of a window. All that can take as long as the other end likes, which is to open it, to begin a break, and to
/// close it, is done by one thread, which has it open from the first to the last.
pub struct Line {
    orders: mpsc::Sender<Order>,
    news: mpsc::Receiver<News>,
    /// Something can be read here when there is news.
    bell: UnixStream,
    device: u64,
    /// This ends when the line is closed.
    closed: mpsc::Receiver<()>,
}
/// The lines whose windows are gone, by their devices. A new window for one of them waits for it.
static CLOSING: Mutex<Vec<(u64, mpsc::Receiver<()>)>> = Mutex::new(Vec::new());

impl Line {
    /// Begin to open the line that the words of a window ask for.
    pub fn begin(words: &[String]) -> io::Result<Self> {
        let name = words.first().cloned().unwrap_or_default();
        let device = std::fs::metadata(path(&name))?.rdev();
        Self::start(name, device, Serial(words.to_vec()))
    }

    fn start(name: String, device: u64, way: impl Way) -> io::Result<Self> {
        let (bell, rings) = UnixStream::pair()?;
        bell.set_nonblocking(true)?;
        rings.set_nonblocking(true)?;
        let ((orders, hears), (says, news), (open, closed)) =
            (mpsc::channel(), mpsc::channel(), mpsc::channel::<()>());
        let before: Vec<_> = {
            let mut closing = CLOSING.lock().unwrap_or_else(PoisonError::into_inner);
            closing
                .extract_if(.., |(other, _)| *other == device)
                .collect()
        };
        let keeper = Keeper {
            way,
            name,
            orders: hears,
            news: says,
            bell: rings,
            breaks: VecDeque::new(),
            again: None,
            is_over: false,
        };
        thread::Builder::new().spawn(move || {
            for (_, line) in before {
                let _ = line.recv();
            }
            keeper.serve();
            drop(open);
        })?;
        Ok(Self {
            orders,
            news,
            bell,
            device,
            closed,
        })
    }

    pub fn bell(&self) -> BorrowedFd<'_> {
        self.bell.as_fd()
    }

    /// What the thread says next, if it says something.
    pub fn news(&mut self) -> Option<News> {
        while matches!(self.bell.read(&mut [0; 64]), Ok(64)) {}
        self.news.try_recv().ok()
    }

    /// The window is gone. What it had of the line is closed before this, and so the thread closes the last of it.
    fn end(self) {
        let Self {
            orders,
            news,
            device,
            closed,
            ..
        } = self;
        drop(news);
        let mut closing = CLOSING.lock().unwrap_or_else(PoisonError::into_inner);
        closing.retain(|(_, line)| line.try_recv() == Err(mpsc::TryRecvError::Empty));
        closing.push((device, closed));
        drop(orders);
    }
}

/// Wait at the end of the session until every line is closed, as the end of the process would.
pub fn wait() {
    let end = Instant::now() + Duration::from_secs(30);
    for (_, line) in std::mem::take(&mut *CLOSING.lock().unwrap_or_else(PoisonError::into_inner)) {
        let _ = line.recv_timeout(end.saturating_duration_since(Instant::now()));
    }
}

/// What is done with a line. The tests have one that takes nothing.
trait Way: Send + 'static {
    fn open(&self) -> io::Result<File>;
    /// How much of what was written is not sent yet.
    fn waiting(&self, line: &File) -> u32;
    fn discard(&self, line: &File);
    fn set_break(&self, line: &File, on: bool) -> io::Result<()>;
    fn close(&self, line: File);
}
struct Serial(Vec<String>);
impl Way for Serial {
    fn open(&self) -> io::Result<File> {
        open(&self.0)
    }
    // What cannot say it has nothing.
    fn waiting(&self, line: &File) -> u32 {
        serial::waiting_output(line.as_fd()).unwrap_or(0)
    }
    fn discard(&self, line: &File) {
        let _ = serial::discard_output(line.as_fd());
    }
    fn set_break(&self, line: &File, on: bool) -> io::Result<()> {
        serial::set_break(line.as_fd(), on)
    }
    fn close(&self, line: File) {
        drop(line);
    }
}

/// The thread's side of a line.
struct Keeper<W> {
    way: W,
    name: String,
    orders: mpsc::Receiver<Order>,
    news: mpsc::Sender<News>,
    bell: UnixStream,
    /// The breaks that are still to come.
    breaks: VecDeque<Duration>,
    again: Option<Duration>,
    is_over: bool,
}
impl<W: Way> Keeper<W> {
    fn serve(mut self) {
        let mut what = format!("Cannot exec '{}'", self.name);
        loop {
            // The window may be gone before it had its line.
            self.hear(Some(Duration::ZERO));
            if self.is_over {
                return;
            }
            let opened = self
                .way
                .open()
                .and_then(|line| line.try_clone().map(|copy| (line, copy)));
            let line = match opened {
                Ok((line, copy)) => {
                    self.tell(News::Open(copy));
                    line
                }
                Err(error) => {
                    return self.tell(News::Failed(format!(
                        "{what}: {}",
                        bu_diag::file_error(&error)
                    )))
                }
            };
            self.breaks.extend(self.again.take());
            self.send_breaks(&line);
            if self.again.is_none() {
                return self.finish(line);
            }
            // The line is opened at once, and it is for nobody else until it is closed.
            self.way.discard(&line);
            self.way.close(line);
            what = format!("pow_break: {}", self.name);
        }
    }

    fn tell(&mut self, news: News) {
        let _ = self.news.send(news);
        let _ = self.bell.write(b"\n");
    }

    /// Wait for the server, for so long at most. Only a break that is to come leaves the time as it is.
    fn hear(&mut self, limit: Option<Duration>) {
        let end = limit.map(|limit| Instant::now() + limit);
        loop {
            let order = match end {
                Some(end) => self
                    .orders
                    .recv_timeout(end.saturating_duration_since(Instant::now())),
                None => self
                    .orders
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            match order {
                Ok(Order::Break(time)) => {
                    self.breaks.push_back(time);
                    if limit.is_none() {
                        return;
                    }
                }
                Ok(Order::Again(time)) => {
                    self.breaks.clear();
                    self.again = Some(time);
                    return;
                }
                Err(RecvTimeoutError::Timeout) => return,
                Err(RecvTimeoutError::Disconnected) => {
                    self.is_over = true;
                    return;
                }
            }
        }
    }

    /// Send breaks until the line is to be closed. What was written before one is sent first, and nothing waits for that
    /// in the system, where the end could not come through.
    fn send_breaks(&mut self, line: &File) {
        while self.again.is_none() && !self.is_over {
            let Some(&time) = self.breaks.front() else {
                self.hear(None);
                continue;
            };
            if self.way.waiting(line) > 0 {
                self.hear(Some(TURN));
                continue;
            }
            self.breaks.pop_front();
            match self.way.set_break(line, true) {
                Ok(()) => {
                    self.hear(Some(time));
                    let _ = self.way.set_break(line, false);
                }
                // Nothing comes of a break where there is none, such as on the terminal of another window.
                Err(error) if error.raw_os_error() == Some(bu_sys::errno::ENOTTY) => {}
                Err(error) => self.tell(News::Said(format!(
                    "break: {}: {}",
                    self.name,
                    bu_diag::file_error(&error)
                ))),
            }
        }
    }

    /// Close a line. What was written goes out, as long as the line takes it.
    fn finish(self, line: File) {
        let (mut left, mut since) = (self.way.waiting(&line), Instant::now());
        while left > 0 && since.elapsed() < STILL {
            thread::sleep(TURN);
            let now = self.way.waiting(&line);
            if now < left {
                since = Instant::now();
            }
            left = now;
        }
        if left > 0 {
            self.way.discard(&line);
        }
        self.way.close(line);
    }
}

/// Whether the first word for a new window is a line: a device below /dev, or what is not there.
pub fn is_line(word: &str) -> bool {
    word.starts_with("/dev/")
        && std::fs::metadata(path(word)).map_or(true, |found| found.file_type().is_char_device())
}

fn path(word: &str) -> PathBuf {
    PathBuf::from(bu_sys::os_string(text::to_bytes(word)))
}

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
        let (on, name) = word
            .strip_prefix('-')
            .map_or((true, word), |name| (false, name));
        let mut put = |of_input: bool, bits: u32| {
            let field = if of_input {
                &mut modes.c_iflag
            } else {
                &mut modes.c_cflag
            };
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
            _ => {
                if let Some(rate) = word.parse().ok().filter(|_| on) {
                    serial::set_rate(modes, rate);
                }
            }
        }
    }
}

/// Open the line that the words of a window ask for.
fn open(words: &[String]) -> io::Result<File> {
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
    if signals.is_none() {
        words.push("NO-TTY?".to_owned());
    }
    let all = [
        (serial::RTS, "RTS", false),
        (serial::CTS, "CTS", modes & flag::HARD_FLOW != 0),
        (serial::DTR, "DTR", false),
        (serial::DSR, "DSR", false),
        (serial::CARRIER, "CD", is_local),
        (serial::RING, "RI", false),
    ];
    for (bit, name, by_system) in all {
        // A line without signals has a carrier nevertheless, if the system says so.
        let Some(is_on) = signals.map_or(by_system.then_some(true), |signals| {
            Some(signals & bit != 0)
        }) else {
            continue;
        };
        let name = if is_on {
            name.to_owned()
        } else {
            format!("!{name}")
        };
        words.push(if by_system { format!("({name})") } else { name });
    }
    let words = words.join(" ");
    if is_local {
        format!("{{{words}}}")
    } else {
        words
    }
}

impl Window {
    /// The text about the modem for `info`, if this is a line.
    pub fn modem(&self) -> Option<String> {
        let line = self.program.as_ref().filter(|_| self.is_line)?;
        let modes = bu_sys::terminal_attributes(line.as_fd()).map_or(0, |modes| modes.c_cflag);
        Some(modem(serial::signals(line.as_fd()).ok(), modes))
    }

    /// Close what the window has open: the terminal of its program, or its line.
    pub fn close(&mut self, poller: &mut Poller) {
        if let Some(program) = self.program.take() {
            let _ = poller.remove(program.as_fd());
        }
        if let Some(line) = self.line.take() {
            let _ = poller.remove(line.bell());
            line.end();
        }
    }
}

impl Session {
    /// Send a break. With `again`, the line is opened anew first.
    pub fn send_break(&mut self, id: Id, count: Option<u32>, again: bool) {
        let Some(window) = self
            .windows
            .get_mut(&id)
            .filter(|window| window.is_line && !window.is_zombie)
        else {
            return;
        };
        let Some(line) = &window.line else { return };
        let time = UNIT * count.unwrap_or(1).clamp(1, LONGEST);
        let _ = match window.program.take_if(|_| again) {
            Some(own) => {
                let _ = self.poller.remove(own.as_fd());
                drop(own);
                window.reader = Default::default();
                let sent = line.orders.send(Order::Again(time));
                self.after(LONG, Timer::Line(id));
                sent
            }
            // One that is just being opened is as good as one that is opened anew.
            None => line.orders.send(Order::Break(time)),
        };
    }

    /// Hear what the thread of a line has to say.
    pub fn hear_line(&mut self, id: Id) {
        while let Some(news) = self
            .windows
            .get_mut(&id)
            .and_then(|window| window.line.as_mut())
            .and_then(Line::news)
        {
            let Some(window) = self.windows.get_mut(&id) else {
                return;
            };
            let message = match news {
                News::Said(message) => {
                    self.tell_of(id, &message);
                    continue;
                }
                News::Failed(message) => message,
                News::Open(line) => {
                    match window
                        .typed
                        .join(&line, &mut self.poller, WINDOW | u64::from(id))
                    {
                        Ok(()) => {
                            window.program = Some(line);
                            continue;
                        }
                        Err(error) => format!("{}: {}", window.tty, bu_diag::file_error(&error)),
                    }
                }
            };
            window.close(&mut self.poller);
            self.tell_of(id, &message);
            // Such a window goes by itself, after its reason was there to read.
            self.after(
                if self.displays.is_empty() {
                    Duration::ZERO
                } else {
                    FAILED
                },
                Timer::Gone(id, 0),
            );
        }
    }

    /// Say that a line is not open yet.
    pub fn line_is_late(&mut self, id: Id) {
        let Some(window) = self
            .windows
            .get(&id)
            .filter(|window| window.line.is_some() && window.program.is_none())
        else {
            return;
        };
        let message = format!("Waiting for {}", window.tty);
        self.tell_of(id, &message);
    }

    /// Tell those who look at a window something about it, or everybody if nobody does.
    fn tell_of(&mut self, id: Id, message: &str) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        let all: Vec<_> = self
            .displays
            .values()
            .filter(|display| !display.ending && self.may_see(display.user, window))
            .map(|display| (display.id, display.layout.shows(id)))
            .collect();
        let is_shown = all.iter().any(|(_, shows)| *shows);
        for (display, _) in all.into_iter().filter(|(_, shows)| *shows || !is_shown) {
            self.tell(display, message);
        }
    }

    /// `breaktype` and `defbreaktype`, which are for all windows.
    pub fn choose_break(&mut self, context: &Context, name: &str, word: Option<&String>) {
        let done = match word {
            None => "is",
            Some(word) => match TYPES.iter().position(|own| own.eq_ignore_ascii_case(word)) {
                Some(kind) => {
                    self.settings.break_type = kind;
                    "set to"
                }
                None => {
                    return self.complain(
                        context,
                        &format!("{name}: one of tcsendbreak, TIOCSBRK, or TCSBRK expected"),
                    )
                }
            },
        };
        let kind = self.settings.break_type;
        self.say(
            context,
            &format!("breaktype {done} ({kind}) {}", TYPES[kind]),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn settled(words: &str) -> Termios {
        let mut modes = Termios {
            c_iflag: !0,
            c_oflag: 5,
            c_lflag: !0,
            ..Termios::default()
        };
        settle(&mut modes, words);
        modes
    }

    #[test]
    fn words_set_a_line() {
        let usual = settled("");
        assert_eq!((usual.c_iflag, usual.c_oflag), (iflag::IXON | 6, 0));
        assert_eq!(
            usual.c_lflag & (lflag::ISIG | lflag::ICANON | lflag::ECHO),
            0
        );
        assert_eq!((usual.c_cc[cc::VMIN], usual.c_cc[cc::VTIME]), (100, 2));
        let mut fast = usual;
        assert!(serial::set_rate(&mut fast, 115_200) && !serial::set_rate(&mut fast, 115_201));
        assert_eq!(
            settled("115200,cs8,-parenb,-cs7,nothing,,-9600,99999999999"),
            fast
        );
        assert_ne!(fast, usual);
        let other = settled("cs7,cstopb,parenb,parodd,-ixon,ixoff,istrip");
        assert_eq!(
            other.c_cflag ^ usual.c_cflag,
            flag::SEVEN ^ flag::EIGHT | flag::TWO_STOPS | flag::PARITY | flag::ODD
        );
        assert_eq!(other.c_iflag, 6 | serial::STOPS_INPUT | serial::SEVEN_BITS);
    }

    #[test]
    fn signals_of_a_modem() {
        assert_eq!(modem(None, flag::LOCAL), "{NO-TTY? (CD)}");
        assert_eq!(
            modem(Some(serial::RTS | serial::DTR), flag::HARD_FLOW),
            "RTS (!CTS) DTR !DSR !CD !RI"
        );
        assert_eq!(
            modem(Some(serial::CARRIER | serial::CTS), flag::LOCAL),
            "{!RTS CTS !DTR !DSR (CD) !RI}"
        );
    }

    /// A line in which so much waits to be sent, and of which each look takes away so much.
    struct Stand(Arc<Mutex<State>>);
    #[derive(Default)]
    struct State {
        open: bool,
        breaks: bool,
        waiting: u32,
        takes: u32,
        done: Vec<&'static str>,
    }
    impl Stand {
        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.0.lock().unwrap()
        }
    }
    impl Way for Stand {
        fn open(&self) -> io::Result<File> {
            let mut state = self.state();
            // It is for one window at a time.
            if std::mem::replace(&mut state.open, true) {
                return Err(io::ErrorKind::ResourceBusy.into());
            }
            state.done.push("open");
            File::open("/dev/null")
        }
        fn waiting(&self, _: &File) -> u32 {
            let mut state = self.state();
            state.waiting = state.waiting.saturating_sub(state.takes);
            state.waiting
        }
        fn discard(&self, _: &File) {
            let mut state = self.state();
            state.waiting = 0;
            state.done.push("discard");
        }
        fn set_break(&self, _: &File, on: bool) -> io::Result<()> {
            let mut state = self.state();
            assert!(state.waiting == 0, "this would wait without an end");
            state.breaks = on;
            state.done.push(if on { "break" } else { "no break" });
            Ok(())
        }
        fn close(&self, _: File) {
            let mut state = self.state();
            assert!(state.waiting == 0 && !state.breaks, "this would wait long");
            state.open = false;
            state.done.push("close");
        }
    }
    /// The news of a line that comes within ten seconds.
    fn next(line: &mut Line) -> News {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(news) = line.news() {
                return news;
            }
            assert!(Instant::now() < end, "nothing was said");
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn opened(state: &Arc<Mutex<State>>, device: u64) -> Line {
        let mut line = Line::start("line".to_owned(), device, Stand(state.clone())).unwrap();
        assert!(matches!(next(&mut line), News::Open(_)));
        line
    }

    fn wait_for(state: &Arc<Mutex<State>>, count: usize) {
        while state.lock().unwrap().done.len() < count {
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_line_that_takes_nothing_is_closed_and_opens_again() {
        let state = Arc::new(Mutex::new(State::default()));
        let line = opened(&state, u64::MAX);
        state.lock().unwrap().waiting = 9;
        line.orders.send(Order::Break(UNIT)).unwrap();
        line.end();
        // The next window waits for that, and one that goes before it has its line does no harm.
        Line::start("line".to_owned(), u64::MAX, Stand(state.clone()))
            .unwrap()
            .end();
        let line = opened(&state, u64::MAX);
        assert_eq!(
            state.lock().unwrap().done,
            ["open", "discard", "close", "open"]
        );
        // A break ends with its window.
        line.orders.send(Order::Break(UNIT * LONGEST)).unwrap();
        wait_for(&state, 5);
        line.end();
        drop(opened(&state, u64::MAX));
        assert_eq!(
            state.lock().unwrap().done[4..8],
            ["break", "no break", "close", "open"]
        );
    }

    #[test]
    fn a_line_that_takes_its_output_gets_all_of_it() {
        let state = Arc::new(Mutex::new(State {
            takes: 1,
            ..State::default()
        }));
        let mut line = opened(&state, u64::MAX - 1);
        // pow_break waits for nothing.
        state.lock().unwrap().waiting = 1 << 20;
        line.orders.send(Order::Again(Duration::ZERO)).unwrap();
        assert!(matches!(next(&mut line), News::Open(_)));
        wait_for(&state, 6);
        state.lock().unwrap().waiting = 5;
        line.orders.send(Order::Break(Duration::ZERO)).unwrap();
        wait_for(&state, 8);
        state.lock().unwrap().waiting = 5;
        line.end();
        drop(opened(&state, u64::MAX - 1));
        assert_eq!(
            state.lock().unwrap().done[..10],
            [
                "open", "discard", "close", "open", "break", "no break", "break", "no break",
                "close", "open"
            ]
        );
        // Somebody else has it.
        let mut line = Line::start(
            "line".to_owned(),
            u64::MAX - 2,
            Stand(Arc::new(Mutex::new(State {
                open: true,
                ..State::default()
            }))),
        )
        .unwrap();
        assert!(
            matches!(next(&mut line), News::Failed(message) if message.starts_with("Cannot exec 'line': "))
        );
    }
}
