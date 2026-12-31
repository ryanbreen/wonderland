//! READLINE: lines that a person types, with editing and a history, as readline(3) has them.
//!
//! The terminal shows no keys while nobody types. The first one starts the line, and the last line
//! of the output, if it has no end yet, is its prompt. What comes while a line is typed waits.
use super::{
    address::{path, Use},
    channel::{End, Reader, Shut, Way, Writer},
    log::*,
    options::Options,
    stopping, Context,
};
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    file,
    keys::{PASTE, PASTE_END},
    reader::{self, Signals, Typed},
    settings::Settings,
};
use bu_regex::Regex;
use bu_sys::{
    shell::read,
    terminal::{cc, lflag::ECHO, lflag::ICANON, TCSADRAIN},
    Termios,
};
use std::{
    cell::RefCell,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::fd::AsFd,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

/// The most bytes of the output that can be a prompt.
const LONGEST: usize = 4096;
/// With noecho, how long the other side has to be quiet before the next line starts: after the
/// start of a line, which can be a prompt, and after anything else.
const PROMPTED: Duration = Duration::from_millis(100);
const SILENT: Duration = Duration::from_millis(500);

pub(super) struct Typing {
    reader: reader::Reader,
    history: Option<PathBuf>,
    /// The modes of the terminal before this and after it.
    modes: Termios,
    prompt: Option<Vec<u8>>,
    is_plain: bool,
    hides: Option<Regex>,
    /// The last line of the output, which has no end yet.
    shown: Vec<u8>,
    /// When that came, or the last line went to the other side.
    since: Instant,
    /// Whether the other side has said something since then.
    is_answered: bool,
    /// What was typed and has not been read yet.
    typed: Vec<u8>,
    has_ended: bool,
}

struct Keys;
impl Signals for Keys {
    fn ends(&self) -> bool {
        stopping().is_some()
    }
    fn interrupted(&self) -> bool {
        false
    }
    fn clear(&self) {}
}
struct Nothing;
impl Host for Nothing {
    fn matches(&mut self, _: &[u8], _: usize, _: Kind, _: &Settings) -> Option<Matches> {
        None
    }
}

/// The text as a prompt: only what follows the last return, with the marks of readline(3) around
/// sequences that set colors, and without other control characters.
fn as_prompt(text: &[u8]) -> Vec<u8> {
    let start = text.iter().rposition(|&b| b == b'\r').map_or(0, |at| at + 1);
    let mut rest = &text[start..];
    let mut out = Vec::new();
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if let (0x1b, Some(b'[')) = (byte, after.first()) {
            // ECMA-48, section 5.4: a control sequence ends with a byte from @ to ~.
            let Some(end) = after[1..].iter().position(|b| (b'@'..=b'~').contains(b)) else {
                break;
            };
            let (sequence, after) = after.split_at(end + 2);
            if sequence.ends_with(b"m") {
                out.extend([b"\x01\x1b", sequence, b"\x02"].concat());
            }
            rest = after;
        } else if byte >= b' ' && byte != 0x7f || byte == b'\t' {
            out.push(byte);
        }
    }
    out
}

impl Typing {
    /// Remember the end of what was written.
    pub fn show(&mut self, text: &[u8]) {
        (self.since, self.is_answered) = (Instant::now(), true);
        if let Some(at) = text.iter().rposition(|&b| b == b'\n') {
            self.shown.clear();
            self.shown.extend(&text[at + 1..]);
        } else {
            self.shown.extend(text);
        }
        let extra = self.shown.len().saturating_sub(LONGEST);
        self.shown.drain(..extra);
    }
    pub fn hides(&self) -> bool {
        self.hides.is_some()
    }
    /// For how long the next line has to wait. What was typed or pasted ahead of a prompt can be
    /// the secret that it asks for.
    pub fn holds(&self) -> Option<Duration> {
        if !self.hides() || !self.typed.is_empty() || self.has_ended {
            return None;
        }
        let quiet = if self.shown.is_empty() { SILENT } else { PROMPTED };
        let left = quiet.saturating_sub(self.since.elapsed());
        (!left.is_zero()).then_some(left)
    }
    /// Whether there is something to read before the next key.
    pub fn is_ready(&mut self) -> bool {
        // Lines of a paste wait in the editor.
        let ahead = self.reader.editor.take_queue();
        self.reader.editor.queue_all(&ahead);
        !self.typed.is_empty() || !ahead.is_empty() || self.has_ended
    }
    pub fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.typed.is_empty() && !self.has_ended {
            let line = self.line()?;
            self.has_ended = line.is_none();
            if let Some(line) = line {
                self.typed = line;
                self.typed.push(b'\n');
            }
            self.shown.clear();
            (self.since, self.is_answered) = (Instant::now(), false);
        }
        let size = buffer.len().min(self.typed.len());
        buffer[..size].copy_from_slice(&self.typed[..size]);
        self.typed.drain(..size);
        Ok(size)
    }
    fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        let found = self.hides.as_ref().map(|own| own.is_match_bytes(&self.shown));
        // Where that is too much work, the line is no less a secret.
        if found.is_some_and(|found| found.unwrap_or(true)) {
            return self.secret();
        }
        let prompt = match &self.prompt {
            Some(own) => own.clone(),
            None if self.is_plain => Vec::new(),
            None => as_prompt(&self.shown),
        };
        if !self.shown.is_empty() {
            // The editor writes the prompt again, or starts below what is there.
            let mut out = io::stdout();
            let start: &[u8] = if self.is_plain { b"\r\n" } else { b"\r" };
            out.write_all(start).and_then(|()| out.flush())?;
        }
        let before = self.reader.history.len();
        let typed = self.reader.read(&prompt, &mut Nothing, &Keys)?;
        if stopping().is_some() {
            let _ = io::stdout().write_all(b"\r\n");
            return Err(io::ErrorKind::Interrupted.into());
        }
        let Typed::Line(line) = typed else {
            return Ok(None);
        };
        // A blank line is not in the history.
        let is_kept = self.reader.history.len() > before;
        if is_kept && self.hides() && !self.is_answered {
            // Nobody can say that no prompt for a secret was on its way.
            self.reader.history.remove(before);
        } else if let (true, Some(name)) = (is_kept, &self.history) {
            file::append(name, &[&line[..], b"\n"].concat())?;
        }
        Ok(Some(line))
    }
    /// Read a line that nobody may see, and that no history gets. What is left of a paste comes
    /// first.
    fn secret(&mut self) -> io::Result<Option<Vec<u8>>> {
        let special = |index: usize| {
            Some(self.modes.c_cc[index]).filter(|&b| b != bu_sys::screen::DISABLED)
        };
        let [erase, kill, end] = [cc::VERASE, cc::VKILL, cc::VEOF].map(special);
        let mut line = Vec::new();
        let ahead = self.reader.editor.take_queue();
        let mut ahead = &ahead[..];
        let done = loop {
            let marked = |text: &'_ [u8]| text.starts_with(PASTE) || text.starts_with(PASTE_END);
            while marked(ahead) {
                ahead = &ahead[PASTE.len()..];
            }
            let mut byte = [0];
            match ahead.read(&mut byte).and_then(|size| match size {
                0 => read(0, &mut byte),
                _ => Ok(size),
            }) {
                Ok(1) => {}
                Ok(_) => break !line.is_empty(),
                Err(_) if stopping().is_some() => return Err(io::ErrorKind::Interrupted.into()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
            match byte[0] {
                b'\n' | b'\r' => break true,
                own if Some(own) == end => {
                    if line.is_empty() {
                        break false;
                    }
                }
                own if Some(own) == erase || matches!(own, 8 | 0x7f) => {
                    // A character of UTF-8 goes with all of its bytes.
                    while line.pop().is_some_and(|b| b & 0xc0 == 0x80) {}
                }
                own if Some(own) == kill => line.clear(),
                own => line.push(own),
            }
        };
        self.reader.editor.queue_all(ahead);
        let mut out = io::stdout();
        out.write_all(b"\n").and_then(|()| out.flush())?;
        Ok(done.then_some(line))
    }
}
impl Drop for Typing {
    fn drop(&mut self) {
        // If the terminal is gone, nobody misses this.
        let _ = bu_sys::set_terminal_attributes(io::stdin().as_fd(), TCSADRAIN, &self.modes);
    }
}

pub(super) fn open(ctx: &mut Context, o: &Options, way: Use) -> Result<End> {
    ctx.log.say(Notice, "using readline on stdio for reading and writing");
    let (input, output) = (io::stdin(), io::stdout());
    let (one, two) = (
        File::from(input.as_fd().try_clone_to_owned()?),
        File::from(output.as_fd().try_clone_to_owned()?),
    );
    let hides = o.text("noecho").map(|pattern| Regex::new_bytes(pattern, Default::default()));
    let hides = hides.transpose().map_err(|e| fail(format!("option \"noecho\": {e}")))?;
    if !way.reading || !input.is_terminal() || !output.is_terminal() {
        // Nobody types here.
        return Ok(End::halves(one.into(), two.into(), Shut::Nothing, way));
    }
    let mut own = reader::Reader::default();
    own.history.set_limit(None);
    let messages = own.configure("socat");
    if !messages.is_empty() {
        ctx.log.say(Warning, messages);
    }
    let history = o.text("history").map(|name| std::path::absolute(path(name))).transpose()?;
    if let Some(name) = &history {
        match std::fs::read(name) {
            Ok(text) => {
                for entry in file::entries(&file::lines(&text), false) {
                    own.history.push(entry);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                let reason = bu_inet::reason(&e);
                return Err(fail(format!("history \"{}\": {reason}", name.display())));
            }
        }
    }
    let modes = bu_sys::terminal_attributes(input.as_fd())?;
    let typing = Typing {
        reader: own,
        history,
        modes,
        prompt: o.text("prompt").map(<[u8]>::to_vec),
        is_plain: o.on("noprompt"),
        hides,
        shown: Vec::new(),
        since: Instant::now(),
        is_answered: false,
        typed: Vec::new(),
        has_ended: false,
    };
    // A signal must not leave the terminal as it is now.
    ctx.guard()?;
    let mut quiet = modes;
    quiet.c_lflag &= !(ICANON | ECHO);
    (quiet.c_cc[cc::VMIN], quiet.c_cc[cc::VTIME]) = (1, 0);
    bu_sys::set_terminal_attributes(input.as_fd(), TCSADRAIN, &quiet)?;
    let typing = Rc::new(RefCell::new(typing));
    let mut end = End::default();
    end.reader = Some(Reader::new(Way::Typed(one, Rc::clone(&typing))));
    if way.writing {
        end.writer = Some(Writer::new(Way::Typed(two, typing), Shut::Nothing));
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::as_prompt;

    #[test]
    fn prompts_of_a_program() {
        assert_eq!(as_prompt(b"50%\rname:\x07 "), b"name: ");
        assert_eq!(as_prompt(b"\x1b[1;32mok\x1b[m> \x1b[K"), b"\x01\x1b[1;32m\x02ok\x01\x1b[m\x02> ");
        assert_eq!(as_prompt(b"a\x1b[1"), b"a");
    }
}
