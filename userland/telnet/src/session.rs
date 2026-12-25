//! The state of a connection: what the server sends, and what goes to it.
use crate::{
    environ::Environ,
    keys::{self, Keys},
    options::*,
    trace::Trace,
};
use bu_sys::Termios;
use std::io;

/// Bits of the mode of linemode (RFC 1184, section 2.2).
pub const EDIT: u8 = 1;
pub const TRAP: u8 = 2;
const ACK: u8 = 4;
pub const TABS: u8 = 8;
pub const LITERAL: u8 = 16;

/// No option that we know has more to say, apart from a long list of variables.
const LONGEST: usize = 64 * 1024;

#[derive(Default)]
enum Reading {
    #[default]
    Text,
    Command,
    Option(u8),
    Sub,
    SubCommand,
}

/// Where the special characters come from.
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Local,
    Remote,
    RemoteDefaults,
}

pub struct Toggles {
    pub flush: bool,
    pub synch: bool,
    pub login: bool,
    pub skip: bool,
    pub newline: bool,
    pub map: bool,
    pub local: bool,
    pub debug: bool,
}

/// How the terminal has to work.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Mode {
    pub edit: bool,
    pub trap: bool,
    pub echo: bool,
    pub tabs: bool,
    pub literal: bool,
    /// The keys that stop and start the output, and whether any key starts it.
    pub flow: bool,
    pub any: bool,
    /// The output goes to the terminal as it is.
    pub plain: bool,
}

/// What a user asks for with a key.
#[derive(Debug, PartialEq)]
pub enum Wish {
    Prompt,
    Leave,
    Suspend,
}

pub struct Session {
    pub options: Table,
    reading: Reading,
    sub: Vec<u8>,
    /// The last byte of the server was a carriage return.
    returned: bool,
    /// The mode that both sides agreed on with linemode.
    pub bits: u8,
    pub flow: bool,
    pub any: bool,
    /// The user turned the echo off, for a password.
    quiet: bool,
    /// Output is lost until the server has seen an interruption.
    pub flushing: bool,
    /// The next key is the first of a line.
    line_start: bool,
    /// The key that rlogin leaves with came.
    held: bool,
    /// A file had a carriage return, and what comes after it decides what it is.
    half: bool,
    /// The last key was a carriage return that went out as a whole end of a line, so a line
    /// feed is the rest of it.
    whole: bool,
    /// How the terminal is. A request of ours alone does not change it, so a server that says
    /// nothing about options still gets lines.
    current: Mode,
    /// Nobody has seen this connection yet.
    fresh: bool,
    pub changed: bool,
    /// For the server.
    pub out: Vec<u8>,
    /// Where the marks that overtake the rest begin in it.
    pub urgent: Vec<usize>,
    pub kind: Vec<u8>,
    pub speed: u32,
    pub size: Option<(u16, u16)>,
    pub terminal: Option<Termios>,
    pub keys: Keys,
    pub source: Source,
    pub variables: Environ,
    pub toggles: Toggles,
    pub trace: Trace,
}

impl Session {
    pub fn new(terminal: Option<Termios>, variables: Environ, kind: Vec<u8>) -> Self {
        let keep = |t: Termios| t.c_lflag & bu_sys::terminal::lflag::NOFLSH != 0;
        let mut session = Self {
            options: Table::default(),
            reading: Reading::Text,
            sub: Vec::new(),
            returned: false,
            bits: 0,
            flow: false,
            any: false,
            quiet: false,
            flushing: false,
            line_start: true,
            held: false,
            half: false,
            whole: false,
            current: Mode::default(),
            fresh: true,
            changed: true,
            out: Vec::new(),
            urgent: Vec::new(),
            kind,
            speed: 38400,
            size: None,
            keys: Keys::new(terminal.as_ref()),
            source: Source::Local,
            variables,
            toggles: Toggles {
                flush: !terminal.is_some_and(keep),
                synch: false,
                login: false,
                skip: false,
                newline: false,
                map: false,
                local: true,
                debug: false,
            },
            terminal,
            trace: Trace::default(),
        };
        session.refresh();
        session
    }
    /// Forget the last connection. What the user has set stays.
    pub fn restart(&mut self) {
        self.options = Table::default();
        self.reading = Reading::Text;
        self.sub.clear();
        self.returned = false;
        self.bits = 0;
        self.flow = false;
        self.any = false;
        self.quiet = false;
        self.flushing = false;
        self.line_start = true;
        self.held = false;
        self.half = false;
        self.whole = false;
        self.keys.restore();
        self.refresh();
        self.fresh = true;
        self.out.clear();
        self.urgent.clear();
    }

    /// Linemode, where the server takes part in it.
    pub fn linemode(&self) -> bool {
        self.options.our(LINEMODE).on
    }
    pub fn mode(&self) -> Mode {
        self.current
    }
    /// Work out how the terminal has to be now.
    pub fn refresh(&mut self) {
        self.current = self.wanted();
        self.changed = true;
    }
    /// The terminal belongs to the session from here on.
    pub fn begin(&mut self) {
        if !std::mem::take(&mut self.fresh) {
            self.refresh();
        }
        self.changed = true;
    }
    fn wanted(&self) -> Mode {
        let bit = |bit| self.linemode() && self.bits & bit != 0;
        // Without linemode, a server that does not wait for turns takes keys and not lines.
        let lines = !self.linemode() && !self.options.their(AHEAD).want;
        Mode {
            edit: lines || bit(EDIT),
            trap: lines || bit(TRAP),
            echo: !self.options.their(ECHO).want && !self.quiet,
            tabs: bit(TABS),
            literal: bit(LITERAL),
            flow: self.flow && self.options.our(FLOW).want,
            any: self.any,
            plain: self.options.their(BINARY).want,
        }
    }

    // What goes out.

    fn say(&mut self, command: u8, option: u8) -> io::Result<()> {
        self.out.extend([IAC, command, option]);
        self.trace.option("SENT", command, option)
    }
    fn say_sub(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.extend([IAC, SB]);
        self.quote(bytes);
        self.out.extend([IAC, SE]);
        self.trace.sub("SENT", bytes)
    }
    fn quote(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.out.push(byte);
            if byte == IAC {
                self.out.push(byte);
            }
        }
    }
    pub fn command(&mut self, command: u8) -> io::Result<()> {
        self.out.extend([IAC, command]);
        self.trace.command("SENT", command)
    }
    /// Ask for an option, or for its end, if that is new.
    pub fn ask(&mut self, command: u8, option: u8) -> io::Result<()> {
        let side = match command {
            WILL | WONT => &mut self.options.ours,
            _ => &mut self.options.theirs,
        };
        let state = &mut side[usize::from(option)];
        let yes = matches!(command, WILL | DO);
        if state.want == yes {
            return Ok(());
        }
        state.want = yes;
        state.asked += 1;
        self.quiet = false;
        self.say(command, option)
    }
    /// The start of a conversation with a telnet server.
    pub fn greet(&mut self, binary: [bool; 2]) -> io::Result<()> {
        if self.toggles.login {
            self.ask(WILL, AUTH)?;
        }
        self.ask(DO, AHEAD)?;
        for option in [TYPE, SIZE, SPEED, FLOW, LINEMODE, ENVIRON] {
            self.ask(WILL, option)?;
        }
        self.ask(DO, STATUS)?;
        if self.variables.value(b"DISPLAY").is_some() {
            self.ask(WILL, DISPLAY)?;
        }
        for (wanted, command) in binary.into_iter().zip([DO, WILL]) {
            if wanted {
                self.ask(command, BINARY)?;
            }
        }
        Ok(())
    }
    /// A command that makes the server throw away what it has. Its mark comes back when it
    /// has done so, and until then the terminal shows nothing.
    pub fn interrupt(&mut self, command: u8) -> io::Result<()> {
        self.command(command)?;
        if self.toggles.flush {
            self.flushing = true;
            self.say(DO, MARK)?;
        }
        if self.toggles.synch && matches!(command, IP | BRK | ABORT) {
            self.synch()?;
        }
        Ok(())
    }
    /// The data mark, ahead of the text that the server has not read yet (RFC 854).
    pub fn synch(&mut self) -> io::Result<()> {
        self.command(DM)?;
        self.urgent.push(self.out.len() - 2);
        Ok(())
    }
    pub fn quit_key(&mut self) -> io::Result<()> {
        self.interrupt(if self.linemode() { ABORT } else { BRK })
    }
    pub fn send_size(&mut self) -> io::Result<()> {
        let Some((width, height)) = self.size.filter(|_| self.options.our(SIZE).on) else {
            return Ok(());
        };
        let ([a, b], [c, d]) = (width.to_be_bytes(), height.to_be_bytes());
        self.say_sub(&[SIZE, a, b, c, d])
    }
    pub fn send_mode(&mut self) -> io::Result<()> {
        self.say_sub(&[LINEMODE, 1, self.bits])
    }
    /// Our special characters: all of them, or one.
    pub fn send_keys(&mut self, only: Option<usize>) -> io::Result<()> {
        if !self.linemode() {
            return Ok(());
        }
        let mut text = vec![LINEMODE, 3];
        for function in (1..19).filter(|&f| keys::supported(f)) {
            if only.is_none_or(|only| only == function) {
                text.extend(self.keys.triplet(function));
            }
        }
        self.say_sub(&text)
    }
    /// Ask the server for its characters: those it uses, or those it starts with.
    pub fn request_keys(&mut self, level: u8) -> io::Result<()> {
        if !self.linemode() {
            return Ok(());
        }
        self.say_sub(&[LINEMODE, 3, 0, level, 0])
    }
    pub fn request_status(&mut self) -> io::Result<()> {
        self.say_sub(&[STATUS, 1])
    }
    pub fn send_variable(&mut self, name: &[u8]) -> io::Result<()> {
        let text = [&[ENVIRON, 2][..], &self.variables.packed(name)].concat();
        self.say_sub(&text)
    }

    // What comes in.

    /// Take what the server sent, and return what the terminal gets.
    pub fn receive(&mut self, bytes: &[u8]) -> io::Result<Vec<u8>> {
        let mut text = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while let Some(&byte) = bytes.get(at) {
            match self.reading {
                Reading::Text => {}
                // Twice, it is text.
                Reading::Command if byte == IAC => {
                    self.reading = Reading::Text;
                    self.returned = false;
                    if !self.flushing {
                        text.push(IAC);
                    }
                    at += 1;
                    continue;
                }
                _ => {
                    self.negotiate(byte)?;
                    at += 1;
                    continue;
                }
            }
            let special = |&byte: &u8| matches!(byte, IAC | b'\r');
            let rest = &bytes[at..];
            let plain = rest.iter().position(special).unwrap_or(rest.len());
            let start = text.len();
            if plain > 0 {
                // A carriage return with nothing to it has a zero after it.
                let zero = usize::from(self.returned && byte == 0);
                self.returned = false;
                text.extend(&rest[zero..plain]);
                at += plain;
            } else if byte == IAC {
                self.reading = Reading::Command;
                at += 1;
            } else {
                at += 1;
                self.carriage_return(bytes.get(at), &mut text);
            }
            if self.flushing {
                text.truncate(start);
            }
        }
        Ok(text)
    }
    fn carriage_return(&mut self, next: Option<&u8>, text: &mut Vec<u8>) {
        if self.options.their(BINARY).want {
            text.push(b'\r');
            return;
        }
        // A terminal that echoes makes both ends of a line from one.
        if next == Some(&b'\n') && self.current.echo {
            return;
        }
        text.push(b'\r');
        if self.toggles.map && next != Some(&0) {
            text.push(b'\n');
        }
        self.returned = true;
    }
    fn negotiate(&mut self, byte: u8) -> io::Result<()> {
        self.reading = match std::mem::take(&mut self.reading) {
            Reading::Text => Reading::Text,
            Reading::Command => match byte {
                WILL..=DONT => Reading::Option(byte),
                SB => {
                    self.sub.clear();
                    Reading::Sub
                }
                _ => {
                    self.trace.command("RCVD", byte)?;
                    Reading::Text
                }
            },
            Reading::Option(command) => {
                self.heard(command, byte)?;
                Reading::Text
            }
            Reading::Sub if byte == IAC => Reading::SubCommand,
            Reading::SubCommand if byte != IAC => {
                self.heard_sub()?;
                // A command that comes too early ends it as well.
                self.reading = Reading::Command;
                return match byte {
                    SE => {
                        self.reading = Reading::Text;
                        Ok(())
                    }
                    _ => self.negotiate(byte),
                };
            }
            Reading::Sub | Reading::SubCommand => {
                if self.sub.len() < LONGEST {
                    self.sub.push(byte);
                }
                Reading::Sub
            }
        };
        Ok(())
    }
    fn heard(&mut self, command: u8, option: u8) -> io::Result<()> {
        self.trace.option("RCVD", command, option)?;
        if option == MARK {
            // It says that the server is here, and starts nothing (RFC 860).
            return match command {
                DO => self.say(WILL, MARK),
                DONT => Ok(()),
                _ => {
                    self.flushing = false;
                    Ok(())
                }
            };
        }
        let ours = matches!(command, DO | DONT);
        let allowed = if ours {
            match option {
                DISPLAY => self.variables.value(b"DISPLAY").is_some(),
                AUTH => self.toggles.login,
                BINARY | AHEAD | TYPE | SIZE | SPEED | FLOW | LINEMODE | ENVIRON => true,
                _ => false,
            }
        } else {
            matches!(option, BINARY | ECHO | AHEAD | STATUS | AUTH)
        };
        let yes = matches!(command, DO | WILL);
        let side = if ours {
            &mut self.options.ours
        } else {
            &mut self.options.theirs
        };
        let heard = side[usize::from(option)].heard(yes, allowed);
        let answer = match (ours, yes && heard != Heard::Refuse) {
            (true, true) => WILL,
            (true, false) => WONT,
            (false, true) => DO,
            (false, false) => DONT,
        };
        match heard {
            Heard::Nothing => return Ok(()),
            Heard::Refuse => return self.say(answer, option),
            Heard::Began => {}
            Heard::Changed { reply } => {
                self.quiet = false;
                self.refresh();
                if reply {
                    self.say(answer, option)?;
                }
            }
        }
        match (ours, option) {
            (true, SIZE) if yes => self.send_size(),
            (true, FLOW) => {
                self.flow = yes;
                self.any = false;
                self.refresh();
                Ok(())
            }
            (true, LINEMODE) => {
                self.bits = 0;
                self.refresh();
                if !yes {
                    return Ok(());
                }
                self.send_keys(None)?;
                self.say(DO, AHEAD)
            }
            _ => Ok(()),
        }
    }
    fn heard_sub(&mut self) -> io::Result<()> {
        let sub = std::mem::take(&mut self.sub);
        self.trace.sub("RCVD", &sub)?;
        let Some((&option, rest)) = sub.split_first() else {
            return Ok(());
        };
        if !self.options.our(option).want {
            return Ok(());
        }
        match (option, rest) {
            (TYPE, [1, ..]) => {
                let kind = [&[TYPE, 0][..], &self.kind].concat();
                self.say_sub(&kind)
            }
            (SPEED, [1, ..]) => {
                let text = format!("{0},{0}", self.speed);
                self.say_sub(&[&[SPEED, 0], text.as_bytes()].concat())
            }
            (DISPLAY, [1, ..]) => {
                let name = self.variables.value(b"DISPLAY").unwrap_or_default();
                let text = [&[DISPLAY, 0], name].concat();
                self.say_sub(&text)
            }
            (ENVIRON, [1, request @ ..]) => {
                let text = [&[ENVIRON, 0][..], &self.variables.answer(request)].concat();
                self.say_sub(&text)
            }
            // Of the methods, only the one without a proof is here (RFC 2941).
            (AUTH, [1, ..]) => self.say_sub(&[AUTH, 0, 0, 0]),
            (FLOW, [command @ 0..=3, ..]) => {
                match command {
                    0 | 1 => self.flow = *command == 1,
                    _ => self.any = *command == 2,
                }
                self.refresh();
                Ok(())
            }
            (LINEMODE, [1, mode, ..]) => self.heard_mode(*mode),
            (LINEMODE, [3, keys @ ..]) => self.heard_keys(keys),
            // The server would tell which characters end a line. Ours all go at once, or
            // with their line.
            (LINEMODE, [DO, 2, ..]) => self.say_sub(&[LINEMODE, WONT, 2]),
            (LINEMODE, [WILL, 2, ..]) => self.say_sub(&[LINEMODE, DONT, 2]),
            _ => Ok(()),
        }
    }
    fn heard_mode(&mut self, mode: u8) -> io::Result<()> {
        let known = mode & (EDIT | TRAP | TABS | LITERAL);
        if mode & ACK != 0 || known == self.bits {
            return Ok(());
        }
        self.bits = known;
        self.refresh();
        self.say_sub(&[LINEMODE, 1, known | ACK])
    }
    fn heard_keys(&mut self, list: &[u8]) -> io::Result<()> {
        let mut answer = vec![LINEMODE, 3];
        for triplet in list.chunks_exact(3) {
            let [function, flags, value] = [triplet[0], triplet[1], triplet[2]];
            let at = usize::from(function);
            if !keys::supported(at) {
                // Number 0 asks for all of ours, which the server has.
                if function != 0 && flags & keys::ACK == 0 {
                    answer.extend([function, keys::UNSUPPORTED, 0]);
                }
                continue;
            }
            if flags & keys::LEVEL == keys::DEFAULT {
                answer.extend(self.keys.triplet(at));
                continue;
            }
            let old = self.keys.triplet(at);
            let value = match flags & keys::LEVEL {
                keys::UNSUPPORTED => 0,
                _ => value,
            };
            self.keys.functions[at] = keys::Key {
                value,
                // What our key flushes stays ours to say.
                flags: flags & keys::LEVEL | old[1] & !keys::LEVEL,
            };
            if at == keys::THERE {
                self.keys.there = value != 0;
            }
            let same = old[2] == value && (old[1] ^ flags) & keys::LEVEL == 0;
            if !same {
                self.refresh();
            }
            if !same && flags & keys::ACK == 0 {
                answer.extend([function, flags | keys::ACK, value]);
            }
        }
        if answer.len() > 2 {
            self.say_sub(&answer)?;
        }
        Ok(())
    }

    // What the user types.

    /// Take keys until one of them is for telnet itself, and tell how many that were.
    pub fn typed(&mut self, bytes: &[u8]) -> io::Result<(usize, Option<Wish>)> {
        let mode = self.mode();
        let local = mode.edit || mode.trap;
        let plain = self.plain_keys();
        // The lines of a file can end as those of the network do. A terminal makes one key of
        // both.
        let file = mode.edit && self.terminal.is_none();
        let mut at = 0;
        if self.half && !bytes.is_empty() {
            self.half = false;
            at = self.end_line(bytes.first());
        } else if self.whole && !bytes.is_empty() {
            self.whole = false;
            at = usize::from(bytes[0] == b'\n');
        }
        while let Some(&byte) = bytes.get(at) {
            let rest = &bytes[at..];
            let run = rest
                .iter()
                .take_while(|&&byte| plain[usize::from(byte)])
                .count();
            if run > 0 {
                self.out.extend(&rest[..run]);
                self.line_start = false;
                at += run;
                continue;
            }
            at += 1;
            if self.keys.rlogin != 0 {
                if std::mem::take(&mut self.held) {
                    match byte {
                        b'.' => return Ok((at, Some(Wish::Leave))),
                        26 => return Ok((at, Some(Wish::Suspend))),
                        _ if byte == self.keys.escape => return Ok((at, Some(Wish::Prompt))),
                        _ if byte == self.keys.rlogin => {}
                        _ => self.quote(&[self.keys.rlogin]),
                    }
                    self.line_start = false;
                } else if self.line_start && byte == self.keys.rlogin {
                    self.held = true;
                    continue;
                }
            } else if self.keys.escape != 0 && byte == self.keys.escape {
                // Twice, it is a key as any other.
                if bytes.get(at) != Some(&byte) {
                    return Ok((at, Some(Wish::Prompt)));
                }
                at += 1;
                self.quote(&[byte]);
                continue;
            }
            self.line_start = matches!(byte, b'\r' | b'\n');
            if local && self.special(byte)? {
                continue;
            }
            let binary = self.options.our(BINARY).want;
            match byte {
                b'\n' if mode.edit && !binary => self.out.extend(b"\r\n"),
                b'\r' if !binary && file && at == bytes.len() => {
                    // CR LF either way needs no wait for the next key.
                    self.whole = self.toggles.newline;
                    self.half = !self.whole;
                    if self.whole {
                        self.end_line(None);
                    }
                }
                b'\r' if !binary => at += self.end_line(bytes.get(at).filter(|_| file)),
                _ => self.quote(&[byte]),
            }
        }
        Ok((at, None))
    }
    /// Send a carriage return, and tell whether that was the end of a line with the next byte.
    fn end_line(&mut self, next: Option<&u8>) -> usize {
        let both = next == Some(&b'\n');
        let second = if both || self.toggles.newline {
            b'\n'
        } else {
            0
        };
        self.out.extend([b'\r', second]);
        usize::from(both)
    }
    /// No key comes after the last ones.
    pub fn finish_keys(&mut self) {
        if std::mem::take(&mut self.half) {
            self.end_line(None);
        }
    }
    /// The keys that go to the server as they are, wherever they come.
    fn plain_keys(&self) -> [bool; 256] {
        let mut plain = [self.keys.rlogin == 0; 256];
        let keys = [IAC, b'\r', b'\n', self.keys.escape, self.keys.echo];
        let functions = self.keys.functions.iter().map(|key| key.value);
        for byte in keys.into_iter().chain(functions) {
            plain[usize::from(byte)] = false;
        }
        plain
    }
    /// The key for the end came at the start of a line, where a terminal keeps it.
    pub fn end_key(&mut self) -> io::Result<()> {
        // A server that has not refused linemode takes it as well.
        if self.options.our(LINEMODE).want {
            return self.command(EOF);
        }
        let key = self.keys.functions[keys::END].value;
        self.quote(&[key]);
        Ok(())
    }
    /// The keys that mean something in a mode with lines.
    fn special(&mut self, byte: u8) -> io::Result<bool> {
        let linemode = self.linemode();
        if !linemode && byte != 0 && byte == self.keys.echo {
            self.quiet = !self.quiet;
            self.current.echo = !self.quiet && !self.options.their(ECHO).want;
            self.changed = true;
            return Ok(true);
        }
        let is = |function| self.keys.is(function, byte);
        if is(keys::INTERRUPT) {
            self.interrupt(IP)?;
        } else if is(keys::QUIT) {
            self.quit_key()?;
        } else if is(keys::SUSPEND) {
            self.interrupt(SUSP)?;
        } else if is(keys::OUTPUT) {
            self.interrupt(AO)?;
        } else if is(keys::END) && linemode && self.bits & EDIT == 0 {
            self.command(EOF)?;
        } else if is(keys::THERE) && self.keys.there {
            self.command(AYT)?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
