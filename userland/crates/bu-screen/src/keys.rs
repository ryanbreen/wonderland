use super::{columns, Event, Terminal};
use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Byte(u8),
    Escape,
    Enter,
    Backspace,
    Delete,
    Insert,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u8),
    /// A key with modifiers: Shift 1, Alt 2, Control 4, and Super 8.
    Modified(Box<Key>, u8),
    Paste(Vec<u8>),
    /// The bytes of a key that is not in the table, or of a report, from a `Decoder::whole` alone.
    Unknown(Vec<u8>),
}
#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    Resize,
    Suspend,
    Signal(i32),
    Eof,
    Timeout,
}

// XTerm Control Sequences: DECCKM (CSI/SS3), editing keypad, DECSET 2004.
const START: &[u8] = b"\x1b[200~";
pub const PASTE_END: &[u8] = b"\x1b[201~";
/// The end of a paste can be lost on the way. Then Ctrl-C ends it, if nothing else comes for this
/// long before it and after it. A paste can have the same byte in its text, and a slow line can
/// stop next to it, but the bytes around it do not both stay away: what follows the byte shows
/// that it is text.
const INTERRUPT: u8 = 3;
const PAUSE: Duration = Duration::from_secs(1);
/// A paste that is longer than this comes in parts.
const MOST_PASTE: usize = 1 << 16;
const KEYS: &[(&[u8], Key)] = &[
    (b"\x1b[A", Key::Up),
    (b"\x1b[B", Key::Down),
    (b"\x1b[C", Key::Right),
    (b"\x1b[D", Key::Left),
    (b"\x1bOA", Key::Up),
    (b"\x1bOB", Key::Down),
    (b"\x1bOC", Key::Right),
    (b"\x1bOD", Key::Left),
    (b"\x1b[H", Key::Home),
    (b"\x1b[F", Key::End),
    (b"\x1bOH", Key::Home),
    (b"\x1bOF", Key::End),
    // The Enter of a keypad in its application mode.
    (b"\x1bOM", Key::Enter),
    (b"\x1bOP", Key::Function(1)),
    (b"\x1bOQ", Key::Function(2)),
    // The Linux console: console_codes(4) and infocmp linux, kf1 to kf5.
    (b"\x1b[[A", Key::Function(1)),
    (b"\x1b[[B", Key::Function(2)),
    (b"\x1b[[C", Key::Function(3)),
    (b"\x1b[[D", Key::Function(4)),
    (b"\x1b[[E", Key::Function(5)),
    (b"\x1bOR", Key::Function(3)),
    (b"\x1bOS", Key::Function(4)),
    (b"\x1b[1~", Key::Home),
    (b"\x1b[2~", Key::Insert),
    (b"\x1b[3~", Key::Delete),
    (b"\x1b[4~", Key::End),
    (b"\x1b[5~", Key::PageUp),
    (b"\x1b[6~", Key::PageDown),
    (b"\x1b[7~", Key::Home),
    (b"\x1b[8~", Key::End),
    (b"\x1b[15~", Key::Function(5)),
    (b"\x1b[17~", Key::Function(6)),
    (b"\x1b[18~", Key::Function(7)),
    (b"\x1b[19~", Key::Function(8)),
    (b"\x1b[20~", Key::Function(9)),
    (b"\x1b[21~", Key::Function(10)),
    (b"\x1b[23~", Key::Function(11)),
    (b"\x1b[24~", Key::Function(12)),
];

fn fold_enter(k: Key) -> Key {
    if k == Key::Byte(10) {
        Key::Enter
    } else {
        k
    }
}
fn byte_key(byte: u8) -> Key {
    match byte {
        27 => Key::Escape,
        8 | 127 => Key::Backspace,
        b'\n' | b'\r' => Key::Enter,
        b => Key::Byte(b),
    }
}

// XTerm Control Sequences, PC-style function keys. Modified keys insert
// ";modifier" before the final byte, with parameter 1 for CSI letters.
// bcapture --linux infocmp -1 -x xterm-256color also gives kcbt (Shift-Tab).
fn modified(bytes: &[u8]) -> Option<(Key, usize)> {
    let body = bytes.strip_prefix(b"\x1b[")?;
    if body.starts_with(b"Z") {
        return Some((Key::Modified(Box::new(Key::Byte(b'\t')), 1), 3));
    }
    // Breenix's console adds Super, CSI byte;modifier u, and :2.
    // Each repeat is one more occurrence of the same key.
    let split = body.iter().take(4).position(|&b| b == b';')?;
    let (modifier, tail) = match &body[split + 1..] {
        [b'1', digit @ b'0'..=b'6', tail @ ..] => (10 + (digit - b'0'), tail),
        [digit @ b'2'..=b'9', tail @ ..] => (digit - b'0', tail),
        _ => return None,
    };
    let tail = tail.strip_prefix(b":2").unwrap_or(tail);
    let end = *tail.first()?;
    let code = &body[..split];
    let key = if end == b'u' {
        byte_key(std::str::from_utf8(code).ok()?.parse().ok()?)
    } else {
        let (_, key) = KEYS.iter().find(|(sequence, _)| {
            sequence.last() == Some(&end)
                && if end == b'~' {
                    &sequence[2..sequence.len() - 1] == code
                } else {
                    code == b"1"
                }
        })?;
        key.clone()
    };
    Some((
        Key::Modified(Box::new(key), modifier - 1),
        bytes.len() - tail.len() + 1,
    ))
}

fn modified_prefix(body: &[u8]) -> bool {
    // The longest first parameter is a decimal byte (§5.5).
    let n = body
        .iter()
        .take(4)
        .take_while(|b| b.is_ascii_digit())
        .count();
    if !(1..=3).contains(&n) {
        return false;
    }
    matches!(&body[n..], [] | [b';'] | [b';', b'1'])
        || matches!(&body[n..],
            [b';', b'2'..=b'9', rest @ ..] | [b';', b'1', b'0'..=b'6', rest @ ..]
            if matches!(rest, [] | b":" | b":2"))
}

/// How the answer to `ESC ] 11 ; ?` starts. A decoder that is whole gives it as unknown.
pub const BACKGROUND: &[u8] = b"\x1b]11;";

/// How the bytes of a key start, whether or not it is in the table.
enum Sequence {
    /// A sequence of this many bytes.
    Ended(usize),
    Unfinished,
    /// Escape, and what was typed after it.
    No,
}
// ECMA-48, 5.4: parameters, and then a final byte. An SS3 of a keypad has one letter, and the
// Linux console sends CSI [ and a letter for F1 to F5.
fn sequence(bytes: &[u8]) -> Sequence {
    let (body, parameters) = match bytes {
        [27, b'[', b'[', rest @ ..] => {
            return if rest.is_empty() {
                Sequence::Unfinished
            } else {
                Sequence::Ended(4)
            }
        }
        // The oldest mouse report: a button, a column, and a row (XTerm Control Sequences).
        [27, b'[', b'M', rest @ ..] => {
            // None of the three is below 32, so an Escape there starts another key.
            return match rest.iter().take(3).position(|&b| b == 27) {
                Some(at) => Sequence::Ended(3 + at),
                None if rest.len() < 3 => Sequence::Unfinished,
                None => Sequence::Ended(6),
            };
        }
        [27, b'[', body @ ..] => (body, b' '..=b'?'),
        [27, b'O', body @ ..] => (body, b'0'..=b'9'),
        // What the background of the terminal is, up to BEL or ESC \.
        _ if bytes.starts_with(BACKGROUND) => {
            let end = bytes[1..].iter().position(|b| matches!(b, 7 | 27));
            return match end.map(|at| (at + 2, bytes[at + 1])) {
                Some((len, 27)) if bytes.len() == len => Sequence::Unfinished,
                Some((len, 27)) if bytes[len] == b'\\' => Sequence::Ended(len + 1),
                // Another key came before its end.
                Some((len, 27)) => Sequence::Ended(len - 1),
                Some((len, _)) => Sequence::Ended(len),
                None => Sequence::Unfinished,
            };
        }
        _ => return Sequence::No,
    };
    let n = body.iter().take_while(|b| parameters.contains(b)).count();
    match body.get(n) {
        None => Sequence::Unfinished,
        Some(b'A'..=b'Z' | b'a'..=b'z') => Sequence::Ended(2 + n + 1),
        Some(b'@'..=b'~') if bytes[1] == b'[' => Sequence::Ended(2 + n + 1),
        // Another key came before its end.
        Some(_) if n > 0 => Sequence::Ended(2 + n),
        Some(_) => Sequence::No,
    }
}

#[derive(Default)]
pub struct Decoder {
    pending: Vec<u8>,
    scanned: usize,
    since: Option<Instant>,
    /// When the last byte came.
    last: Option<Instant>,
    /// Whether the start of a paste was taken, and not yet its end.
    pasting: bool,
    /// How many of the last bytes that wait are Ctrl-C, typed in a paste after a pause.
    interrupts: usize,
    whole: bool,
    /// Whether Escape, O, and a letter of no key are one sequence too.
    keypad: bool,
    /// Whether a long paste stays one key, and a report waits for its end however long it takes.
    joins: bool,
    /// How long the parts of a key can be apart, if not as long as usual.
    pub key_time: Option<Duration>,
    /// Which of the bytes of Backspace is Delete here.
    pub delete: Option<u8>,
}
impl Decoder {
    /// A decoder that gives a key that it does not know as `Key::Unknown`, and not as Escape
    /// and text. It is for programs where each character is a command or goes into a file.
    pub fn whole() -> Self {
        Self {
            whole: true,
            keypad: true,
            ..Self::default()
        }
    }
    /// The same for CSI sequences alone, for an editor where Escape, O, and a text can come so
    /// fast that they look like a key. A paste of any length is one key, because it is one
    /// command there: a second part would go to another place than the end of the first.
    pub fn whole_csi() -> Self {
        Self {
            whole: true,
            joins: true,
            ..Self::default()
        }
    }
    pub fn push(&mut self, bytes: &[u8]) {
        self.push_at(bytes, Instant::now())
    }
    fn push_at(&mut self, bytes: &[u8], now: Instant) {
        if bytes.is_empty() {
            return;
        }
        let last = self.last.replace(now);
        let paused = last.is_some_and(|last| now.duration_since(last) >= PAUSE);
        let typed = self.in_paste() && bytes.iter().all(|&b| b == INTERRUPT);
        if typed && (paused || self.interrupts > 0) {
            self.interrupts += bytes.len();
        } else {
            self.interrupts = 0;
        }
        self.pending.extend_from_slice(bytes);
        // With no byte waiting, the clock starts at the next one.
        self.since.get_or_insert(now);
    }
    /// The same, but these come before the bytes that wait.
    pub fn push_front(&mut self, bytes: &[u8]) {
        let typed = std::mem::replace(&mut self.pending, bytes.to_vec());
        self.interrupts = 0;
        self.push(&typed);
    }
    /// How many bytes at the end may be a Ctrl-C that ends a paste, and no text of it. What comes
    /// next says so.
    pub fn interrupts(&self) -> usize {
        self.interrupts
    }
    /// How long to wait for the next byte until `end_paste`, if that can happen.
    pub fn quiet(&self) -> Duration {
        self.quiet_at(Instant::now())
    }
    fn quiet_at(&self, now: Instant) -> Duration {
        let lull = self.lull_at(now).filter(|_| self.interrupts > 0);
        lull.unwrap_or(Duration::MAX)
    }
    /// While a paste goes on, how long until nothing has come for so long that a Ctrl-C would
    /// end it. From zero on is the time to say so.
    pub fn lull(&self) -> Option<Duration> {
        self.lull_at(Instant::now())
    }
    fn lull_at(&self, now: Instant) -> Option<Duration> {
        let last = self.last.filter(|_| self.in_paste())?;
        Some(PAUSE.saturating_sub(now.duration_since(last)))
    }
    /// The terminal had nothing for as long as `quiet` said. The paste ends in front of Ctrl-C,
    /// which has done its work and is no key: a command that it gave up could lose the text.
    pub fn end_paste(&mut self) -> Option<Key> {
        let len = self.pending.len() - std::mem::take(&mut self.interrupts);
        self.pending.truncate(len);
        self.pending.extend_from_slice(PASTE_END);
        self.take_distinct_lf(false)
    }
    /// Whether bytes wait for the rest of a key, which may not come. The text
    /// of a paste does not count, and what has surely begun does not either.
    pub fn is_waiting(&self) -> bool {
        !self.pending.is_empty() && !self.in_paste() && !self.has_begun()
    }
    /// Whether a report has begun for an editor, which nobody types: CSI and a parameter, the
    /// oldest report of a mouse, or the color of the background. No pause makes commands of the
    /// bytes that follow, so its end is waited for.
    fn has_begun(&self) -> bool {
        self.joins
            && (matches!(self.pending[..], [27, b'[', b'M' | b'0'..=b'?', ..])
                || self.pending.starts_with(BACKGROUND))
            && matches!(sequence(&self.pending), Sequence::Unfinished)
    }
    /// Whether a paste has begun and not ended.
    pub fn in_paste(&self) -> bool {
        self.pasting || self.pending.starts_with(START)
    }
    /// The text of a paste up to its end, or a part of it if that is long and may come in parts.
    fn paste(&mut self) -> Option<Key> {
        let rest = &self.pending[self.scanned..];
        let end = rest.windows(PASTE_END.len()).position(|s| s == PASTE_END);
        let (len, marker) = match end {
            Some(at) => (self.scanned + at, PASTE_END.len()),
            None if self.interrupts > 0 => return None,
            None => {
                // The last bytes can be the start of the end marker.
                self.scanned = self.pending.len().saturating_sub(PASTE_END.len() - 1);
                if self.joins || self.scanned < MOST_PASTE {
                    return None;
                }
                // A part does not split a character.
                let starts = |&at: &usize| self.pending[at] & 0xc0 != 0x80;
                let near = (self.scanned - 3..=self.scanned).rev().find(starts);
                (near.unwrap_or(self.scanned), 0)
            }
        };
        self.pasting = end.is_none();
        self.scanned = 0;
        self.since = None;
        let text = self.pending.drain(..len + marker).take(len).collect();
        Some(Key::Paste(text))
    }
    /// Expiration disambiguates a literal Escape. Paste waits for its end marker.
    pub fn take(&mut self, expired: bool) -> Option<Key> {
        self.take_distinct_lf(expired).map(fold_enter)
    }
    pub fn take_distinct_lf(&mut self, expired: bool) -> Option<Key> {
        if !self.pasting && self.in_paste() {
            self.pending.drain(..START.len());
            self.pasting = true;
        }
        if self.pasting {
            return self.paste();
        }
        let first = *self.pending.first()?;
        let unknown = if self.whole && (self.keypad || !self.pending.starts_with(b"\x1bO")) {
            sequence(&self.pending)
        } else {
            Sequence::No
        };
        let (key, len) =
            if let Some((seq, key)) = KEYS.iter().find(|(s, _)| self.pending.starts_with(s)) {
                (key.clone(), seq.len())
            } else if let Some(event) = modified(&self.pending) {
                event
            } else if let Sequence::Ended(len) = unknown {
                (Key::Unknown(self.pending[..len].to_vec()), len)
            } else if self.has_begun()
                || !expired
                    && (matches!(unknown, Sequence::Unfinished)
                        || START.starts_with(&self.pending)
                        || self.whole && BACKGROUND.starts_with(&self.pending)
                        || self
                            .pending
                            .strip_prefix(b"\x1b[")
                            .is_some_and(modified_prefix)
                        || KEYS.iter().any(|(s, _)| s.starts_with(&self.pending)))
            {
                return None;
            } else if matches!(unknown, Sequence::Unfinished) && self.pending.len() > 2 {
                // The rest did not come.
                (Key::Unknown(self.pending.clone()), self.pending.len())
            } else {
                (
                    if first == 10 {
                        Key::Byte(10)
                    } else if self.delete == Some(first) {
                        Key::Delete
                    } else {
                        byte_key(first)
                    },
                    1,
                )
            };
        self.pending.drain(..len);
        self.since = None;
        Some(key)
    }

    pub fn read(&mut self, tty: &mut Terminal, timeout: Duration) -> io::Result<Input> {
        Ok(match self.read_distinct_lf(tty, timeout)? {
            Input::Key(k) => Input::Key(fold_enter(k)),
            other => other,
        })
    }
    pub fn read_distinct_lf(&mut self, tty: &mut Terminal, timeout: Duration) -> io::Result<Input> {
        // Local policy: allow 50 ms between Escape and the completed key.
        let key_time = self.key_time.unwrap_or(Duration::from_millis(50));
        let start = Instant::now();
        loop {
            // A report that has begun is waited for, but no longer than the caller has time.
            let is_key = !self.in_paste() && !self.has_begun();
            let escape = if self.pending.first() == Some(&27) && is_key {
                key_time.saturating_sub(self.since.get_or_insert_with(Instant::now).elapsed())
            } else {
                Duration::MAX
            };
            if let Some(key) = self.take_distinct_lf(escape.is_zero()) {
                return Ok(Input::Key(key));
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            let quiet = self.quiet();
            match tty.wait(remaining.min(escape).min(quiet))? {
                Event::Key(b) => self.push(&[b]),
                Event::Timeout if quiet <= remaining => {
                    if let Some(key) = self.end_paste() {
                        return Ok(Input::Key(key));
                    }
                }
                Event::Timeout if escape <= remaining => continue,
                Event::Timeout => return Ok(Input::Timeout),
                Event::Resize => return Ok(Input::Resize),
                Event::Suspend => return Ok(Input::Suspend),
                Event::Signal(n) => {
                    // Where the terminal makes a signal of Ctrl-C, that ends a paste too.
                    if self.in_paste() {
                        *self = Self {
                            whole: self.whole,
                            keypad: self.keypad,
                            joins: self.joins,
                            key_time: self.key_time,
                            ..Self::default()
                        };
                    }
                    return Ok(Input::Signal(n));
                }
                Event::Eof if self.in_paste() => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "incomplete paste",
                    ))
                }
                Event::Eof => {
                    return Ok(self.take_distinct_lf(true).map_or(Input::Eof, Input::Key))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_about_the_background_is_one_key() {
        for end in [&b"\x07"[..], b"\x1b\\"] {
            let answer = [BACKGROUND, b"rgb:1c1c/1c1c/1c1c", end].concat();
            let mut keys = Decoder::whole_csi();
            keys.push(&answer[..answer.len() - 1]);
            assert_eq!(keys.take(false), None);
            keys.push(&answer[answer.len() - 1..]);
            keys.push(b"x");
            assert_eq!(keys.take(false), Some(Key::Unknown(answer)));
            assert_eq!(keys.take(false), Some(Key::Byte(b'x')));
        }
    }

    #[test]
    fn no_pause_makes_commands_of_a_report() {
        for report in [
            &b"\x1b[Mddd"[..],
            b"\x1b[<0;12;7M",
            b"\x1b[0;12;7M",
            b"\x1b]11;rgb:dddd/0/0\x07",
        ] {
            // Up to here it can be Escape, and what was typed after it.
            let clear = if report[1] == b']' { 5 } else { 3 };
            for cut in clear..report.len() {
                let mut keys = Decoder::whole_csi();
                keys.push(&report[..cut]);
                assert_eq!(keys.take(true), None);
                assert!(!keys.is_waiting());
                keys.push(&report[cut..]);
                keys.push(b"x");
                assert_eq!(keys.take(false), Some(Key::Unknown(report.to_vec())));
                assert_eq!(keys.take(false), Some(Key::Byte(b'x')));
                // Where the rest is lost, the next key that starts with Escape ends it.
                keys.push(&report[..cut]);
                keys.push(b"\x1b[A");
                assert_eq!(keys.take(true), Some(Key::Unknown(report[..cut].to_vec())));
                assert_eq!(keys.take(true), Some(Key::Up));
            }
        }
    }

    #[test]
    fn ctrl_c_ends_a_paste_whose_end_is_lost() {
        for (mut keys, most) in [
            (Decoder::whole(), MOST_PASTE),
            (Decoder::whole_csi(), usize::MAX),
        ] {
            let mut now = Instant::now();
            keys.push_at(START, now);
            // One in the text has bytes on one side at least, however slow the line is.
            for pause in [Duration::ZERO, PAUSE] {
                keys.push_at(b"a\n", now);
                assert_eq!(keys.quiet_at(now), Duration::MAX);
                now += pause;
                keys.push_at(&[INTERRUPT], now);
                let waits = if pause == PAUSE { PAUSE } else { Duration::MAX };
                assert_eq!(keys.quiet_at(now), waits);
                now += PAUSE / 2;
                let waits = if pause == PAUSE { PAUSE / 2 } else { waits };
                assert_eq!(keys.quiet_at(now), waits);
                assert_eq!(keys.take(true), None);
            }
            // The time counts from the last byte, however long the paste goes on. From then on,
            // and not before, a Ctrl-C is no text.
            for byte in b"dd\x1b" {
                now += PAUSE / 3;
                assert_ne!(keys.lull_at(now), Some(Duration::ZERO));
                keys.push_at(&[*byte], now);
                assert_eq!(keys.lull_at(now), Some(PAUSE));
            }
            assert_eq!(keys.quiet_at(now + PAUSE), Duration::MAX);
            assert_eq!(keys.take(true), None);
            now += PAUSE;
            assert_eq!(keys.lull_at(now), Some(Duration::ZERO));
            // More than one is as good as one, and none of them is a key.
            keys.push_at(&[INTERRUPT], now);
            now += PAUSE / 2;
            keys.push_at(&[INTERRUPT; 9], now);
            assert_eq!(keys.interrupts(), 10);
            assert_eq!(keys.take(true), None);
            assert_eq!(keys.quiet_at(now + PAUSE), Duration::ZERO);
            let text = b"a\n\x03a\n\x03dd\x1b".to_vec();
            assert_eq!(keys.end_paste(), Some(Key::Paste(text)));
            assert_eq!(keys.take(true), None);
            assert_eq!(keys.lull_at(now + PAUSE), None);
            keys.push_at(&[INTERRUPT], now + PAUSE);
            assert_eq!(keys.take(false), Some(Key::Byte(INTERRUPT)));
            // The same behind a part that was taken already.
            keys.push_at(START, now);
            keys.push_at(&[b'a'; MOST_PASTE + 10], now);
            assert_eq!(keys.take(false).is_some(), most == MOST_PASTE);
            keys.push_at(&[INTERRUPT; 9], now + PAUSE);
            assert_eq!(keys.take(false), None);
            let left = if most == MOST_PASTE {
                PASTE_END.len() - 1
            } else {
                MOST_PASTE + 10
            };
            assert_eq!(keys.end_paste(), Some(Key::Paste(vec![b'a'; left])));
            assert!(!keys.in_paste());
        }
    }
}

#[derive(Default)]
pub struct Prompt {
    line: Vec<u8>,
    cursor: usize,
    history: Vec<Vec<u8>>,
    draft: Vec<u8>,
    index: usize,
}
impl Prompt {
    pub fn line(&self) -> &[u8] {
        &self.line
    }
    pub fn before_cursor(&self) -> &[u8] {
        &self.line[..self.cursor]
    }
    /// Drop the line, and keep the history.
    pub fn clear(&mut self) {
        self.line.clear();
        self.draft.clear();
        self.cursor = 0;
        self.index = self.history.len();
    }
    pub fn column(&self) -> usize {
        columns(&self.line[..self.cursor])
    }
    fn previous(&self) -> usize {
        self.cursor
            - bu_locale::units(&self.line[..self.cursor])
                .last()
                .map_or(0, |(_, b)| b.len())
    }
    fn next(&self) -> usize {
        self.cursor
            + bu_locale::units(&self.line[self.cursor..])
                .next()
                .map_or(0, |(_, b)| b.len())
    }
    /// Enter commits a line. The caller handles Escape, interrupts and redraw.
    pub fn edit(&mut self, key: Key) -> Option<Vec<u8>> {
        match key {
            Key::Enter => {
                let line = std::mem::take(&mut self.line);
                if !line.is_empty() && self.history.last() != Some(&line) {
                    self.history.push(line.clone());
                }
                self.index = self.history.len();
                self.cursor = 0;
                self.draft.clear();
                return Some(line);
            }
            Key::Left | Key::Byte(2) => self.cursor = self.previous(),
            Key::Right | Key::Byte(6) => self.cursor = self.next(),
            Key::Home | Key::Byte(1) => self.cursor = 0,
            Key::End | Key::Byte(5) => self.cursor = self.line.len(),
            Key::Byte(21) => {
                self.line.drain(..self.cursor);
                self.cursor = 0;
            }
            Key::Byte(11) => self.line.truncate(self.cursor),
            Key::Backspace => {
                let start = self.previous();
                self.line.drain(start..self.cursor);
                self.cursor = start;
            }
            Key::Delete | Key::Byte(4) => {
                self.line.drain(self.cursor..self.next());
            }
            Key::Up | Key::Down => {
                if key == Key::Up {
                    if self.index == 0 {
                        return None;
                    }
                    if self.index == self.history.len() {
                        self.draft.clone_from(&self.line);
                    }
                    self.index -= 1;
                } else if self.index < self.history.len() {
                    self.index += 1;
                } else {
                    return None;
                }
                self.line
                    .clone_from(self.history.get(self.index).unwrap_or(&self.draft));
                self.cursor = self.line.len();
            }
            Key::Byte(b) if !b.is_ascii_control() => {
                self.line.insert(self.cursor, b);
                self.cursor += 1;
            }
            Key::Paste(mut data) => {
                for b in &mut data {
                    if b.is_ascii_control() {
                        *b = b' ';
                    }
                }
                let n = data.len();
                self.line.splice(self.cursor..self.cursor, data);
                self.cursor += n;
            }
            _ => (),
        }
        None
    }
}
