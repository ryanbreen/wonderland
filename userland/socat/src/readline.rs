//! READLINE: lines that a person types, with editing and a history, as readline(3) has them.
//!
//! The terminal shows no keys while nobody types. The first one starts the line, and the last line
//! of the output, if it has no end yet, is its prompt. What comes while a line is typed waits.
//!
//! With noecho it does not wait, as it can be the prompt for a secret. The line leaves the screen
//! for it, and comes back below.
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
    accounts::session::{wait_ready, Ready},
    screen::poll_input,
    shell::read,
    terminal::{cc, lflag::ECHO, lflag::ICANON, TCSADRAIN},
    Termios,
};
use std::{
    cell::RefCell,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::fd::{AsFd, OwnedFd},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

/// The most bytes of the output that can be a prompt.
const LONGEST: usize = 4096;
/// How soon after a line the next one comes that was typed or pasted ahead.
const NEAR: Duration = Duration::from_millis(50);

/// The other side, as far as somebody who types has to know it.
pub(super) struct Other {
    pub fd: OwnedFd,
    /// Whether it has something to say that its descriptor does not tell of.
    pub is_ready: bool,
}

pub(super) struct Typing {
    reader: reader::Reader,
    history: Option<PathBuf>,
    /// The modes of the terminal before this and after it.
    modes: Termios,
    prompt: Option<Vec<u8>>,
    is_plain: bool,
    hides: Option<Regex>,
    /// The last line of the output, which has no end yet, and whether a part of it is new.
    shown: Vec<u8>,
    is_new: bool,
    /// The line that went to the other side last, as long as `shown` can be its echo, and when it
    /// went there.
    sent: Vec<u8>,
    since: Option<Instant>,
    /// Whether the other side has ever said something.
    has_said: bool,
    /// Whether what waits in the terminal was typed or pasted ahead. Nobody can say what that
    /// answers, so it counts as a secret.
    is_ahead: bool,
    /// What there is of a line that nobody may see.
    hidden: Option<Vec<u8>>,
    /// Whether the history gets the line that the editor has begun.
    begun: Option<bool>,
    other: Option<Other>,
    /// What was typed and has not been read yet.
    typed: Vec<u8>,
    has_ended: bool,
}

struct Keys<'a>(Option<&'a Other>);
impl Signals for Keys<'_> {
    fn ends(&self) -> bool {
        stopping().is_some()
    }
    fn interrupted(&self) -> bool {
        false
    }
    fn clear(&self) {}
    fn waits(&self) -> bool {
        let Some(other) = self.0 else { return true };
        let keys = io::stdin();
        let mut fds = [keys.as_fd(), other.fd.as_fd()].map(|fd| Ready::new(fd, true, false));
        loop {
            match wait_ready(&mut fds, other.is_ready.then_some(Duration::ZERO)) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted && !self.ends() => {}
                Err(e) => return e.kind() != io::ErrorKind::Interrupted,
                Ok(_) => return fds[0].ready,
            }
        }
    }
}
struct Nothing;
impl Host for Nothing {
    fn matches(&mut self, _: &[u8], _: usize, _: Kind, _: &Settings) -> Option<Matches> {
        None
    }
}

/// The text as a prompt: only what follows the last return, without control characters. Sequences
/// that set colors stay if they are WANTED, with the marks of readline(3) around them.
fn as_prompt(text: &[u8], wanted: bool) -> Vec<u8> {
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
            if wanted && sequence.ends_with(b"m") {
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
    /// The other side is about to say something.
    pub fn hear(&mut self) {
        if !std::mem::replace(&mut self.has_said, true) {
            self.look();
        }
    }
    /// Remember the end of what was written.
    pub fn show(&mut self, text: &[u8]) {
        self.is_new = true;
        if let Some(at) = text.iter().rposition(|&b| b == b'\n') {
            self.sent.clear();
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
    pub fn watch(&mut self, other: Option<Other>) {
        self.other = other;
    }
    /// Find out whether the next line was typed ahead. Returns when to look again, but nobody has
    /// to wait for that before a key is read.
    pub fn look(&mut self) -> Option<Duration> {
        if !self.hides() || !self.has_said || !self.is_ahead {
            return None;
        }
        let left = self.since.map_or(Duration::ZERO, |at| NEAR.saturating_sub(at.elapsed()));
        if left.is_zero() {
            self.is_ahead = poll_input(Some(io::stdin().as_fd()), left).unwrap_or(true);
        }
        (!left.is_zero()).then_some(left)
    }
    /// Whether lines of a paste wait in the editor.
    fn has_more(&mut self) -> bool {
        let ahead = self.reader.editor.take_queue();
        self.reader.editor.queue_all(&ahead);
        !ahead.is_empty()
    }
    /// Whether there is something to read before the next key.
    pub fn is_ready(&mut self) -> bool {
        let is_paused = self.begun.is_some() || self.hidden.is_some();
        !self.typed.is_empty() || is_paused || self.has_ended || self.has_more()
    }
    /// Read a line. The error is `WouldBlock` if the other side has to be heard first.
    pub fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.typed.is_empty() && !self.has_ended {
            let line = self.line()?;
            self.has_ended = line.is_none();
            if let Some(line) = line {
                self.sent.clone_from(&line);
                self.typed = line;
                self.typed.push(b'\n');
            }
            self.shown.clear();
        }
        let size = buffer.len().min(self.typed.len());
        buffer[..size].copy_from_slice(&self.typed[..size]);
        self.typed.drain(..size);
        if self.typed.is_empty() {
            (self.since, self.is_ahead) = (Some(Instant::now()), true);
        }
        Ok(size)
    }
    /// Whether the other side asks for a secret.
    fn asks(&self) -> bool {
        let Some(own) = &self.hides else { return false };
        // Where that is too much work, the line is no less a secret.
        let is_match = |text: &[u8]| own.is_match_bytes(text).unwrap_or(true);
        is_match(&self.shown) || is_match(&as_prompt(&self.shown, false))
    }
    /// Whether the last line of the output is a prompt, and not only the start of an echo.
    fn is_prompted(&self) -> bool {
        let text = as_prompt(&self.shown, false);
        let rest = text.strip_prefix(&self.sent[..]).unwrap_or(&text);
        !self.sent.starts_with(&text) && !rest.trim_ascii().is_empty()
    }
    fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        if self.hides() && self.hidden.is_none() {
            let is_ahead = self.begun.is_none() && (self.is_ahead || self.has_more());
            if is_ahead || self.asks() {
                // What the editor has so far belongs to the secret.
                let held = self.begun.take().map(|_| self.reader.give_up());
                self.hidden = Some(held.unwrap_or_default());
            }
        }
        if let Some(line) = self.hidden.take() {
            return self.secret(line);
        }
        let keeps = self.begun.unwrap_or_else(|| !self.hides() || self.is_prompted());
        self.begun = Some(keeps);
        let prompt = match &self.prompt {
            Some(own) => own.clone(),
            None if self.is_plain => Vec::new(),
            None => as_prompt(&self.shown, true),
        };
        let mut out = io::stdout();
        let is_new = std::mem::take(&mut self.is_new);
        if !self.shown.is_empty() {
            // The editor writes the prompt again, or starts below what is there.
            let start: &[u8] = match self.is_plain {
                true if is_new => b"\r\n",
                true => b"",
                false => b"\r",
            };
            out.write_all(start).and_then(|()| out.flush())?;
        }
        let keys = Keys(self.other.as_ref());
        let typed = match self.reader.read(&prompt, &mut Nothing, &keys) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if self.prompt.is_none() {
                    // It went with the line, and what comes now follows it.
                    let text: Vec<u8> = prompt.into_iter().filter(|b| !matches!(b, 1 | 2)).collect();
                    out.write_all(&text).and_then(|()| out.flush())?;
                }
                return Err(e);
            }
            result => result?,
        };
        self.begun = None;
        if stopping().is_some() {
            let _ = io::stdout().write_all(b"\r\n");
            return Err(io::ErrorKind::Interrupted.into());
        }
        let Typed::Line(line) = typed else {
            return Ok(None);
        };
        // A blank line is not in the history. A full one has as many lines as before.
        let history = &mut self.reader.history;
        if !line.trim_ascii().is_empty() && history.limit() != Some(0) {
            if !keeps {
                history.remove(history.len() - 1);
            } else if let Some(name) = &self.history {
                file::append(name, &[&line[..], b"\n"].concat())?;
            }
        }
        Ok(Some(line))
    }
    /// Read the rest of a line that nobody may see, and that no history gets. What is left of a
    /// paste comes first.
    fn secret(&mut self, mut line: Vec<u8>) -> io::Result<Option<Vec<u8>>> {
        let special = |index: usize| {
            Some(self.modes.c_cc[index]).filter(|&b| b != bu_sys::screen::DISABLED)
        };
        let [erase, kill, end] = [cc::VERASE, cc::VKILL, cc::VEOF].map(special);
        let ahead = self.reader.editor.take_queue();
        let mut ahead = &ahead[..];
        let done = loop {
            let marked = |text: &'_ [u8]| text.starts_with(PASTE) || text.starts_with(PASTE_END);
            while marked(ahead) {
                ahead = &ahead[PASTE.len()..];
            }
            if ahead.is_empty() && !Keys(self.other.as_ref()).waits() {
                self.hidden = Some(line);
                return Err(io::ErrorKind::WouldBlock.into());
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
        is_new: false,
        sent: Vec::new(),
        since: None,
        // Where nobody listens to the other side, there is nothing to wait for.
        has_said: !way.writing,
        is_ahead: true,
        hidden: None,
        begun: None,
        other: None,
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
        assert_eq!(as_prompt(b"50%\rname:\x07 ", true), b"name: ");
        let colored = b"\x1b[1;32mok\x1b[m> \x1b[K";
        assert_eq!(as_prompt(colored, true), b"\x01\x1b[1;32m\x02ok\x01\x1b[m\x02> ");
        assert_eq!(as_prompt(colored, false), b"ok> ");
        assert_eq!(as_prompt(b"a\x1b[1", true), b"a");
    }
}
