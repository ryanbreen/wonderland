//! The terminal, which the screen and the question about a file that another editor has open
//! share: a command that opens a file asks in the middle of its work, and goes on with the
//! answer.
use crate::{
    display::{one_row, typed_text, PLAIN},
    mouse::{Mouse, Reports},
    notice,
    prompt::Prompt,
};
use bu_lines::{Answer, Asks, Copied, Opener, Press};
use bu_screen::{Decoder, Event, Input, InputMode, Key, Screen, Terminal, BACKGROUND, PASTE_END};
use bu_sys::{
    handlers::guard,
    signal::{SIGINT, SIGQUIT},
};
use std::{
    cell::{Cell, RefCell, RefMut},
    fs::File,
    io::{self, Write},
    os::fd::AsFd,
    process::ExitCode,
    time::{Duration, Instant},
};

pub(crate) type Display = Screen<io::BufWriter<io::StdoutLock<'static>>>;

pub(crate) struct Parts {
    /// None while the output of a shell command is on the terminal.
    pub screen: Option<Display>,
    /// The screen meanwhile, if the output comes below the text and not where the shell is.
    held: Option<Display>,
    pub tty: Terminal,
    pub decoder: Decoder,
    /// What the screen shows.
    pub drawn: Vec<Vec<u8>>,
    /// Whether something else than that can be on the screen.
    pub stale: bool,
    pub title: Title,
    pub shape: Shape,
    pub mouse: Reports,
    /// What ends the program, though a question was open.
    pub signal: Option<i32>,
    restricted: bool,
}

/// How long an Escape waits for the rest of a key where nothing says how long. A slow line can
/// bring the bytes of an arrow key one by one, and text would change if they came apart.
pub(crate) const ESCAPE: Duration = Duration::from_millis(100);

/// The name that the terminal has from the editor. It gets its own one back at the end.
#[derive(Default)]
pub(crate) struct Title(Option<Vec<u8>>);

impl Title {
    /// Give the terminal a name, or its own one back. xterm's control sequences: 22 and 23
    /// keep a title and bring it back, and OSC 2 sets it.
    pub fn set(&mut self, name: Option<Vec<u8>>) -> io::Result<()> {
        if self.0 == name {
            return Ok(());
        }
        let mut stdout = io::stdout().lock();
        if self.0.is_none() {
            stdout.write_all(b"\x1b[22;2t")?;
        }
        match &name {
            Some(name) => {
                stdout.write_all(b"\x1b]2;")?;
                stdout.write_all(&bu_lines::without_controls(name))?;
                stdout.write_all(b"\x07")?;
            }
            None => stdout.write_all(b"\x1b[23;2t")?,
        }
        self.0 = name;
        stdout.flush()
    }
}

impl Drop for Title {
    fn drop(&mut self) {
        let _ = self.set(None);
    }
}

/// The shape of the cursor, which t_SI, t_SR, and t_EI change for insert and replace mode.
#[derive(Default)]
pub(crate) struct Shape {
    changed: bool,
    last: Vec<u8>,
    end: Vec<u8>,
}

impl Shape {
    /// Send what an option has for the mode, and keep what goes back to the usual shape.
    pub fn set(&mut self, editor: &bu_lines::Editor) -> io::Result<()> {
        let name = match editor.mode {
            mode if mode.starts_with('i') => "t_SI",
            "R" | "Rx" | "Rc" if editor.value("t_SR").is_empty() => "t_SI",
            "R" | "Rx" | "Rc" => "t_SR",
            _ => "t_EI",
        };
        let (inside, text) = (name != "t_EI", editor.value(name));
        if !inside && !self.changed || inside && self.changed && self.last == text {
            return Ok(());
        }
        self.changed = inside;
        self.last = text.to_vec();
        self.end = editor.value("t_EI").to_vec();
        let end = if inside { self.end.clone() } else { Vec::new() };
        let _ = SHOWN.try_with(|shown| shown.replace(Some(end)));
        let mut stdout = io::stdout().lock();
        stdout.write_all(text)?;
        stdout.flush()
    }
}

impl Drop for Shape {
    fn drop(&mut self) {
        if self.changed {
            let mut stdout = io::stdout().lock();
            let _ = stdout.write_all(&self.end).and_then(|()| stdout.flush());
        }
    }
}

thread_local! {
    /// What gives the terminal its usual shape of the cursor back, while the screen is there.
    static SHOWN: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}
/// Say whether the screen is there.
fn shows(screen: bool) {
    let _ = SHOWN.try_with(|shown| shown.replace(screen.then(Vec::new)));
}
/// XTerm Control Sequences: no marks around a paste, no reports of the mouse, all rows for
/// scrolling, no colors, a cursor, the title and the screen that were there before the editor.
const LEFT: &[u8] = b"\x1b[?2004l\x1b[?1006l\x1b[?1015l\x1b[?1002l\x1b[?1000l\x1b[r\x1b(B\x1b[m\
    \x1b[?25h\x1b[23;2t\x1b[?1049l\x1b[23;0;0t\r\x1b[?1l\x1b>";

/// Let an error in the editor itself, which ends it at once, cost no text: the copies of the texts
/// are completed first, and the terminal is as it was before what is said of it.
pub(crate) fn save_at_panic() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let names = bu_lines::save_at_panic();
        let shown = SHOWN.try_with(|shown| shown.try_borrow_mut().ok()?.take());
        if let Some(shape) = shown.ok().flatten() {
            // Whatever was about to be drawn is of no use any more.
            if let Ok(terminal) = io::stdout().as_fd().try_clone_to_owned() {
                let _ = File::from(terminal).write_all(&[&shape, LEFT].concat());
            }
        }
        guard::release();
        usual(info);
        for (name, copied) in names {
            let name = String::from_utf8_lossy(&name).into_owned();
            let said = match copied {
                Copied::All => format!("The changes to {name} are in a copy. vi -r finds it."),
                Copied::Most => format!(
                    "The last changes to {name} are not saved. vi -r finds what came before them."
                ),
                Copied::Nothing => format!("The changes to {name} are not saved."),
            };
            let _ = writeln!(io::stderr(), "{said}");
        }
    }));
}

/// Turn the colors of the whole screen around for a moment, for visualbell.
pub(crate) fn flash() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(b"\x1b[?5h")?;
    stdout.flush()?;
    std::thread::sleep(Duration::from_millis(100));
    stdout.write_all(b"\x1b[?5l")?;
    stdout.flush()
}

pub(crate) struct Console {
    /// What the screen has while it is there.
    parts: RefCell<Option<Parts>>,
    /// Keys that come before those of the terminal, from the option -s.
    keys: RefCell<Vec<u8>>,
    /// Where typed keys go, for the options -w and -W.
    record: Option<File>,
    /// The next command leaves the text on the screen.
    pub stays: Cell<bool>,
    /// What ended the last question: Ctrl-C, or that no answer can come any more.
    cut: Cell<Cut>,
    /// The editor never stops for the shell.
    pub restricted: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Cut {
    #[default]
    No,
    ByUser,
    Gone,
}

fn enter() -> io::Result<Display> {
    let mut screen = Screen::new(io::BufWriter::new(io::stdout().lock()), false)?;
    shows(true);
    screen.bracketed_paste(true)?;
    Ok(screen)
}

/// Ask the terminal for the color of its background, which it answers like a key. xterm's
/// control sequences, OSC 11. A console that does not know them would show the question.
fn ask_background() -> io::Result<()> {
    let term = std::env::var("TERM").unwrap_or_default();
    let knows = [
        "xterm",
        "screen",
        "tmux",
        "rxvt",
        "alacritty",
        "foot",
        "kitty",
    ];
    if knows.iter().any(|name| term.starts_with(name)) || term.contains("256color") {
        let mut stdout = io::stdout().lock();
        stdout.write_all(b"\x1b]11;?\x07")?;
        stdout.flush()?;
    }
    Ok(())
}

/// Whether the background is dark, by the answer of the terminal: `rgb:RRRR/GGGG/BBBB`.
pub(crate) fn dark_background(answer: &[u8]) -> Option<bool> {
    let parts = answer.strip_prefix(BACKGROUND)?.strip_prefix(b"rgb:")?;
    let parts = parts.split(|b| matches!(b, b'/' | 7 | 27)).take(3);
    let mut light = 0;
    for (part, weight) in parts.zip([299, 587, 114]) {
        let first = std::str::from_utf8(part.get(..2)?).ok()?;
        light += usize::from_str_radix(first, 16).ok()? * weight;
    }
    Some(light < 128_000)
}

impl Console {
    pub fn new(keys: Vec<u8>, record: Option<File>, restricted: bool) -> Self {
        Self {
            parts: RefCell::default(),
            keys: keys.into(),
            record,
            stays: Cell::new(false),
            cut: Cell::default(),
            restricted,
        }
    }

    /// The terminal and the screen, which start with the first use.
    pub fn parts(&self) -> io::Result<RefMut<'_, Parts>> {
        // Nothing asks while the screen is drawn, and a question that does gets no answer.
        let mut parts = self.parts.try_borrow_mut().map_err(io::Error::other)?;
        let own = match parts.take() {
            Some(own) => own,
            None => {
                let mut decoder = Decoder::whole_csi();
                decoder.push(&self.keys.take());
                let tty = Terminal::open_in(InputMode::Editor)?;
                // It takes this signal too. A FIFO whose reader has gone is no reason to lose text.
                bu_sys::ignore_sigpipe()?;
                let screen = enter()?;
                ask_background()?;
                Parts {
                    screen: Some(screen),
                    held: None,
                    tty,
                    drawn: Vec::new(),
                    stale: false,
                    title: Title::default(),
                    shape: Shape::default(),
                    mouse: Reports::default(),
                    decoder,
                    signal: None,
                    restricted: self.restricted,
                }
            }
        };
        Ok(RefMut::map(parts, |parts| parts.insert(own)))
    }

    /// Leave the screen, and give the terminal back.
    pub fn close(&self) {
        self.parts.take();
        shows(false);
    }

    /// Leave it because the first file was not opened. Returns how the program ends if the
    /// user said so, and not the file.
    pub fn end(&self, error: &str) -> Option<ExitCode> {
        let signal = self.parts.take().and_then(|parts| parts.signal);
        shows(false);
        match signal {
            Some(signal) => Some(die(signal)),
            None => (error == bu_lines::REFUSED).then_some(ExitCode::FAILURE),
        }
    }

    /// The next key, or what else comes, for as long as `limit` says. An Escape waits for
    /// `escape`, because it can be the start of the bytes of another key.
    /// While a paste goes on, a second in which nothing comes counts as a timeout, and so does
    /// what comes after it, because the note about the first is wrong then.
    pub fn input(&self, parts: &mut Parts, limit: Duration, escape: Duration) -> io::Result<Input> {
        const SECOND: Duration = Duration::from_secs(1);
        let start = Instant::now();
        loop {
            let left = limit.saturating_sub(start.elapsed());
            let lull = parts.decoder.lull();
            let next = lull.filter(|lull| !lull.is_zero()).unwrap_or(SECOND);
            let input = self.wait(parts, left.min(next), escape)?;
            let paused = [lull, parts.decoder.lull()].contains(&Some(Duration::ZERO));
            if input != Input::Timeout || left <= next || paused {
                return Ok(input);
            }
        }
    }

    fn wait(&self, parts: &mut Parts, limit: Duration, escape: Duration) -> io::Result<Input> {
        read_input(
            &mut parts.decoder,
            &mut parts.tty,
            self.record.as_ref(),
            limit,
            escape,
        )
    }

    /// Ask something on the last rows of the screen. Vim's reference manual, :confirm.
    fn pick(&self, question: &[u8], keys: &str, letters: &[u8]) -> io::Result<Option<u8>> {
        self.cut.set(Cut::No);
        let mut parts = self.parts()?;
        parts.mouse.set(b"")?;
        parts.tty.raw()?;
        parts.tty.discard_input()?;
        loop {
            parts.resume()?;
            let (rows, cols) = parts.tty.size();
            let mut lines = parts.drawn.clone();
            lines.resize(rows, Vec::new());
            lines.extend(
                question
                    .split(|&b| b == b'\n')
                    .map(|line| one_row(line, 0, cols)),
            );
            lines.push(one_row(keys.as_bytes(), 0, cols));
            lines.drain(..lines.len() - rows);
            let col = (keys.len() + 1).min(cols);
            if let Some(screen) = &mut parts.screen {
                screen.draw_at(rows, cols, &lines, rows, col)?;
            }
            let key = match self.input(&mut parts, Duration::MAX, ESCAPE)? {
                Input::Key(key) => key,
                Input::Signal(SIGINT | SIGQUIT) => {
                    parts.tty.raw()?;
                    self.cut.set(Cut::ByUser);
                    return Ok(None);
                }
                Input::Signal(signal) => {
                    parts.signal = Some(signal);
                    self.cut.set(Cut::Gone);
                    return Ok(None);
                }
                Input::Suspend => {
                    parts.suspend()?;
                    continue;
                }
                Input::Eof => {
                    self.cut.set(Cut::Gone);
                    return Ok(None);
                }
                Input::Resize | Input::Timeout => continue,
            };
            match key {
                Key::Byte(3) => {
                    self.cut.set(Cut::ByUser);
                    return Ok(None);
                }
                Key::Escape => return Ok(None),
                Key::Enter => return Ok(letters.first().copied()),
                Key::Byte(b) if letters.contains(&b.to_ascii_lowercase()) => {
                    return Ok(Some(b.to_ascii_lowercase()));
                }
                _ => {}
            }
        }
    }

    /// The next key, with some lines at the bottom of the screen and the cursor in a column of
    /// the last one. None is for the end of the program or of what is typed.
    fn next_key(&self, lines: &[Vec<u8>], col: usize) -> io::Result<Option<Key>> {
        self.cut.set(Cut::No);
        let mut parts = self.parts()?;
        parts.tty.raw()?;
        loop {
            parts.resume()?;
            let (rows, cols) = parts.tty.size();
            let mut screen = parts.drawn.clone();
            screen.resize(rows, Vec::new());
            if !lines.is_empty() {
                screen.pop();
                screen.extend(lines.iter().map(|line| one_row(line, 0, cols)));
                screen.drain(..screen.len() - rows);
            }
            if let Some(display) = &mut parts.screen {
                display.draw_at(rows, cols, &screen, rows, (col + 1).min(cols))?;
            }
            let input = self.input(&mut parts, Duration::MAX, ESCAPE)?;
            if let Some(key) = self.taken(&mut parts, input)? {
                return Ok(key);
            }
        }
    }
    /// What comes next for a menu on the screen, unless the time is over before that.
    fn next_press(&self, limit: Option<Duration>) -> io::Result<Press> {
        self.cut.set(Cut::No);
        let mut parts = self.parts()?;
        parts.tty.raw()?;
        let size = |parts: &Parts| {
            let (rows, cols) = parts.tty.size();
            Press::Screen(rows, cols)
        };
        if parts.screen.is_none() {
            parts.resume()?;
            return Ok(size(&parts));
        }
        parts.stale = true;
        let input = self.input(&mut parts, limit.unwrap_or(Duration::MAX), ESCAPE)?;
        Ok(match input {
            Input::Key(Key::Unknown(bytes)) => Press::Mouse(bytes),
            Input::Timeout => Press::Nothing,
            input => match self.taken(&mut parts, input)? {
                None => size(&parts),
                Some(None) => Press::Gone,
                Some(Some(key)) => {
                    let mut bytes = Vec::new();
                    crate::typing::encode(&key, &mut bytes);
                    Press::Key(bytes)
                }
            },
        })
    }
    /// The key that came, or nothing for the end of all keys. None is for what is no key.
    fn taken(&self, parts: &mut Parts, input: Input) -> io::Result<Option<Option<Key>>> {
        match input {
            Input::Key(Key::Unknown(bytes)) => {
                let key = Mouse::default().key(&bytes, (0, 0), Duration::ZERO, |_, _| (0, 0));
                return Ok(key.map(Some));
            }
            Input::Key(Key::Byte(3)) => {}
            Input::Key(key) => return Ok(Some(Some(key))),
            Input::Signal(SIGINT | SIGQUIT) => parts.tty.raw()?,
            Input::Signal(signal) => {
                parts.signal = Some(signal);
                self.cut.set(Cut::Gone);
                return Ok(Some(None));
            }
            Input::Eof => {
                self.cut.set(Cut::Gone);
                return Ok(Some(None));
            }
            Input::Suspend => {
                parts.suspend()?;
                return Ok(None);
            }
            Input::Resize | Input::Timeout => return Ok(None),
        }
        self.cut.set(Cut::ByUser);
        Ok(Some(Some(Key::Byte(3))))
    }
    /// A key that was typed already, if there is one.
    fn typed_key(&self) -> io::Result<Option<Key>> {
        self.cut.set(Cut::No);
        let mut parts = self.parts()?;
        loop {
            match self.input(&mut parts, Duration::ZERO, ESCAPE)? {
                Input::Timeout => return Ok(None),
                input => {
                    if let Some(key) = self.taken(&mut parts, input)? {
                        return Ok(key);
                    }
                }
            }
        }
    }

    /// Read a line at the bottom of the screen: Vim's reference manual, input().
    fn line(&self, question: &[u8], text: &[u8], secret: bool) -> io::Result<Option<Vec<u8>>> {
        // Of a secret only stars show, one for each character.
        let seen = |text: &[u8]| match secret {
            true => vec![b'*'; bu_bytes::ByteSlice::units(text).count()],
            false => text.to_vec(),
        };
        let mut prompt = Prompt::default();
        prompt.insert(text);
        loop {
            let typed = [question, &seen(prompt.line())].concat();
            let lines = typed.split(|&b| b == b'\n');
            let lines: Vec<_> = lines.map(typed_text).collect();
            let before = [question, &seen(prompt.before_cursor())].concat();
            let before = before.rsplit(|&b| b == b'\n').next().unwrap_or_default();
            let col = PLAIN.width(&typed_text(before));
            let key = self.next_key(&lines, col)?;
            match key {
                None | Some(Key::Escape | Key::Byte(3)) => return Ok(None),
                Some(Key::Enter | Key::Byte(10)) => return Ok(Some(prompt.drop_line())),
                Some(key) if prompt.edit(&key) => {}
                Some(Key::Paste(text)) => prompt.insert(&text),
                Some(Key::Byte(b)) => prompt.insert(&[b]),
                Some(_) => {}
            }
        }
    }

    /// Ask something below the output of a shell command, while that is on the terminal.
    fn alarm(&self, text: &[u8], keys: &str, letters: &[u8]) -> io::Result<Option<u8>> {
        let mut parts = self.parts()?;
        parts.mouse.set(b"")?;
        parts.tty.raw()?;
        parts.tty.discard_input()?;
        let mut stdout = io::stdout().lock();
        for line in text.split_inclusive(|&b| b == b'\n') {
            stdout.write_all(line.trim_ascii_end())?;
            stdout.write_all(b"\r\n")?;
        }
        stdout.write_all(keys.as_bytes())?;
        stdout.flush()?;
        let answer = loop {
            match self.input(&mut parts, Duration::MAX, ESCAPE)? {
                Input::Key(Key::Escape | Key::Byte(3)) | Input::Eof => break None,
                Input::Key(Key::Enter) => break letters.first().copied(),
                Input::Key(Key::Byte(b)) if letters.contains(&b.to_ascii_lowercase()) => {
                    break Some(b.to_ascii_lowercase());
                }
                Input::Signal(SIGINT | SIGQUIT) => {
                    parts.tty.raw()?;
                    break None;
                }
                Input::Signal(signal) => {
                    parts.signal = Some(signal);
                    break None;
                }
                Input::Suspend => parts.suspend()?,
                _ => {}
            }
        };
        // What was said of it stays there.
        stdout.write_all(b"\r\x1b[K")?;
        stdout.flush()?;
        Ok(answer)
    }

    /// Ask something with yes or no at the bottom of the screen, again until one is typed.
    /// `asked` gets the questions that another key was typed at, with that key.
    fn demand(
        &self,
        above: &[Vec<u8>],
        question: &str,
        asked: &mut Vec<Vec<u8>>,
    ) -> io::Result<bool> {
        let mut parts = self.parts()?;
        parts.mouse.set(b"")?;
        parts.tty.raw()?;
        parts.tty.discard_input()?;
        loop {
            parts.resume()?;
            let (rows, cols) = parts.tty.size();
            let mut lines = parts.drawn.clone();
            lines.truncate(rows.saturating_sub(1));
            lines.resize(rows.saturating_sub(1), Vec::new());
            asked.push(question.as_bytes().to_vec());
            let below = above.iter().chain(asked.iter());
            lines.extend(below.map(|line| one_row(line, 0, cols)));
            lines.drain(..lines.len() - rows);
            let col = (question.len() + 1).min(cols);
            if let Some(screen) = &mut parts.screen {
                screen.draw_at(rows, cols, &lines, rows, col)?;
            }
            let key = self.input(&mut parts, Duration::MAX, ESCAPE)?;
            asked.pop();
            match key {
                Input::Key(Key::Byte(b'y')) => return Ok(true),
                Input::Key(Key::Byte(b'n' | 3) | Key::Escape) => return Ok(false),
                Input::Key(key) => {
                    let typed = match key {
                        Key::Byte(b @ b' '..=b'~') => vec![b],
                        _ => Vec::new(),
                    };
                    asked.push([question.as_bytes(), &typed].concat());
                    // Only those that the screen still shows.
                    let extra = asked.len().saturating_sub(rows);
                    asked.drain(..extra);
                }
                Input::Signal(SIGINT | SIGQUIT) => {
                    parts.tty.raw()?;
                    return Ok(false);
                }
                Input::Signal(signal) => {
                    parts.signal = Some(signal);
                    return Ok(false);
                }
                Input::Suspend => parts.suspend()?,
                Input::Eof => return Ok(false),
                Input::Resize | Input::Timeout => {}
            }
        }
    }

    fn question(&self, long: bool, name: &[u8], opener: &Opener) -> io::Result<Answer> {
        let mut parts = self.parts()?;
        parts.mouse.set(b"")?;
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
            match self.input(&mut parts, Duration::MAX, ESCAPE)? {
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
    fn choose(&self, question: &[u8], keys: &str, letters: &[u8]) -> Option<u8> {
        bu_lines::rest(|_| self.pick(question, keys, letters)).unwrap_or(None)
    }
    fn warn(&self, text: &[u8], keys: &str, letters: &[u8]) -> (Option<u8>, bool) {
        let below = self.parts().is_ok_and(|parts| parts.screen.is_none());
        let answer = bu_lines::rest(|_| match below {
            true => self.alarm(text, keys, letters),
            false => {
                // Measured: a line that fills its row has an empty one below it.
                let cols = self.parts()?.tty.size().1;
                let text = text.strip_suffix(b"\n").unwrap_or(text);
                let lines = text.split(|&b| b == b'\n');
                let full = |line: &[u8]| cols > 0 && line.len() == cols;
                let lines = lines.map(|line| [line, if full(line) { b"\n" } else { b"" }].concat());
                self.pick(&lines.collect::<Vec<_>>().join(&b'\n'), keys, letters)
            }
        });
        (answer.unwrap_or(None), below)
    }
    fn agree(&self, above: &[u8], question: &str) -> (bool, String) {
        let mut asked = Vec::new();
        let above: Vec<_> = above.split_inclusive(|&b| b == b'\n').collect();
        let above: Vec<_> = above
            .iter()
            .map(|line| line.trim_ascii_end().to_vec())
            .collect();
        let ask = |_| self.demand(&above, question, &mut asked);
        let agreed = bu_lines::rest(ask).unwrap_or(false);
        let lines = asked.iter().map(|line| String::from_utf8_lossy(line));
        (agreed, lines.map(|line| line + "\n").collect())
    }
    fn tell(&self, text: &[u8]) {
        let show = || {
            let mut parts = self.parts()?;
            let (rows, cols) = parts.tty.size();
            let mut screen = parts.drawn.clone();
            screen.resize(rows, Vec::new());
            screen.pop();
            screen.extend(
                text.split(|&b| b == b'\n')
                    .map(|line| one_row(line, 0, cols)),
            );
            screen.drain(..screen.len() - rows);
            match &mut parts.screen {
                Some(display) => display.draw_at(rows, cols, &screen, rows, 1),
                None => Ok(()),
            }
        };
        // A terminal that is gone ends the program at its next key.
        let _: io::Result<()> = show();
    }
    fn draw(&self, lines: Vec<Vec<u8>>, (row, col): (usize, usize)) {
        let show = || {
            let mut parts = self.parts()?;
            let (rows, cols) = parts.tty.size();
            if let Some(display) = parts.screen.as_mut().filter(|_| rows == lines.len()) {
                display.draw_at(rows, cols, &lines, row, col)?;
                parts.drawn = lines;
            }
            Ok(())
        };
        // A terminal that is gone ends the program at its next key.
        let _: io::Result<()> = show();
    }
    fn stay(&self) {
        self.stays.set(true);
    }
    fn lend(&self) {
        // The next screen asks for the reports again.
        let mut parts = self.parts.try_borrow_mut();
        if let Some(parts) = parts.as_mut().ok().and_then(|parts| parts.as_mut()) {
            let _ = parts.mouse.set(b"");
        }
    }
    fn read(&self, prompt: &[u8], text: &[u8]) -> Option<Vec<u8>> {
        bu_lines::rest(|_| self.line(prompt, text, false)).unwrap_or(None)
    }
    fn read_secret(&self, prompt: &[u8], text: &[u8]) -> Option<Vec<u8>> {
        bu_lines::rest(|_| self.line(prompt, text, true)).unwrap_or(None)
    }
    fn stopped(&self) -> bool {
        match self.cut.take() {
            Cut::No => false,
            Cut::Gone => true,
            Cut::ByUser => {
                // From here on it is as if Ctrl-C had come while the commands ran.
                let _ = bu_sys::process::kill(std::process::id() as i32, SIGINT);
                true
            }
        }
    }
    fn size(&self) -> (usize, usize) {
        self.parts().map_or((0, 0), |parts| parts.tty.size())
    }
    fn press(&self, limit: Option<Duration>) -> Press {
        bu_lines::rest(|_| self.next_press(limit)).unwrap_or(Press::Gone)
    }
    fn key(&self, wait: bool) -> Vec<u8> {
        let key = match wait {
            true => bu_lines::rest(|_| self.next_key(&[], 0)),
            false => self.typed_key(),
        };
        let key = key.unwrap_or_else(|_| {
            self.cut.set(Cut::Gone);
            None
        });
        let mut bytes = Vec::new();
        if let Some(key) = key {
            crate::typing::encode(&key, &mut bytes);
        }
        bytes
    }
}

impl Parts {
    /// Show the screen again after the output of a shell command.
    pub fn resume(&mut self) -> io::Result<()> {
        self.stale = true;
        if let Some(mut held) = self.held.take() {
            held.bracketed_paste(true)?;
            held.invalidate();
            self.screen = Some(held);
        } else if self.screen.is_none() {
            // The primary screen remembers its cursor across alternate-screen visits.
            io::stdout().write_all(b"\r\n")?;
            self.screen = Some(enter()?);
        }
        Ok(())
    }

    pub fn suspend(&mut self) -> io::Result<()> {
        self.mouse.set(b"")?;
        if self.restricted {
            return self.tty.raw();
        }
        match self.screen.as_mut().or(self.held.as_mut()) {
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
    /// What went to the terminal itself, for a command that runs there.
    pub gone: Vec<u8>,
    pub console: &'a Console,
}

impl Write for ExOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.text.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        let mut parts = self.console.parts()?;
        if let Some(mut screen) = parts.screen.take() {
            parts.mouse.set(b"")?;
            if self.console.stays.take() {
                screen.bracketed_paste(false)?;
                parts.held = Some(screen);
            } else {
                drop(screen);
                shows(false);
            }
            parts.tty.restore()?;
            let mut stdout = io::stdout().lock();
            stdout.write_all(b"\r\n")?;
            stdout.write_all(&self.text)?;
            self.gone.append(&mut self.text);
            stdout.flush()?;
        }
        Ok(())
    }
}

// With -w FILE or -W FILE, each byte read from the terminal is also written
// to the script output. A Ctrl-C that may end a paste waits until that is known.
fn take_in(decoder: &mut Decoder, record: Option<&File>, byte: u8) -> io::Result<()> {
    let mut held = vec![3; decoder.interrupts()];
    decoder.push(&[byte]);
    if let Some(mut file) = record.filter(|_| decoder.interrupts() == 0) {
        held.push(byte);
        file.write_all(&held)?;
    }
    Ok(())
}

// A script has no pauses, so there the end that was lost stands for the Ctrl-C that came in its
// place. Then -s has the same paste, and the same keys behind it.
fn end_paste(decoder: &mut Decoder, record: Option<&File>) -> io::Result<Option<Key>> {
    if let Some(mut file) = record {
        file.write_all(PASTE_END)?;
    }
    Ok(decoder.end_paste())
}

fn read_input(
    decoder: &mut Decoder,
    tty: &mut Terminal,
    record: Option<&File>,
    limit: Duration,
    escape: Duration,
) -> io::Result<Input> {
    let mut expired = false;
    loop {
        if let Some(key) = decoder.take_distinct_lf(expired) {
            return Ok(Input::Key(key));
        }
        let wait = if decoder.is_waiting() { escape } else { limit };
        let quiet = decoder.quiet();
        match tty.wait(wait.min(quiet))? {
            Event::Key(b) => {
                let paused = decoder.lull() == Some(Duration::ZERO) || decoder.interrupts() > 0;
                take_in(decoder, record, b)?;
                if paused && decoder.interrupts() == 0 {
                    return Ok(Input::Timeout);
                }
                expired = false;
            }
            Event::Timeout if quiet <= wait => {
                if let Some(key) = end_paste(decoder, record)? {
                    return Ok(Input::Key(key));
                }
            }
            Event::Timeout if !decoder.is_waiting() => return Ok(Input::Timeout),
            Event::Timeout => expired = true,
            Event::Resize => return Ok(Input::Resize),
            Event::Suspend => return Ok(Input::Suspend),
            Event::Signal(n) => {
                if decoder.in_paste() {
                    *decoder = Decoder::whole_csi();
                }
                return Ok(Input::Signal(n));
            }
            Event::Eof => {
                return Ok(decoder
                    .take_distinct_lf(true)
                    .map_or(Input::Eof, Input::Key))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_has_the_end_of_a_paste_that_ctrl_c_ended() -> io::Result<()> {
        let path = std::env::temp_dir().join(format!("vi-script-{}", std::process::id()));
        let file = File::create_new(&path)?;
        let mut live = Decoder::whole_csi();
        let type_in = |decoder: &mut Decoder, bytes: &[u8]| {
            bytes
                .iter()
                .try_for_each(|&b| take_in(decoder, Some(&file), b))
        };
        type_in(&mut live, b"i\x1b[200~a\x03b")?;
        assert_eq!(live.take(false), Some(Key::Byte(b'i')));
        assert_eq!(live.take(false), None);
        std::thread::sleep(Duration::from_secs(1));
        type_in(&mut live, b"\x03")?;
        assert_eq!(live.interrupts(), 1);
        let pasted = Some(Key::Paste(b"a\x03b".to_vec()));
        assert_eq!(end_paste(&mut live, Some(&file))?, pasted);
        type_in(&mut live, b"\x1bdd")?;
        let script = std::fs::read(&path)?;
        std::fs::remove_file(&path)?;
        assert_eq!(script, b"i\x1b[200~a\x03b\x1b[201~\x1bdd");
        let mut replayed = Decoder::whole_csi();
        replayed.push(&script);
        assert_eq!(replayed.take(false), Some(Key::Byte(b'i')));
        assert_eq!(replayed.take(false), pasted);
        assert_eq!(replayed.take(false), live.take(false));
        assert!(!replayed.in_paste());
        Ok(())
    }
}
