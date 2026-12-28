//! lesskey(1) FILE FORMAT. Translate text bindings into the pager's normal
//! key events. Extra input is queued separately so a binding cannot recurse.
use bu_screen::{Decoder, Input, Key, Terminal};
use lesskey::{Entry, Section};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::{io, time::Duration};

#[derive(Clone, Default)]
pub struct Bindings {
    bindings: Vec<Binding>,
    stop: [bool; 2],
    files: usize,
    /// The variables of the user's files, which stand before the environment.
    vars: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The ones of the system's file, which stand behind it.
    system: BTreeMap<Vec<u8>, Vec<u8>>,
}
#[derive(Clone)]
struct Binding {
    /// Which of the files it comes from.
    file: usize,
    edit: bool,
    trigger: Vec<Key>,
    expansion: Vec<Key>,
    status: Option<u8>,
}
#[derive(Default)]
pub struct Pending {
    pub queue: VecDeque<Key>,
    partial: Vec<Key>,
    /// Whether the keys are for a line, and whether they are for the rest of a command.
    place: (bool, bool),
    pub status: u8,
}
impl Pending {
    /// Say what the next key is for. A binding of a report can open or leave a prompt between two
    /// keys, and the first one was for what was there before.
    pub fn go_to(&mut self, place: (bool, bool)) {
        if std::mem::replace(&mut self.place, place) != place {
            self.partial.clear();
        }
    }
}
/// All that is typed ahead of a command: the rest of a binding, the commands behind `+`, and what
/// the terminal sent while a command waited.
pub struct Ahead<'a> {
    pub decoder: &'a mut Decoder,
    pub pending: Pending,
    /// The commands of `+`, which come before what is typed.
    commands: Decoder,
    /// What the last key that waits leaves open.
    open: Open,
}
/// What the next key is for, while it only waits in line.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    Command,
    /// The rest of the command that began with this key.
    Key(u8),
    /// A line, up to Return.
    Line,
}
impl Open {
    fn after(self, key: u8) -> Self {
        match (self, key) {
            (Self::Line, b'\r' | b'\n') => Self::Command,
            (Self::Line, _) => Self::Line,
            // A name or a value of an option, a file, and the keys that send several bytes.
            (Self::Key(b'-'), b'-' | b'+' | b'!') => Self::Line,
            (Self::Key(b'-'), key) if b"bhjkoOpPtTxyzD\"#".contains(&key) => Self::Line,
            (Self::Key(b':'), b'e') | (Self::Key(24), 22) => Self::Line,
            (Self::Key(b'|'), _) => Self::Line,
            (Self::Key(27), b'[' | b'O') => Self::Key(b'['),
            (Self::Key(b'['), b'0'..=b'9' | b';') => self,
            (Self::Key(_), _) => Self::Command,
            (_, b'/' | b'?' | b'&' | b'!' | b'#' | b'+' | b's' | b'E') => Self::Line,
            (_, b'-' | b'_') => Self::Key(b'-'),
            (_, b':' | b'|' | b'm' | b'M' | b'\'' | b'Z' | 15 | 24 | 27) => Self::Key(key),
            _ => Self::Command,
        }
    }
}
impl<'a> Ahead<'a> {
    pub fn new(decoder: &'a mut Decoder, first: &[u8]) -> Self {
        let mut commands = Decoder::whole();
        commands.push(first);
        Self {
            open: Open::Command,
            decoder,
            pending: Pending::default(),
            commands,
        }
    }
    /// Whether there are more commands of `+`.
    pub fn commands(&self) -> bool {
        self.commands.is_waiting()
    }
    /// Keep a key that the terminal sent while a command waits. A q that is a command says true.
    pub fn push(&mut self, byte: u8) -> bool {
        if !self.decoder.is_waiting() {
            self.open = match self.pending.place {
                (false, false) if !self.decoder.in_paste() => Open::Command,
                _ => Open::Line,
            };
        }
        let leaves = self.open == Open::Command && matches!(byte, b'q' | b'Q');
        self.open = self.open.after(byte);
        self.decoder.push(&[byte]);
        leaves
    }
    /// Forget all of it.
    pub fn clear(&mut self) {
        *self.decoder = Decoder::whole();
        self.commands = Decoder::whole();
        self.pending.queue.clear();
        self.pending.partial.clear();
    }
    /// The next key, and whether it is what a binding stands for.
    pub fn read(&mut self, tty: &mut Terminal, timeout: Duration) -> io::Result<(Input, bool)> {
        if let Some(key) = self.pending.queue.pop_front() {
            return Ok((Input::Key(key), true));
        }
        if let Some(key) = self.commands.take(true) {
            return Ok((Input::Key(key), false));
        }
        Ok((self.decoder.read(tty, timeout)?, false))
    }
}
pub(super) fn byte(c: u8) -> Key {
    match c {
        8 | 127 => Key::Backspace,
        13 | 10 => Key::Enter,
        27 => Key::Escape,
        _ => Key::Byte(c),
    }
}
/// A key that no command and no editing action has.
const UNBOUND: Key = Key::Function(u8::MAX);
/// The keys of the line editor that drop the line, and that take the next key as it is.
const KILL: u8 = 21;
const LITERAL: u8 = 22;
fn control(key: Key) -> Key {
    Key::Modified(Box::new(key), 4)
}

/// The key that a binding names.
fn key(named: lesskey::Key) -> Key {
    let name = match named {
        lesskey::Key::Byte(c) => return byte(c),
        lesskey::Key::Special(name) => name,
    };
    match name {
        b'u' => Key::Up,
        b'd' => Key::Down,
        b'l' => Key::Left,
        b'r' => Key::Right,
        b'U' => Key::PageUp,
        b'D' => Key::PageDown,
        b'e' => Key::End,
        b'h' => Key::Home,
        b'i' => Key::Insert,
        b'x' => Key::Delete,
        b'B' => control(Key::Backspace),
        b'L' => control(Key::Left),
        b'R' => control(Key::Right),
        b'X' => control(Key::Delete),
        b't' => Key::Modified(Box::new(Key::Byte(b'\t')), 1),
        b'1' => Key::Function(1),
        _ => Key::Backspace,
    }
}

/// The keys that do what lesskey(1) calls `name`, as they are without a
/// binding.
fn action(name: &str, edit: bool) -> Vec<Key> {
    let seq: &[u8] = if edit {
        match name {
            "left" => return vec![Key::Left],
            "right" => return vec![Key::Right],
            "home" => return vec![Key::Home],
            "end" => return vec![Key::End],
            "up" => return vec![Key::Up],
            "down" => return vec![Key::Down],
            "delete" => return vec![Key::Delete],
            "kill-line" => b"\x15",
            "backspace" => b"\x08",
            "abort" => b"\x07",
            "forw-complete" => b"\t",
            "back-complete" => b"\x0f",
            "expand" => b"\x0c",
            "literal" => b"\x16",
            "insert" => b"\x1bi",
            "word-left" => b"\x1bb",
            "word-right" => b"\x1bw",
            "word-backspace" => b"\x1b\x08",
            "word-delete" => b"\x1bX",
            "invalid" => return vec![UNBOUND],
            _ => b"",
        }
    } else {
        match name {
            "goto-end" => b"G",
            "goto-end-buffered" => b"\x1bG",
            "goto-line" => b"g",
            "percent" => b"%",
            "forw-line" => b"j",
            "forw-line-force" => b"J",
            "back-line" => b"k",
            "back-line-force" => b"K",
            "forw-screen" => b" ",
            "forw-window" => b"z",
            "forw-screen-force" => b"\x1b ",
            "back-screen" => b"b",
            "back-window" => b"w",
            "forw-scroll" => b"d",
            "back-scroll" => b"u",
            "left-scroll" => return vec![Key::Left],
            "right-scroll" => return vec![Key::Right],
            "no-scroll" => b"\x1b{",
            "end-scroll" => b"\x1b}",
            "forw-search" => b"/",
            "back-search" => b"?",
            "repeat-search" => b"n",
            "repeat-search-all" => b"\x1bn",
            "reverse-search" => b"N",
            "reverse-search-all" => b"\x1bN",
            "undo-hilite" => b"\x1bu",
            "clear-search" => b"\x1bU",
            "filter" => b"&",
            "next-file" => b":n",
            "prev-file" => b":p",
            "index-file" => b":x",
            "remove-file" => b":d",
            "examine" => b":e",
            "next-tag" => b"t",
            "prev-tag" => b"T",
            "status" => b"=",
            "version" => b"V",
            "help" => b"h",
            "quit" => b"q",
            "forw-forever" => b"F",
            "forw-until-hilite" => b"\x1bF",
            "repaint" => b"\x0c",
            "repaint-flush" | "flush-repaint" => b"R",
            "set-mark" => b"m",
            "set-mark-bottom" => b"M",
            "clear-mark" => b"\x1bm",
            "goto-mark" => b"'",
            "toggle-option" | "toggle-flag" => b"-",
            "display-option" | "display-flag" => b"_",
            "first-cmd" | "firstcmd" => b"+",
            "pipe" => b"|",
            "shell" => b"!",
            "pshell" => b"#",
            "visual" => b"v",
            "forw-bracket" => b"\x1b\x06",
            "back-bracket" => b"\x1b\x02",
            "osc8-forw-search" => b"\x0f\x0e",
            "osc8-back-search" => b"\x0f\x10",
            "osc8-open" => b"\x0f\x0f",
            "invalid" => return vec![UNBOUND],
            // "noaction" and "debug".
            _ => b"",
        }
    };
    seq.iter().copied().map(byte).collect()
}

/// `text` with `new` in every place of `old`.
fn replace(text: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((&c, tail)) = rest.split_first() {
        match rest.strip_prefix(old).filter(|_| !old.is_empty()) {
            Some(after) => {
                out.extend_from_slice(new);
                rest = after;
            }
            None => {
                out.push(c);
                rest = tail;
            }
        }
    }
    out
}
impl Bindings {
    /// A variable of less(1): the user's files, the environment, or the system's file.
    pub fn var(&self, name: &str) -> Option<OsString> {
        let own = self.vars.get(name.as_bytes()).cloned();
        own.map(OsString::from_vec)
            .or_else(|| std::env::var_os(name))
            .or_else(|| {
                let theirs = self.system.get(name.as_bytes()).cloned();
                theirs.map(OsString::from_vec)
            })
    }
    /// What was loaded up to now is the system's.
    pub fn is_system(&mut self) {
        self.system = std::mem::take(&mut self.vars)
    }

    /// Add what a source or a compiled file says.
    pub fn load(&mut self, entries: Vec<Entry>) {
        self.files += 1;
        // Nothing behind a #stop counts, and nothing that was read before.
        let mut stopped = [false; 2];
        for entry in entries {
            match entry {
                Entry::Stop(Section::Env) => (),
                Entry::Stop(section) => {
                    let edit = section == Section::Edit;
                    let file = self.files;
                    self.bindings.retain(|b| b.edit != edit || b.file == file);
                    self.stop[section as usize] = true;
                    stopped[section as usize] = true;
                }
                Entry::Binding { section, .. } if stopped[section as usize] => (),
                Entry::Variable {
                    name,
                    append,
                    value,
                } => {
                    let value = self.expand(&value);
                    let own = self.vars.entry(name).or_default();
                    if !append {
                        own.clear()
                    }
                    own.extend(value)
                }
                Entry::Binding {
                    section,
                    keys,
                    action: name,
                    extra,
                } => {
                    let edit = section == Section::Edit;
                    let extra = extra.unwrap_or_default();
                    let mut expansion = action(name, edit);
                    let status = extra.first().copied().filter(|_| name == "quit");
                    if name != "quit" {
                        expansion.extend(extra.into_iter().map(byte))
                    }
                    self.bindings.push(Binding {
                        file: self.files,
                        edit,
                        trigger: keys.into_iter().map(key).collect(),
                        expansion,
                        status,
                    })
                }
            }
        }
    }

    /// lesskey(1): `${NAME}` and `${NAME/STRING/REPL...}` in the value of a variable.
    fn expand(&self, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = value;
        while let Some((&c, tail)) = rest.split_first() {
            let Some(mut body) = rest.strip_prefix(b"${") else {
                out.push(c);
                rest = tail;
                continue;
            };
            let mut parts = vec![Vec::new()];
            rest = loop {
                match body {
                    [] => break body,
                    [b'}', tail @ ..] => break tail,
                    [b'/', tail @ ..] => {
                        parts.push(Vec::new());
                        body = tail;
                    }
                    [b'\\', c, tail @ ..] | [c, tail @ ..] => {
                        if let Some(part) = parts.last_mut() {
                            part.push(*c)
                        }
                        body = tail;
                    }
                }
            };
            let name = std::str::from_utf8(&parts[0]).ok();
            let text = name.and_then(|name| self.var(name)).unwrap_or_default();
            let mut text = text.into_vec();
            for pair in parts[1..].chunks(2) {
                text = replace(&text, &pair[0], pair.get(1).map_or(&[], Vec::as_slice));
            }
            out.extend(text);
        }
        out
    }

    /// The binding of these keys, if there is one, and else whether a longer one starts with them.
    fn find(&self, edit: bool, keys: &[Key]) -> (Option<&Binding>, bool) {
        // A binding names a sequence of no key by its bytes.
        let mut typed = Vec::new();
        for key in keys {
            match key {
                Key::Unknown(bytes) => typed.extend(bytes.iter().map(|&b| byte(b))),
                key => typed.push(key.clone()),
            }
        }
        // The file that was read last comes first. In one file a whole key goes
        // before a longer one, and the last line before the ones above it.
        let mut near = None;
        let mut longer = false;
        for b in self.bindings.iter().rev() {
            if b.edit != edit || !b.trigger.starts_with(&typed) {
                continue;
            }
            if *near.get_or_insert(b.file) != b.file {
                break;
            }
            if b.trigger.len() != typed.len() {
                longer = true;
                continue;
            }
            return (Some(b), false);
        }
        (None, longer)
    }

    /// What a key stands for, or None if a longer binding can start with it. A sequence that no
    /// key of the terminal sends stands for something in a binding alone, and else for nothing.
    pub fn translate(&self, edit: bool, p: &mut Pending, key: Key) -> Option<Key> {
        let unknown = |key: &Key| matches!(key, Key::Unknown(_));
        if self.bindings.is_empty() && !self.stop[edit as usize] {
            return Some(key).filter(|key| !unknown(key));
        }
        p.partial.push(key);
        let mut found = self.find(edit, &p.partial);
        // A report of the terminal, such as one of the focus, can come between two typed keys. It
        // stands for itself, and the start of a binding waits for the next key.
        let mut started = Vec::new();
        if matches!(found, (None, false)) && p.partial.len() > 1 {
            if let Some(report) = p.partial.pop_if(|key| unknown(key)) {
                started = std::mem::replace(&mut p.partial, vec![report]);
                found = self.find(edit, &p.partial);
                if found.0.is_none() {
                    p.partial = started;
                    return None;
                }
            }
        }
        match found {
            (Some(b), _) => {
                p.partial = started;
                p.queue.extend(b.expansion.iter().cloned());
                p.status = b.status.unwrap_or(0);
                return p.queue.pop_front();
            }
            (None, true) => return None,
            (None, false) => (),
        }
        p.partial.retain(|key| !unknown(key));
        if p.partial.is_empty() {
            return None;
        }
        if self.stop[edit as usize] && !edit {
            p.partial.clear();
            return Some(UNBOUND);
        }
        for key in std::mem::take(&mut p.partial) {
            // The keys of the terminal still end, erase, and drop a line.
            let plain = match key {
                Key::Enter | Key::Backspace => true,
                Key::Byte(c) => c >= 32 || c == KILL,
                _ => false,
            };
            if self.stop[edit as usize] && !plain {
                p.queue.push_back(Key::Byte(LITERAL));
            }
            p.queue.push_back(key);
        }
        p.queue.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_of_a_binding_goes_with_its_prompt() {
        let mut keys = Bindings::default();
        let source = b"#line-edit\nqq abort\n\\e[O abort\n";
        keys.load(lesskey::parse(source).unwrap_or_default());
        let mut p = Pending::default();
        let q = Key::Byte(b'q');
        for next in [(false, false), (false, true), (true, false)] {
            p.go_to((true, false));
            assert_eq!(keys.translate(true, &mut p, q.clone()), None);
            p.go_to((true, false));
            let report = Key::Unknown(b"\x1b[O".to_vec());
            assert_eq!(keys.translate(true, &mut p, report), Some(Key::Byte(7)));
            // The binding gives up the search, and may open another one.
            p.go_to((false, false));
            p.go_to(next);
            let j = Key::Byte(b'j');
            assert_eq!(keys.translate(next.0, &mut p, j.clone()), Some(j));
            assert!(p.queue.is_empty());
        }
    }

    #[test]
    fn a_report_leaves_the_start_of_a_binding() {
        let mut keys = Bindings::default();
        let source = b"#command\nqq quit\nqx help\n\\e[25~q status\n\\e[I repaint\n";
        keys.load(lesskey::parse(source).unwrap_or_default());
        let mut p = Pending::default();
        let mut type_in = |key| keys.translate(false, &mut p, key);
        let report = |text: &[u8]| Key::Unknown(text.to_vec());
        let q = Key::Byte(b'q');
        // One that nothing binds, one that is bound, and a longer one that does not fit here.
        assert_eq!(type_in(q.clone()), None);
        assert_eq!(type_in(report(b"\x1b[O")), None);
        assert_eq!(type_in(report(b"\x1b[I")), Some(Key::Byte(12)));
        assert_eq!(type_in(report(b"\x1b[25~")), None);
        assert_eq!(type_in(Key::Byte(b'x')), Some(Key::Byte(b'h')));
        // A sequence in a binding, with a report before the key that ends it.
        assert_eq!(type_in(report(b"\x1b[25~")), None);
        assert_eq!(type_in(report(b"\x1b[O")), None);
        assert_eq!(type_in(q.clone()), Some(Key::Byte(b'=')));
        // Keys that no binding has are what they are without one.
        assert_eq!(type_in(q.clone()), None);
        assert_eq!(type_in(Key::Byte(b'j')), Some(q));
        assert_eq!(p.queue, [Key::Byte(b'j')]);
    }
}
