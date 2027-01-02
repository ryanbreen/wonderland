//! more(1) on a terminal: the text goes by and stays above, as if a command wrote it,
//! and only the last row is ever written over. What stands there, and how far each
//! command goes, follows runs of util-linux more 2.41 on a pseudoterminal.
use super::{
    command::{self, Part},
    layout::printable,
    names,
    options::Options,
    plain::{Sequence, Sequences},
    secure::Feature,
};
use bu_bytes::{ByteSlice, Unit};
use bu_regex::Regex;
use bu_screen::{Decoder, Input, InputMode, Key, Terminal};
use bu_sys::{
    screen,
    signal::{sigaction, Sigaction, SIGINT, SIGQUIT, SIGTSTP},
    terminal::{Termios, TCSANOW},
};
use std::{
    collections::{HashMap, VecDeque},
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const HELP: &str = "\
A number before a command says how many lines, screens, or files it is about.
  Space, Down, Page Down  show the next screen, or that many lines
  z                       the same, and that many lines are a screen from now on
  Return                  show the next line
  d, ^D                   show half a screen, or that many lines from now on
  s                       skip a line
  f, ^F                   skip a screen
  b, ^B, Up, Page Up      go back a screen
  /PATTERN, n             find a line, and find the next one
  '                       go back to where the last search began
  =                       show the number of the last line
  :f                      show the name of the file and that number
  :n, :p                  go to the next file, or to the one before
  !COMMAND, :!COMMAND     run a command, with % for the file and ! for the last one
  v                       edit the file at this place
  ^L                      show the screen again
  .                       do the last command again
  q                       quit
";

/// A place in the text, and how many lines end before it.
#[derive(Clone, Copy, Default)]
struct Place {
    byte: u64,
    line: usize,
}

/// Why a file is left.
enum Left {
    Quit,
    Signal(i32),
    /// For this one, or the next one that opens in the same direction.
    File(usize, bool),
}

/// What comes after a command.
enum Step {
    /// This many rows.
    Show(usize),
    Prompt,
    /// Leave the last row as it is.
    Stay,
    Leave(Left),
}

struct Keys {
    tty: Terminal,
    /// The settings of the terminal while more waits for a key.
    modes: Termios,
    decoder: Decoder,
    /// What someone typed while the text was on its way.
    typed: VecDeque<Key>,
    /// Someone did not wait for the text.
    left: Option<Left>,
    /// When the last key was read, whose command more is busy with.
    since: Instant,
}
impl Keys {
    fn open() -> io::Result<Self> {
        let mut modes = bu_sys::terminal_attributes(io::stdout().as_fd())?;
        // The original reads its commands from standard error. Where that is not the
        // terminal, the settings stay, and a command goes out with Return.
        if bu_sys::isatty(io::stderr().as_fd()) {
            modes.c_lflag &= !(screen::ICANON | screen::ECHO | screen::ECHONL);
            modes.c_cc[screen::VMIN] = 1;
            modes.c_cc[screen::VTIME] = 0;
        }
        let keys = Self {
            tty: Terminal::open_input(InputMode::Prompt)?,
            modes,
            decoder: Decoder::whole(),
            typed: VecDeque::new(),
            left: None,
            since: Instant::now(),
        };
        keys.set_modes()?;
        Ok(keys)
    }
    fn set_modes(&self) -> io::Result<()> {
        if !self.tty.stopping() {
            bu_sys::set_terminal_attributes(io::stdout().as_fd(), TCSANOW, &self.modes)?;
        }
        Ok(())
    }
    fn suspend(&self) -> io::Result<()> {
        self.tty.suspend()?;
        self.set_modes()
    }
    fn read(&mut self, timeout: Duration) -> io::Result<Input> {
        let input = match self.typed.pop_front() {
            Some(key) => Ok(Input::Key(key)),
            None => self.decoder.read(&mut self.tty, timeout),
        };
        self.since = Instant::now();
        input
    }
    /// Look at the keys while the text is on its way. The ones that quit do not wait
    /// for it, whatever was typed before them, and the others are for later.
    fn hurry(&mut self) -> io::Result<()> {
        while self.left.is_none() {
            match self.decoder.read(&mut self.tty, Duration::ZERO)? {
                Input::Key(Key::Byte(b'q' | b'Q')) => self.left = Some(Left::Quit),
                Input::Key(key) => self.typed.push_back(key),
                Input::Eof => self.left = Some(Left::Quit),
                Input::Signal(signal) => self.left = Some(Left::Signal(signal)),
                Input::Suspend => self.suspend()?,
                Input::Resize => (),
                Input::Timeout => break,
            }
        }
        Ok(())
    }
}

/// Lines from one remembered place to the next.
const STEP: usize = 1000;
/// How far to look for the end of a sequence of the terminal.
const SEQUENCE: usize = 4096;
/// How long to wait for a pipe before looking at the keys, and the other way around.
/// A command that takes longer, such as a search in a text without an end, keeps
/// someone waiting too.
const WAIT: Duration = Duration::from_millis(50);

struct Text {
    file: File,
    /// Of a file, in which it is possible to go back.
    size: Option<u64>,
    buffer: Vec<u8>,
    at: usize,
    end: bool,
    here: Place,
    /// Where each STEPth line begins, as far as they are known.
    starts: Vec<u64>,
    /// Whether the row before ended inside a line, and whether it was an empty line.
    inside: bool,
    blank: bool,
    /// This line has a form feed.
    pause: bool,
}

struct Row {
    shown: Vec<u8>,
    columns: usize,
    /// It is the last one of its line.
    whole: bool,
}

impl Text {
    fn new(file: File, stream: bool) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            size: (meta.is_file() && !stream).then_some(meta.len()),
            file,
            buffer: Vec::new(),
            at: 0,
            end: false,
            here: Place::default(),
            starts: vec![0],
            inside: false,
            blank: false,
            pause: false,
        })
    }

    /// Read more, unless the text ends or someone has enough of waiting for it.
    fn fill(&mut self, keys: &mut Keys) -> io::Result<()> {
        loop {
            let ready = self.size.is_some() || self.ready(Duration::ZERO)?;
            if !ready || keys.since.elapsed() > WAIT {
                keys.hurry()?;
            }
            if keys.left.is_some() {
                self.end = true;
                return Ok(());
            }
            if ready || self.ready(WAIT)? {
                break;
            }
        }
        if let Some(signal) = keys.tty.take_signal() {
            keys.left = Some(Left::Signal(signal));
            self.end = true;
            return Ok(());
        }
        self.load()
    }
    /// Whether a pipe has something, or has ended.
    fn ready(&self, wait: Duration) -> io::Result<bool> {
        match screen::poll_input(Some(self.file.as_fd()), wait) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(false),
            ready => ready,
        }
    }
    fn load(&mut self) -> io::Result<()> {
        self.buffer.drain(..self.at);
        self.at = 0;
        let old = self.buffer.len();
        self.buffer.resize(old + (64 << 10), 0);
        let count = loop {
            match self.file.read(&mut self.buffer[old..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                count => break count,
            }
        };
        self.buffer.truncate(old + *count.as_ref().unwrap_or(&0));
        self.end = count? == 0;
        Ok(())
    }

    /// What comes next: up to `count` bytes, or fewer where the line or the text ends.
    fn tail(&mut self, keys: &mut Keys, count: usize) -> io::Result<&[u8]> {
        loop {
            let tail = &self.buffer[self.at..];
            if tail.len() >= count || self.end || tail.contains(&b'\n') {
                break;
            }
            self.fill(keys)?;
        }
        let tail = &self.buffer[self.at..];
        Ok(&tail[..count.min(tail.len())])
    }

    /// Whether nobody knows if a pipe goes on.
    fn is_open(&self) -> bool {
        self.size.is_none() && self.at == self.buffer.len() && !self.end
    }
    /// Whether nothing follows. A pipe that has nothing now is not over yet.
    fn is_over(&mut self, wait: Duration) -> io::Result<bool> {
        let unread = self.at < self.buffer.len();
        if !unread && !self.end && (self.size.is_some() || self.ready(wait)?) {
            self.load()?
        }
        Ok(self.at == self.buffer.len() && self.end)
    }

    fn take(&mut self, count: usize) {
        self.at += count;
        self.here.byte += count as u64;
    }
    fn line_ends(&mut self) {
        self.take(1);
        self.here.line += 1;
        if self.here.line == self.starts.len() * STEP {
            self.starts.push(self.here.byte)
        }
        self.inside = false;
    }

    /// The rest of this line, without its end.
    fn line(&mut self, keys: &mut Keys) -> io::Result<Option<Vec<u8>>> {
        let mut line = Vec::new();
        loop {
            let tail = &self.buffer[self.at..];
            if let Some(count) = tail.iter().position(|&b| b == b'\n') {
                line.extend_from_slice(&tail[..count]);
                self.take(count);
                self.line_ends();
                return Ok(Some(line));
            }
            line.extend_from_slice(tail);
            self.take(tail.len());
            if self.end {
                return Ok((!line.is_empty()).then_some(line));
            }
            self.fill(keys)?;
        }
    }
    fn skip(&mut self, lines: usize, keys: &mut Keys) -> io::Result<()> {
        for _ in 0..lines {
            if self.line(keys)?.is_none() {
                break;
            }
        }
        Ok(())
    }

    /// Go to a place, which in a pipe is one before this that the buffer still has.
    fn go(&mut self, place: Place) -> io::Result<()> {
        if self.size.is_some() {
            self.file.seek(io::SeekFrom::Start(place.byte))?;
            self.buffer.clear();
            self.at = 0;
            self.end = false;
        } else {
            self.at -= (self.here.byte - place.byte) as usize;
        }
        self.here = place;
        self.inside = false;
        self.blank = false;
        Ok(())
    }
    fn go_to_line(&mut self, line: usize, keys: &mut Keys) -> io::Result<()> {
        let known = (line / STEP).min(self.starts.len() - 1);
        self.go(Place {
            byte: self.starts[known],
            line: known * STEP,
        })?;
        self.skip(line - known * STEP, keys)
    }

    /// The next row of the screen, which holds what fits into `width` columns.
    fn row(&mut self, width: usize, opt: &Options, keys: &mut Keys) -> io::Result<Option<Row>> {
        while opt.squeeze && self.blank && self.tail(keys, 1)? == b"\n" {
            self.line_ends()
        }
        let mut row = Row {
            shown: Vec::new(),
            columns: 0,
            whole: true,
        };
        if !std::mem::replace(&mut self.inside, true) {
            self.pause = false;
        }
        let mut empty = true;
        loop {
            let Some(&first) = self.tail(keys, 1)?.first() else {
                let some = !row.shown.is_empty();
                self.here.line += usize::from(some);
                self.inside = false;
                return Ok(some.then_some(row));
            };
            if first == b'\n' {
                self.blank = empty;
                self.line_ends();
                return Ok(Some(row));
            }
            empty = false;
            let room = width.saturating_sub(row.columns);
            let caret = |b: u8| (vec![b'^', b ^ 0x40], 2, 1);
            let (shown, columns, count) = match first {
                b' '..=b'~' => (vec![first], 1, 1),
                b'\t' => match 8 - row.columns % 8 {
                    columns if columns <= room => (vec![first], columns, 1),
                    _ => (Vec::new(), room, 1),
                },
                // Characters over others, such as those of a manual page, stay as they are.
                8 => {
                    if row.columns > 0 {
                        row.shown.push(first);
                        row.columns -= 1
                    }
                    (Vec::new(), 0, 1)
                }
                b'\r' if self.tail(keys, 2)?.ends_with(b"\n") => (Vec::new(), 0, 1),
                0x0c => {
                    self.pause = !opt.no_pause;
                    caret(first)
                }
                // Colors go to the terminal, and nothing else that it would act on.
                27 => match Sequences::default().at(self.tail(keys, SEQUENCE)?) {
                    Sequence::Sent(count) => (self.tail(keys, count)?.to_vec(), 0, count),
                    Sequence::LeftOut(_) => caret(first),
                },
                0..=31 | 127 => caret(first),
                _ => {
                    let tail = self.tail(keys, 4)?;
                    match tail.units().next() {
                        Some(Unit::Scalar(c)) if c.is_control() => {
                            (format!("<{:X}>", c as u32).into_bytes(), 4, c.len_utf8())
                        }
                        Some(Unit::Scalar(c)) => {
                            let columns = bu_locale::wcwidth(c).max(0) as usize;
                            (tail[..c.len_utf8()].to_vec(), columns, c.len_utf8())
                        }
                        _ => (vec![first], 1, 1),
                    }
                }
            };
            if columns > room && row.columns > 0 {
                row.whole = false;
                return Ok(Some(row));
            }
            row.shown.extend(shown);
            row.columns += columns;
            self.take(count);
        }
    }
}

struct More<'a> {
    opt: &'a Options,
    keys: Keys,
    /// The terminal knows the sequences of ECMA-48.
    ansi: bool,
    /// Lines of a screen, and of d, when someone chose them.
    page: Option<usize>,
    half: Option<usize>,
    /// The next lines were asked for with a number.
    counted: bool,
    /// Columns that are written in the last row.
    written: usize,
    /// What the next prompt says.
    message: Option<&'static str>,
    pattern: Option<Regex>,
    command: Vec<u8>,
    /// The files that a command left and that cannot be read again, such as a pipe,
    /// each with what was read of it already.
    kept: HashMap<usize, Text>,
    /// For `.`: a command, with whether a colon was before it, and its number.
    last: Option<(Key, bool, Option<usize>)>,
}

/// Show the files, and return the exit status.
pub(crate) fn run(opt: &Options) -> io::Result<u8> {
    let term = std::env::var("TERM").ok();
    let mut more = More {
        opt,
        keys: Keys::open()?,
        ansi: term
            .and_then(|term| bu_screen::entry(&term))
            .is_some_and(|entry| !entry.is_dumb()),
        page: opt.lines,
        half: None,
        counted: false,
        written: 0,
        message: None,
        pattern: None,
        command: Vec::new(),
        kept: HashMap::new(),
        last: None,
    };
    let mut first = true;
    let mut next = (0, false);
    let signal = loop {
        let Some((index, mut text)) = more.open(next.0, next.1)? else {
            break match more.keys.left {
                Some(Left::Signal(signal)) if signal != SIGINT => Some(signal),
                _ => None,
            };
        };
        match more.pages(index, &mut text, std::mem::take(&mut first))? {
            Left::File(other, back) => {
                if text.size.is_none() {
                    more.kept.insert(more.operand(index), text);
                }
                next = (other, back)
            }
            Left::Quit | Left::Signal(SIGINT) => break None,
            Left::Signal(signal) => break Some(signal),
        }
    };
    more.wipe()?;
    bu_sys::stdout().flush()?;
    drop(more);
    Ok(match signal {
        Some(signal) => {
            bu_sys::process::kill(std::process::id() as i32, signal)?;
            signal as u8
        }
        None => 0,
    })
}

impl More<'_> {
    /// The number of a file. There is only one standard input.
    fn operand(&self, index: usize) -> usize {
        let files = &self.opt.files;
        let input = files.iter().position(|name| name == "-");
        input.filter(|_| files[index] == "-").unwrap_or(index)
    }

    /// Open a file. A FIFO waits for someone who writes, and meanwhile the keys count.
    fn open_file(&mut self, name: &OsStr) -> io::Result<File> {
        if fs::metadata(name).map_or(true, |meta| meta.is_file() || meta.is_dir()) {
            return File::open(name);
        }
        let (sender, receiver) = mpsc::channel();
        let path = name.to_owned();
        thread::Builder::new().spawn(move || sender.send(File::open(path)))?;
        loop {
            match receiver.recv_timeout(WAIT) {
                Ok(file) => return file,
                Err(mpsc::RecvTimeoutError::Timeout) => self.keys.hurry()?,
                Err(e) => return Err(io::Error::other(e)),
            }
            if self.keys.left.is_some() {
                return Err(io::ErrorKind::Interrupted.into());
            }
        }
    }

    /// The first file from this one on that opens. Say what is wrong with the others.
    fn open(&mut self, mut index: usize, mut back: bool) -> io::Result<Option<(usize, Text)>> {
        while let Some(name) = self.opt.files.get(index) {
            if let Some(text) = self.kept.remove(&self.operand(index)) {
                return Ok(Some((index, text)));
            }
            let file = if name == "-" {
                io::stdin().as_fd().try_clone_to_owned().map(File::from)
            } else {
                self.open_file(name)
            };
            if self.keys.left.is_some() {
                return Ok(None);
            }
            let mut trouble = "Not a text file";
            match file.and_then(|file| Ok((file.metadata()?, file))) {
                Ok((meta, _)) if meta.is_dir() => trouble = "directory",
                Ok((_, file)) => {
                    let mut text = Text::new(file, name == "-")?;
                    if text.size.is_none() || !is_program(text.tail(&mut self.keys, 4)?) {
                        return Ok(Some((index, text)));
                    }
                }
                Err(e) => {
                    self.wipe()?;
                    super::report_open(super::Mode::More, true, name, &e)?;
                    trouble = "";
                }
            }
            if !trouble.is_empty() {
                self.wipe()?;
                let mut out = bu_sys::stdout();
                let stars = if trouble == "directory" {
                    "***"
                } else {
                    "********"
                };
                write!(out, "\n{stars} ")?;
                out.write_all(&printable(name.as_bytes()))?;
                writeln!(out, ": {trouble} {stars}\n")?;
            }
            back &= index > 0;
            index = if back { index - 1 } else { index + 1 };
        }
        Ok(None)
    }

    /// Show one file until it ends or a command leaves it.
    fn pages(&mut self, index: usize, text: &mut Text, first: bool) -> io::Result<Left> {
        let opt = self.opt;
        // Nothing of it is on the terminal yet, and its name goes first.
        let mut fresh = true;
        // Where the text on the screen begins, and where the last search did.
        let mut drawn = Place::default();
        let mut origin = Place::default();
        let mut step = Step::Prompt;
        if first && index == 0 {
            text.skip(opt.start, &mut self.keys)?;
            step = Step::Show(self.page());
            if let Some(pattern) = opt.pattern.as_ref().filter(|pattern| !pattern.is_empty()) {
                self.pattern = compile(pattern).ok();
                match self.find(text, 1, fresh)? {
                    Step::Prompt => {
                        self.message = None;
                        say("Pattern not found\n")?;
                    }
                    _ => (),
                }
            }
        }
        loop {
            if let Some(left) = self.keys.left.take() {
                return Ok(left);
            }
            match step {
                Step::Show(rows) => {
                    drawn = text.here;
                    self.show(index, text, &mut fresh, rows)?;
                    let over = self.keys.left.is_none() && text.is_over(WAIT)?;
                    if let Some(left) = self.keys.left.take() {
                        return Ok(left);
                    }
                    let last = index + 1 == opt.files.len();
                    if over && (!last || opt.quit) {
                        return Ok(Left::File(index + 1, false));
                    }
                    self.prompt(index, text, fresh, over)?;
                }
                Step::Prompt => {
                    let over = text.at == text.buffer.len() && text.end;
                    self.prompt(index, text, fresh, over)?
                }
                Step::Stay => (),
                Step::Leave(left) => return Ok(left),
            }
            step = self.command(index, text, &mut fresh, drawn, &mut origin)?;
        }
    }

    /// How many of these rows a screen has room for, which first shows the name of a
    /// file that is `fresh`.
    fn room(&self, fresh: bool, rows: usize) -> usize {
        // Measured: the name comes on top of the lines that -n asks for, as far as there is room.
        let screen = self.keys.tty.size().0.saturating_sub(4).max(1);
        match fresh && self.opt.files.len() > 1 {
            true => rows.min(screen),
            false => rows,
        }
    }

    fn page(&self) -> usize {
        self.page
            .unwrap_or_else(|| self.keys.tty.size().0.saturating_sub(1))
            .max(1)
    }

    /// Clear the last row, and what is over it when its text was too long.
    fn wipe(&mut self) -> io::Result<()> {
        let written = std::mem::take(&mut self.written);
        if written == 0 {
            return Ok(());
        }
        let mut out = bu_sys::stdout();
        if self.ansi {
            let up = (written - 1) / self.keys.tty.size().1.max(1);
            if up > 0 {
                write!(out, "\x1b[{up}A")?;
            }
            out.write_all(b"\r\x1b[J")
        } else {
            write!(out, "\r{:written$}\r", "")
        }
    }
    /// Write in the last row, which is clear.
    fn write(&mut self, text: &[u8]) -> io::Result<()> {
        self.written = bu_screen::columns(text);
        let mut out = bu_sys::stdout();
        out.write_all(text)?;
        out.flush()
    }
    fn stand_out(&mut self, text: &[u8]) -> io::Result<()> {
        self.wipe()?;
        let columns = bu_screen::columns(text);
        if self.ansi {
            self.write(&[b"\x1b[7m", text, b"\x1b[m"].concat())?;
        } else {
            self.write(text)?;
        }
        self.written = columns;
        Ok(())
    }

    fn prompt(&mut self, index: usize, text: &Text, fresh: bool, over: bool) -> io::Result<()> {
        if let Some(message) = self.message.take() {
            return self.stand_out(message.as_bytes());
        }
        let mut label = b"--More--".to_vec();
        if over && !(fresh && self.opt.files.len() > 1) {
            label = b"(END)".to_vec();
        } else if fresh {
            label.extend(b"(Next file: ");
            label.extend(printable(self.opt.files[index].as_bytes()));
            label.push(b')');
        } else if let Some(size) = text.size.filter(|&size| size > 0) {
            // A file that grows is never past its end.
            let percent = (u128::from(text.here.byte) * 100 / u128::from(size)).min(100);
            write!(label, "({percent}%)")?;
        }
        if self.opt.hint {
            label.extend(b"[Press space to continue, 'q' to quit.]");
        }
        self.stand_out(&label)
    }

    /// Say that a key does nothing here.
    fn refuse(&mut self) -> io::Result<Step> {
        if self.opt.hint {
            self.stand_out(b"[Press 'h' for instructions.]")?;
        } else {
            let mut out = bu_sys::stdout();
            out.write_all(b"\x07")?;
            out.flush()?;
        }
        Ok(Step::Stay)
    }

    /// Show rows, or lines with -f, up to a form feed.
    fn show(
        &mut self,
        index: usize,
        text: &mut Text,
        fresh: &mut bool,
        mut rows: usize,
    ) -> io::Result<()> {
        let opt = self.opt;
        let page = self.page();
        let width = self.keys.tty.size().1.max(2);
        self.wipe()?;
        let room = self.room(*fresh, rows);
        let mut out = bu_sys::stdout();
        // Measured: -p clears for a number of lines too.
        let whole = (rows >= page || opt.clear && std::mem::take(&mut self.counted)) && self.ansi;
        if whole && opt.clear {
            out.write_all(b"\x1b[H\x1b[2J")?;
        } else if whole && opt.over {
            out.write_all(b"\x1b[H")?;
        }
        let over = opt.over && self.ansi;
        let mut line = |text: &[u8], columns: usize| {
            out.write_all(text)?;
            // After a full row, that would erase its last column.
            if over && columns < width {
                out.write_all(b"\x1b[K")?;
            }
            out.write_all(b"\n")
        };
        if std::mem::take(fresh) && opt.files.len() > 1 {
            let name = printable(opt.files[index].as_bytes());
            line(b"::::::::::::::", 14)?;
            line(&name, bu_screen::columns(&name))?;
            line(b"::::::::::::::", 14)?;
            rows = room;
        }
        let mut pause = false;
        while rows > 0 && !pause {
            let Some(row) = text.row(width, opt, &mut self.keys)? else {
                break;
            };
            line(&row.shown, row.columns)?;
            rows -= usize::from(row.whole || !opt.logical);
            pause = row.whole && text.pause;
        }
        if whole && opt.over {
            out.write_all(b"\x1b[J")?;
        }
        out.flush()
    }

    /// Wait for a key, or for the end of a pipe that has nothing more for now.
    fn wait(&mut self, text: &mut Text) -> io::Result<Option<Input>> {
        while text.is_open() {
            match self.keys.read(WAIT)? {
                Input::Timeout => (),
                input => return Ok(Some(input)),
            }
            if text.is_over(Duration::ZERO)? {
                return Ok(None);
            }
        }
        self.keys.read(Duration::MAX).map(Some)
    }

    /// Wait for a command, and do what it says.
    fn command(
        &mut self,
        index: usize,
        text: &mut Text,
        fresh: &mut bool,
        drawn: Place,
        origin: &mut Place,
    ) -> io::Result<Step> {
        let mut number: Option<usize> = None;
        let mut colon = false;
        let mut key = loop {
            let Some(input) = self.wait(text)? else {
                let last = index + 1 == self.opt.files.len();
                return Ok(match !last || self.opt.quit {
                    true => Step::Leave(Left::File(index + 1, false)),
                    false => Step::Prompt,
                });
            };
            match input {
                Input::Key(Key::Byte(b @ b'0'..=b'9')) if !colon => {
                    let digit = usize::from(b - b'0');
                    let n = number.unwrap_or(0).saturating_mul(10).saturating_add(digit);
                    number = Some(n)
                }
                Input::Key(Key::Byte(b':')) if !colon => colon = true,
                Input::Key(key) => break key,
                Input::Signal(SIGQUIT) => {
                    let mut out = bu_sys::stdout();
                    let said = "[Use q or Q to quit]";
                    out.write_all(said.as_bytes())?;
                    out.flush()?;
                    self.written += said.len();
                }
                Input::Signal(signal) => return Ok(Step::Leave(Left::Signal(signal))),
                Input::Eof => return Ok(Step::Leave(Left::Quit)),
                Input::Suspend => {
                    self.wipe()?;
                    bu_sys::stdout().flush()?;
                    self.keys.suspend()?;
                    return Ok(Step::Prompt);
                }
                Input::Resize | Input::Timeout => (),
            }
        };
        let file = text.size.is_some();
        // Zero stands for no number.
        let mut number = number.filter(|&n| n > 0);
        if key == Key::Byte(b'.') && !colon {
            let Some(last) = self.last.clone() else {
                return self.refuse();
            };
            (key, colon) = (last.0, last.1);
            // Measured: a number here does not count.
            number = last.2;
            if key == Key::Byte(b'!') && !self.command.is_empty() {
                self.wipe()?;
                self.write(&printable(&[b"!", self.command.as_slice()].concat()))?;
                return self.shell(index, file);
            }
        }
        self.last = Some((key.clone(), colon, number));
        let one = number.unwrap_or(1);
        let page = self.page();
        if colon {
            return match key {
                Key::Byte(b'f') => {
                    self.wipe()?;
                    let name = printable(self.opt.files[index].as_bytes());
                    let name = [b"\"", name.as_slice(), b"\""].concat();
                    let mut said = if file { name } else { b"[Not a file]".to_vec() };
                    write!(said, " line {}", text.here.line)?;
                    self.write(&said)?;
                    Ok(Step::Stay)
                }
                Key::Byte(b'n') => self.other(index, one, false),
                // The text of a pipe does not come again.
                Key::Byte(b'p') if index == 0 && !file => self.refuse(),
                Key::Byte(b'p') => self.other(index, one, true),
                Key::Byte(b'!') => self.ask(index, file),
                Key::Byte(b'q' | b'Q') => Ok(Step::Leave(Left::Quit)),
                _ => Ok(Step::Stay),
            };
        }
        Ok(match key {
            Key::Byte(b' ') | Key::Down | Key::PageDown => Step::Show(number.unwrap_or(page)),
            Key::Byte(b'z') => {
                self.page = number.or(self.page);
                Step::Show(self.page())
            }
            Key::Enter => {
                self.counted = number.is_some();
                // Measured: a number here is the size of a screen from now on, too.
                self.page = number.or(self.page);
                Step::Show(one)
            }
            Key::Byte(b'd' | 4) => {
                self.half = number.or(self.half);
                let half = (self.keys.tty.size().0 / 2).saturating_sub(1);
                Step::Show(self.half.unwrap_or(half).max(1))
            }
            Key::Byte(b'q' | b'Q') => Step::Leave(Left::Quit),
            Key::Byte(key @ (b's' | b'f' | 6)) => {
                let lines = if key == b's' {
                    one
                } else {
                    one.saturating_mul(page)
                };
                self.wipe()?;
                say(&format!("\n...skipping {lines} line{}\n", ending(lines)))?;
                text.skip(lines, &mut self.keys)?;
                Step::Show(page)
            }
            Key::Byte(b'b' | 2) | Key::Up | Key::PageUp if file => {
                self.wipe()?;
                say(&format!("...back {one} page{}\n", ending(one)))?;
                // One line more than the pages have, as the original does.
                let lines = one.saturating_add(1).saturating_mul(page).saturating_add(1);
                let line = text.here.line.saturating_sub(lines);
                text.go_to_line(line, &mut self.keys)?;
                Step::Show(page)
            }
            Key::Byte(b'\'') if file => {
                self.wipe()?;
                say("\n***Back***\n\n")?;
                text.go(*origin)?;
                Step::Show(page)
            }
            Key::Byte(12) if file => {
                self.wipe()?;
                if self.ansi {
                    say("\x1b[H\x1b[2J")?;
                }
                *fresh = false;
                text.go(drawn)?;
                Step::Show(page)
            }
            Key::Byte(b'v') if file && !self.opt.closed.has(Feature::Edit) => {
                self.edit(index, text.here.line, page)?
            }
            Key::Byte(b'b' | 2 | b'\'' | 12 | b'v') | Key::Up | Key::PageUp => self.refuse()?,
            Key::Byte(b'=') => {
                self.wipe()?;
                self.write(text.here.line.to_string().as_bytes())?;
                Step::Stay
            }
            Key::Byte(b'/') => {
                let Some(typed) = self.typed(b'/')? else {
                    return Ok(Step::Prompt);
                };
                if !typed.is_empty() {
                    match compile(&typed) {
                        Ok(pattern) => self.pattern = Some(pattern),
                        Err(_) => {
                            self.message = Some("Invalid regular expression");
                            return Ok(Step::Prompt);
                        }
                    }
                }
                self.search(text, one, *fresh, origin)?
            }
            Key::Byte(b'n') => {
                self.wipe()?;
                self.write(b"/")?;
                self.search(text, one, *fresh, origin)?
            }
            Key::Byte(b'!') => self.ask(index, file)?,
            Key::Byte(b'h' | b'?') => {
                self.wipe()?;
                if self.opt.clear && self.ansi {
                    say("\x1b[H\x1b[2J")?;
                }
                say(HELP)?;
                Step::Prompt
            }
            _ => Step::Stay,
        })
    }

    /// Go some files on or back.
    fn other(&mut self, index: usize, count: usize, back: bool) -> io::Result<Step> {
        let last = self.opt.files.len() - 1;
        if !back && index == last {
            return Ok(Step::Leave(Left::Quit));
        }
        let to = if back {
            index.saturating_sub(count)
        } else {
            index.saturating_add(count).min(last)
        };
        self.wipe()?;
        let mut out = bu_sys::stdout();
        let back_to = if back { "back " } else { "" };
        write!(out, "\n...Skipping\n...Skipping {back_to}to file ")?;
        out.write_all(&printable(self.opt.files[to].as_bytes()))?;
        out.write_all(b"\n\n")?;
        Ok(Step::Leave(Left::File(to, back)))
    }

    fn search(
        &mut self,
        text: &mut Text,
        count: usize,
        fresh: bool,
        origin: &mut Place,
    ) -> io::Result<Step> {
        if self.pattern.is_none() {
            self.message = Some("No previous regular expression");
            return Ok(Step::Prompt);
        }
        *origin = text.here;
        self.find(text, count, fresh)
    }

    /// Where a screen of `rows` begins that shows the byte `target`: at the first of
    /// these places from which it gets there, or else at the row with that byte.
    fn reach(
        &mut self,
        text: &mut Text,
        places: [Place; 3],
        target: u64,
        rows: usize,
    ) -> io::Result<Place> {
        let width = self.keys.tty.size().1.max(2);
        let mut begin = places[2];
        for (index, place) in places.into_iter().enumerate() {
            text.go(place)?;
            let mut left = rows;
            while left > 0 || index == 2 {
                begin = text.here;
                let Some(row) = text.row(width, self.opt, &mut self.keys)? else {
                    break;
                };
                if text.here.byte > target {
                    return Ok(if left > 0 { place } else { begin });
                }
                left = left.saturating_sub(usize::from(row.whole || !self.opt.logical));
                if row.whole && text.pause {
                    left = 0
                }
            }
        }
        Ok(begin)
    }

    /// Go to the line of a match, with two lines before it if there is room, or to the
    /// row where the match begins. Without a match the text stays where it is.
    fn find(&mut self, text: &mut Text, count: usize, fresh: bool) -> io::Result<Step> {
        let start = text.here;
        let mut before = [start; 3];
        let mut lines = 0usize;
        let mut left = count;
        while let Some(pattern) = &self.pattern {
            let place = text.here;
            before = [before[1], before[2], place];
            let Some(mut line) = text.line(&mut self.keys)? else {
                break;
            };
            lines += 1;
            if !pattern.is_match_bytes(&line).map_err(io::Error::other)? {
                continue;
            }
            left -= 1;
            if left > 0 {
                continue;
            }
            let found = pattern.find_bytes(&line).map_err(io::Error::other)?;
            let byte = found.map_or(0, |found| found.start);
            // An empty match can be behind the last byte.
            let target = place.byte + byte.min(line.len().saturating_sub(1)) as u64;
            let (mut rows, mut most) = (self.page(), 1);
            if text.size.is_some() {
                (rows, most) = ((rows - 1).max(1), 3);
            } else {
                // The lines of a pipe come only once, so put this one back.
                if text.here.byte - place.byte > line.len() as u64 {
                    line.push(b'\n')
                }
                let count = line.len();
                text.buffer.splice(..text.at, line);
                text.at = count;
                before = [place; 3];
            }
            let from = self.reach(text, before, target, self.room(fresh, rows))?;
            if lines > most || from.byte > place.byte {
                say("\n...skipping\n")?;
                self.written = 0;
            }
            text.go(from)?;
            return Ok(Step::Show(rows));
        }
        if self.keys.left.is_some() {
            return Ok(Step::Stay);
        }
        if text.size.is_some() {
            text.go(start)?;
            self.message = Some("Pattern not found");
            return Ok(Step::Prompt);
        }
        say("\nPattern not found\n")?;
        self.written = 0;
        Ok(Step::Show(1))
    }

    /// A line that someone types behind `mark`, or nothing if they let it be.
    fn typed(&mut self, mark: u8) -> io::Result<Option<Vec<u8>>> {
        let mut line = Vec::new();
        loop {
            // The rest of a character is on its way.
            let part = std::str::from_utf8(&line).is_err_and(|e| e.error_len().is_none());
            if !part {
                self.wipe()?;
                self.write(&[&[mark], printable(&line).as_slice()].concat())?;
            }
            match self.keys.read(Duration::MAX)? {
                Input::Key(Key::Enter) => return Ok(Some(line)),
                Input::Key(Key::Backspace) => {
                    let Some(last) = line.units().last().map(|unit| unit.width()) else {
                        return Ok(None);
                    };
                    line.truncate(line.len() - last)
                }
                Input::Key(Key::Byte(21)) => line.clear(),
                Input::Key(Key::Byte(b)) => line.push(b),
                Input::Key(Key::Paste(text)) => line.extend(text),
                Input::Key(Key::Escape) | Input::Signal(SIGINT) | Input::Eof => return Ok(None),
                Input::Signal(signal) => {
                    bu_sys::process::kill(std::process::id() as i32, signal)?;
                    return Ok(None);
                }
                Input::Suspend => self.keys.suspend()?,
                Input::Key(_) | Input::Resize | Input::Timeout => (),
            }
        }
    }

    /// Ask for a command of the shell, and run it.
    fn ask(&mut self, index: usize, file: bool) -> io::Result<Step> {
        if self.opt.closed.has(Feature::Shell) {
            return self.refuse();
        }
        let Some(typed) = self.typed(b'!')? else {
            return Ok(Step::Prompt);
        };
        self.command = with_last(&typed, &self.command);
        self.shell(index, file)
    }
    fn shell(&mut self, index: usize, file: bool) -> io::Result<Step> {
        let name = file.then_some(self.opt.files[index].as_os_str());
        let made = command::Command::new(&with_name(&self.command, name));
        let shell = self.opt.env("SHELL").filter(|shell| !shell.is_empty());
        let mut child = Command::new(shell.unwrap_or_else(|| "/bin/sh".into()));
        child.arg("-c").arg(OsStr::from_bytes(&made.line));
        child.envs(made.variables);
        self.run(child)
    }

    /// Edit the file near the middle of what is on the screen.
    fn edit(&mut self, index: usize, line: usize, page: usize) -> io::Result<Step> {
        let given = |name| self.opt.env(name).filter(|editor| !editor.is_empty());
        let editor = given("VISUAL").or_else(|| given("EDITOR"));
        let mut run = editor.unwrap_or_else(|| "vi".into());
        let line = if line > page {
            line - page.div_ceil(2)
        } else {
            1
        };
        run.push(format!(" +{line} "));
        let name = names::argument(self.opt.files[index].as_bytes());
        self.wipe()?;
        self.write(&printable(&[run.as_bytes(), &name].concat()))?;
        run.push("\"$1\"");
        let mut child = Command::new("/bin/sh");
        child
            .arg("-c")
            .arg(run)
            .arg("more")
            .arg(OsStr::from_bytes(&name));
        self.run(child)
    }

    /// Give the terminal to a command, under the line that says which.
    fn run(&mut self, mut child: Command) -> io::Result<Step> {
        say("\n")?;
        self.written = 0;
        if !bu_sys::isatty(io::stdin().as_fd()) {
            // The text comes from standard input, so the command reads the terminal.
            child.stdin(Stdio::from(File::open("/dev/tty")?));
        }
        self.keys.tty.restore()?;
        // ^Z stops both.
        let mut ours = Sigaction::default();
        sigaction(SIGTSTP, Some(&Sigaction::default_action()), Some(&mut ours))?;
        let done = child.status();
        sigaction(SIGTSTP, Some(&ours), None)?;
        // An interrupt was for the command. Any other signal still is for more.
        let signal = self.keys.tty.take_signal();
        self.keys.set_modes()?;
        if let Err(e) = done {
            let name = child.get_program().as_bytes();
            let mut err = bu_sys::messages().lock();
            err.write_all(&printable(name))?;
            writeln!(err, ": {}", bu_diag::file_error(&e))?;
        }
        if let Some(signal) = signal.filter(|signal| !matches!(*signal, SIGINT | SIGQUIT)) {
            return Ok(Step::Leave(Left::Signal(signal)));
        }
        say("------------------------\n")?;
        Ok(Step::Prompt)
    }
}

fn ending(count: usize) -> &'static str {
    if count == 1 {
        ""
    } else {
        "s"
    }
}

/// Whether a file begins as a program does: ELF, and Mach-O of 64 bits.
fn is_program(start: &[u8]) -> bool {
    matches!(start, b"\x7fELF" | b"\xcf\xfa\xed\xfe")
}

/// A typed command, with the last one in the place of each `!` without a backslash.
fn with_last(typed: &[u8], last: &[u8]) -> Vec<u8> {
    let mut line = Vec::new();
    let mut escaped = false;
    for &c in typed {
        if c == b'!' && !escaped && !last.is_empty() {
            line.extend(last)
        } else {
            line.push(c)
        }
        escaped = c == b'\\' && !escaped;
    }
    line
}
/// The same with the file in the place of each `%`, and without those backslashes.
fn with_name(line: &[u8], file: Option<&OsStr>) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut plain = Vec::new();
    let mut rest = line;
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        match (c, tail.first(), file) {
            (b'\\', Some(&next @ (b'%' | b'!')), _) => {
                plain.push(next);
                rest = &tail[1..];
            }
            (b'%', _, Some(file)) => {
                parts.push(Part::Text(std::mem::take(&mut plain)));
                parts.push(Part::Name(file.as_bytes().to_vec(), false));
            }
            _ => plain.push(c),
        }
    }
    parts.push(Part::Text(plain));
    parts
}

/// Write to the terminal what no prompt will cover.
fn say(text: &str) -> io::Result<()> {
    bu_sys::stdout().write_all(text.as_bytes())
}

fn compile(pattern: &[u8]) -> Result<Regex, bu_regex::Error> {
    let basic = bu_regex::Options {
        extended: false,
        ..Default::default()
    };
    Regex::new_bytes(pattern, basic)
}
