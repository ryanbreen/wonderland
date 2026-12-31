//! Lines that a program other than a shell reads from a terminal, with editing and a history.
use crate::{
    editor::{Editor, Host, Step},
    history::{Entry, History},
    init::{self, Surroundings},
    keys::{PASTE, PASTE_END},
    screen::Screen,
    terminal::{after_signal, ready, window, Drawing, Output, Raw},
};
use bu_sys::{screen::DISABLED, terminal::cc, terminal_attributes};
use std::{
    collections::VecDeque,
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    time::Duration,
};

/// The most lines that the history keeps.
const MOST: usize = 1000;

struct Screenful;
impl Output for Screenful {
    fn show(&self, text: &[u8]) {
        let mut out = io::stdout();
        let _ = out.write_all(text).and_then(|()| out.flush());
    }
    fn terminal(&self) -> Option<Vec<u8>> {
        env::var_os("TERM").map(OsStringExt::into_vec)
    }
}

/// The signals that the program counts while a line is typed.
pub trait Signals {
    /// Whether one came that ends the program.
    fn ends(&self) -> bool {
        false
    }
    /// Whether the interrupt key was hit since `clear`.
    fn interrupted(&self) -> bool;
    fn clear(&self);
    /// What to show for the interrupt key if the line then goes on, and does not end.
    fn answer(&self) -> Option<&[u8]> {
        None
    }
    /// Wait for the next key. False is that something else comes first, and then `Reader::read`
    /// takes the line off the screen and ends with `WouldBlock`. The next call goes on with it.
    fn waits(&self) -> bool {
        true
    }
}

/// How a line ended.
pub enum Typed {
    /// With Enter, which is not in it.
    Line(Vec<u8>),
    /// With the interrupt key.
    Interrupted,
    End,
}

pub struct Reader {
    pub editor: Editor,
    pub history: History,
    /// What came with the interrupt key, and no one has looked at yet.
    ahead: VecDeque<u8>,
    /// Whether the modes of the terminal are those of readline(3).
    as_readline: bool,
    /// Whether a line has begun that `Signals::waits` took off the screen.
    is_paused: bool,
}
/// Give the editor a byte that came. A paste goes there once all of it is here, and each of its
/// lines is a command of its own, as if it was typed. No other newline ends a line: in a name, it
/// would be text. In a search, all of it is text to look for, and only Enter runs what was found.
fn take(editor: &mut Editor, paste: &mut Vec<u8>, byte: u8, marks: bool) {
    // The terminal makes a newline of Enter.
    let byte = if byte == b'\n' { b'\r' } else { byte };
    if editor.is_pasting() {
        paste.push(byte);
        if paste.ends_with(PASTE_END) {
            let mut paste = std::mem::take(paste);
            if editor.is_searching() {
                paste.truncate(paste.len() - PASTE_END.len());
                while paste.pop_if(|last| *last == b'\r').is_some() {}
                let blank = |byte| if byte == b'\r' { b' ' } else { byte };
                let text: Vec<u8> = paste.into_iter().map(blank).collect();
                editor.queue_all(&[&text[..], PASTE_END].concat());
                return;
            }
            let lines: Vec<&[u8]> = paste.split(|b| *b == b'\r').collect();
            // The editor keeps the lines after the first for the next prompts.
            editor.queue_all(&lines.join(&[PASTE_END, b"\r", PASTE].concat()[..]));
        }
    } else if byte == b'\t' && !marks {
        // It can be from a paste that came without marks, where it is no key.
        let tab = [PASTE, b"\t", PASTE_END].concat();
        tab.into_iter().for_each(|byte| editor.push(byte));
    } else {
        editor.push(byte);
    }
}
impl Default for Reader {
    fn default() -> Self {
        let mut editor = Editor::default();
        editor.prepare();
        editor.follow_locale(false);
        let mut history = History::default();
        history.set_limit(Some(MOST));
        Self {
            editor,
            history,
            ahead: VecDeque::new(),
            as_readline: false,
            is_paused: false,
        }
    }
}
impl Reader {
    /// Act as a program with readline(3), and follow the init file of the user. The result is
    /// its messages.
    pub fn configure(&mut self, application: &str) -> Vec<u8> {
        self.as_readline = true;
        let variable = |name| env::var_os(name).map(OsStringExt::into_vec);
        let home = variable("HOME").unwrap_or_default();
        let read = |name: &[u8]| {
            let name = match name.strip_prefix(b"~/") {
                Some(rest) => [&home[..], b"/", rest].concat(),
                None => name.to_vec(),
            };
            fs::read(OsStr::from_bytes(&name)).ok()
        };
        let named = variable("INPUTRC").filter(|name| !name.is_empty());
        let names = match named {
            Some(name) => vec![name],
            None => vec![b"~/.inputrc".to_vec(), b"/etc/inputrc".to_vec()],
        };
        let found = names
            .into_iter()
            .find_map(|name| Some((read(&name)?, name)));
        let Some((text, name)) = found else {
            return Vec::new();
        };
        let terminal = variable("TERM").unwrap_or_default();
        let around = Surroundings {
            application,
            terminal: &terminal,
            read: &read,
        };
        init::read(&mut self.editor, &mut self.history, &name, &text, &around)
    }
    /// Give up a line that `Signals::waits` took off the screen, and tell what it has so far.
    pub fn give_up(&mut self) -> Vec<u8> {
        self.is_paused = false;
        std::mem::take(&mut self.editor.line)
    }
    /// Read a line. One that is not blank goes into the history.
    pub fn read(
        &mut self,
        prompt: &[u8],
        host: &mut dyn Host,
        signals: &dyn Signals,
    ) -> io::Result<Typed> {
        let typed = self.edit(prompt, host, signals)?;
        if let Typed::Line(line) = &typed {
            if !line.trim_ascii().is_empty() {
                self.history.push(Entry::new(line, None));
            }
        }
        Ok(typed)
    }
    fn edit(
        &mut self,
        prompt: &[u8],
        host: &mut dyn Host,
        signals: &dyn Signals,
    ) -> io::Result<Typed> {
        let normal = terminal_attributes(io::stdin().as_fd())?;
        let special = |index: usize| Some(normal.c_cc[index]).filter(|&b| b != DISABLED);
        let specials = [cc::VERASE, cc::VKILL, cc::VLNEXT, cc::VWERASE].map(special);
        self.editor.bind_specials(specials);
        self.editor.size = window();
        self.editor.prompt = prompt.to_vec();
        if !std::mem::take(&mut self.is_paused) {
            self.history.forget();
            if signals.interrupted() {
                // The key that ended a command ends those that were pasted with it.
                self.editor.take_queue();
                self.ahead.clear();
            }
            self.editor.start(b"", &mut self.history);
        }
        let plain = matches!(Screenful.terminal().as_deref(), None | Some(b"" | b"dumb"));
        let raw = Raw::new(normal, false, self.as_readline)?;
        let mut drawing = Drawing {
            paste: !plain,
            editor: &mut self.editor,
            screen: Screen::default(),
            out: Vec::new(),
            below: false,
            plain,
            hidden: false,
        };
        drawing.mark_pastes(true);
        drawing.start();
        // Whether the terminal knows that it has to mark a paste.
        let mut marks = false;
        let mut paste = Vec::new();
        let line = loop {
            let step = drawing.editor.step(&mut self.history, host);
            match step {
                Step::Accept => {
                    let line = drawing.editor.line.clone();
                    drawing.editor.region = Default::default();
                    drawing.finish();
                    break Typed::Line(line);
                }
                Step::End => {
                    drawing.finish();
                    break Typed::End;
                }
                Step::Show(text) => {
                    drawing.finish();
                    drawing.out.extend(text);
                    drawing.start();
                    continue;
                }
                Step::Print(text) => {
                    drawing.finish();
                    drawing.below = true;
                    drawing.out.extend(text);
                    continue;
                }
                Step::Clear(all) => {
                    drawing.out.extend(b"\x1b[H\x1b[2J");
                    if all {
                        drawing.out.extend(b"\x1b[3J");
                    }
                    drawing.start();
                    continue;
                }
                Step::Redraw => {
                    drawing.erase();
                    continue;
                }
                // The others are for shells.
                _ => {}
            }
            // Text that arrives at once is drawn at once.
            if self.ahead.is_empty() && !ready(Duration::ZERO)? {
                drawing.draw();
                drawing.write(&Screenful);
                marks = !plain;
            }
            if signals.ends() {
                break Typed::End;
            }
            if signals.interrupted() {
                let mut seen = false;
                let pastes = drawing.editor.is_pasting();
                let rest = after_signal(&raw.modes, None, pastes, || {
                    std::mem::replace(&mut seen, true)
                })?;
                signals.clear();
                drawing.editor.drop_paste();
                paste.clear();
                self.ahead = rest.into();
                match signals.answer() {
                    // The line goes on below.
                    Some(answer) => {
                        drawing.out.extend(answer);
                        drawing.start();
                        continue;
                    }
                    None => {
                        drawing.out.extend(b"\r\n");
                        break Typed::Interrupted;
                    }
                }
            }
            if window() != drawing.editor.size {
                drawing.editor.size = window();
                drawing.erase();
                continue;
            }
            let time = drawing.editor.waits();
            if let Some(time) = time.filter(|_| self.ahead.is_empty()) {
                if !ready(Duration::from_millis(u64::try_from(time).unwrap_or(0)))? {
                    drawing.editor.expire();
                    continue;
                }
            }
            if let Some(byte) = self.ahead.pop_front() {
                take(drawing.editor, &mut paste, byte, marks);
                continue;
            }
            if drawing.editor.is_at_rest() && !signals.waits() {
                drawing.erase();
                drawing.mark_pastes(false);
                drawing.write(&Screenful);
                self.is_paused = true;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let mut byte = [0];
            match bu_sys::shell::read(0, &mut byte) {
                Ok(0) => break Typed::End,
                Ok(_) => {
                    // The rows of a new size are not where the line was drawn.
                    if window() != drawing.editor.size {
                        drawing.editor.size = window();
                        drawing.erase();
                    }
                    take(drawing.editor, &mut paste, byte[0], marks);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        };
        drawing.mark_pastes(false);
        drawing.write(&Screenful);
        drop(raw);
        Ok(line)
    }
}
