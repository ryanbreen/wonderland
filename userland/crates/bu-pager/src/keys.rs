//! lesskey(1) FILE FORMAT. Translate text bindings into the pager's normal
//! key events. Extra input is queued separately so a binding cannot recurse.
use bu_screen::Key;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;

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
    pub status: u8,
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
fn control(key: Key) -> Key {
    Key::Modified(Box::new(key), 4)
}

/// What a key description stands for, or what is wrong with it.
fn keys(s: &[u8]) -> Result<Vec<Key>, Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        let Some(&next) = tail.first().filter(|_| matches!(c, b'^' | b'\\')) else {
            out.push(byte(c));
            continue;
        };
        rest = &tail[1..];
        out.push(match next {
            b'?' if c == b'^' => byte(127),
            next if c == b'^' => byte(next & 31),
            b'k' => {
                let special = rest.first().and_then(|name| {
                    Some(match name {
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
                        b'b' => Key::Backspace,
                        b'B' => control(Key::Backspace),
                        b'L' => control(Key::Left),
                        b'R' => control(Key::Right),
                        b'X' => control(Key::Delete),
                        b't' => Key::Modified(Box::new(Key::Byte(b'\t')), 1),
                        b'1' => Key::Function(1),
                        _ => return None,
                    })
                });
                let Some(key) = special else {
                    let shown = &rest[..rest.len().min(1)];
                    return Err([b"invalid escape sequence \"\\k", shown, b"\""].concat());
                };
                rest = &rest[1..];
                key
            }
            b'b' => Key::Backspace,
            b'e' => Key::Escape,
            b'r' | b'n' => Key::Enter,
            b't' => Key::Byte(b'\t'),
            b'0'..=b'7' => {
                let (value, after) = octal(tail);
                rest = after;
                byte(value)
            }
            next => byte(next),
        })
    }
    Ok(out)
}

/// The keys that do what lesskey(1) calls `name`, as they are without a
/// binding.
fn action(name: &[u8], edit: bool) -> Option<Vec<Key>> {
    let seq: &[u8] = if edit {
        match name {
            b"left" => return Some(vec![Key::Left]),
            b"right" => return Some(vec![Key::Right]),
            b"home" => return Some(vec![Key::Home]),
            b"end" => return Some(vec![Key::End]),
            b"up" => return Some(vec![Key::Up]),
            b"down" => return Some(vec![Key::Down]),
            b"delete" => return Some(vec![Key::Delete]),
            b"kill-line" => b"\x15",
            b"backspace" => b"\x08",
            b"abort" => b"\x07",
            b"forw-complete" => b"\t",
            b"back-complete" => b"\x0f",
            b"expand" => b"\x0c",
            b"literal" => b"\x16",
            b"insert" => b"\x1bi",
            b"word-left" => b"\x1bb",
            b"word-right" => b"\x1bw",
            b"word-backspace" => b"\x1b\x08",
            b"word-delete" => b"\x1bX",
            b"invalid" => return Some(vec![UNBOUND]),
            b"noaction" => b"",
            _ => return None,
        }
    } else {
        match name {
            b"goto-end" => b"G",
            b"goto-end-buffered" => b"\x1bG",
            b"goto-line" => b"g",
            b"percent" => b"%",
            b"forw-line" => b"j",
            b"forw-line-force" => b"J",
            b"back-line" => b"k",
            b"back-line-force" => b"K",
            b"forw-screen" => b" ",
            b"forw-window" => b"z",
            b"forw-screen-force" => b"\x1b ",
            b"back-screen" => b"b",
            b"back-window" => b"w",
            b"forw-scroll" => b"d",
            b"back-scroll" => b"u",
            b"left-scroll" => return Some(vec![Key::Left]),
            b"right-scroll" => return Some(vec![Key::Right]),
            b"no-scroll" => b"\x1b{",
            b"end-scroll" => b"\x1b}",
            b"forw-search" => b"/",
            b"back-search" => b"?",
            b"repeat-search" => b"n",
            b"repeat-search-all" => b"\x1bn",
            b"reverse-search" => b"N",
            b"reverse-search-all" => b"\x1bN",
            b"undo-hilite" => b"\x1bu",
            b"clear-search" => b"\x1bU",
            b"filter" => b"&",
            b"next-file" => b":n",
            b"prev-file" => b":p",
            b"index-file" => b":x",
            b"remove-file" => b":d",
            b"examine" => b":e",
            b"next-tag" => b"t",
            b"prev-tag" => b"T",
            b"status" => b"=",
            b"version" => b"V",
            b"help" => b"h",
            b"quit" => b"q",
            b"forw-forever" => b"F",
            b"forw-until-hilite" => b"\x1bF",
            b"repaint" => b"\x0c",
            b"repaint-flush" | b"flush-repaint" => b"R",
            b"set-mark" => b"m",
            b"set-mark-bottom" => b"M",
            b"clear-mark" => b"\x1bm",
            b"goto-mark" => b"'",
            b"toggle-option" | b"toggle-flag" => b"-",
            b"display-option" | b"display-flag" => b"_",
            b"first-cmd" | b"firstcmd" => b"+",
            b"pipe" => b"|",
            b"shell" => b"!",
            b"pshell" => b"#",
            b"visual" => b"v",
            b"forw-bracket" => b"\x1b\x06",
            b"back-bracket" => b"\x1b\x02",
            b"osc8-forw-search" => b"\x0f\x0e",
            b"osc8-back-search" => b"\x0f\x10",
            b"osc8-open" => b"\x0f\x0f",
            b"invalid" => return Some(vec![UNBOUND]),
            b"noaction" | b"debug" => b"",
            _ => return None,
        }
    };
    Some(seq.iter().copied().map(byte).collect())
}

/// lesskey(1) CONDITIONAL CONFIGURATION: what stands behind `#version` and the
/// comparison, if that is true of the less whose commands these are.
fn conditional(rest: &[u8]) -> Result<Option<&[u8]>, Vec<u8>> {
    const HERE: u32 = 668;
    let rest = rest.trim_ascii_start();
    let end = match rest {
        [b'<' | b'>' | b'=' | b'!', b'=', ..] => 2,
        [b'<' | b'>' | b'=', ..] => 1,
        _ => {
            let shown = &rest[..rest.len().min(1)];
            return Err([b"invalid operator '", shown, b"' in #version line"].concat());
        }
    };
    let (op, rest) = rest.split_at(end);
    let rest = rest.trim_ascii_start();
    let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let (number, rest) = rest.split_at(digits);
    let number = std::str::from_utf8(number)
        .ok()
        .and_then(|s| s.parse().ok());
    let Some(number) = number else {
        return Err(b"non-numeric version number in #version line".to_vec());
    };
    let applies = match op {
        b">" => HERE > number,
        b">=" => HERE >= number,
        b"<" => HERE < number,
        b"<=" => HERE <= number,
        b"!=" => HERE != number,
        _ => HERE == number,
    };
    Ok(applies.then(|| rest.trim_ascii_start()))
}

/// A line without the comment at its end. The first character is not looked at.
fn uncommented(line: &[u8]) -> &[u8] {
    let mut escaped = false;
    let end = line.iter().enumerate().position(|(i, &c)| {
        let comment = i > 0 && c == b'#' && !escaped;
        escaped = c == b'\\' && !escaped;
        comment
    });
    &line[..end.unwrap_or(line.len())]
}

/// The bytes that a value with the escapes of a key description stands for.
fn unescape(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        let Some(&next) = tail.first().filter(|_| matches!(c, b'^' | b'\\')) else {
            out.push(c);
            continue;
        };
        rest = &tail[1..];
        out.push(match next {
            b'?' if c == b'^' => 127,
            next if c == b'^' => next & 31,
            b'b' => 8,
            b'e' => 27,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'0'..=b'7' => {
                let (value, after) = octal(tail);
                rest = after;
                value
            }
            next => next,
        })
    }
    out
}
/// Up to three octal digits, and what follows them.
fn octal(text: &[u8]) -> (u8, &[u8]) {
    let len = text.iter().take(3).take_while(|c| matches!(c, b'0'..=b'7'));
    let (digits, rest) = text.split_at(len.count());
    let value = |n: u8, d: &u8| n.wrapping_mul(8) + (d - b'0');
    (digits.iter().fold(0, value), rest)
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

    /// Add the bindings of a key source, and tell which lines are wrong.
    pub fn load(&mut self, bytes: &[u8], inline: bool) -> Vec<(usize, Vec<u8>)> {
        let mut source = bytes.to_vec();
        if inline {
            let mut slash = false;
            for c in &mut source {
                if !slash && *c == b';' {
                    *c = b'\n'
                }
                slash = !slash && *c == b'\\';
            }
        }
        self.files += 1;
        let mut faults = Vec::new();
        let mut section = 0;
        for (number, line) in source.split(|&c| c == b'\n').enumerate() {
            let line = uncommented(line.trim_ascii_start());
            let line = match line.strip_prefix(b"#version").map(conditional) {
                None => line,
                Some(Ok(rest)) => rest.unwrap_or_default(),
                Some(Err(what)) => {
                    faults.push((number + 1, what));
                    continue;
                }
            };
            let done = match line.trim_ascii_end() {
                b"#command" => {
                    section = 0;
                    Ok(())
                }
                b"#line-edit" => {
                    section = 1;
                    Ok(())
                }
                b"#env" => {
                    section = 2;
                    Ok(())
                }
                b"#stop" if section < 2 => {
                    self.stop[section] = true;
                    Ok(())
                }
                [] | [b'#', ..] => Ok(()),
                // A value keeps the space at its end.
                _ if section == 2 => self.variable(line),
                line => self.binding(line, section == 1),
            };
            if let Err(what) = done {
                faults.push((number + 1, what))
            }
        }
        faults
    }

    fn variable(&mut self, line: &[u8]) -> Result<(), Vec<u8>> {
        let end = line
            .iter()
            .position(|&c| c == b'=' || c.is_ascii_whitespace());
        let (name, rest) = line.split_at(end.unwrap_or(line.len()));
        let value = rest.trim_ascii_start().strip_prefix(b"=");
        let Some(value) = value.filter(|_| !name.is_empty()) else {
            return Err(b"missing = in variable definition".to_vec());
        };
        let value = self.expand(&unescape(value.trim_ascii_start()));
        if let Some(name) = name.strip_suffix(b"+") {
            self.vars.entry(name.to_vec()).or_default().extend(value)
        } else {
            self.vars.insert(name.to_vec(), value);
        }
        Ok(())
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

    fn binding(&mut self, line: &[u8], edit: bool) -> Result<(), Vec<u8>> {
        let mut escaped = false;
        let split = line.iter().position(|&c| {
            let boundary = !escaped && c.is_ascii_whitespace();
            escaped = !escaped && c == b'\\';
            boundary
        });
        let trigger = keys(&line[..split.unwrap_or(line.len())])?;
        let Some(split) = split else {
            return Err(b"missing action".to_vec());
        };
        let mut parts = line[split..]
            .trim_ascii_start()
            .splitn(2, u8::is_ascii_whitespace);
        let name = parts.next().unwrap_or_default();
        let extra = parts.next().unwrap_or_default().trim_ascii_start();
        let Some(mut expansion) = action(name, edit) else {
            return Err([b"unknown action: \"", name, b"\""].concat());
        };
        let status = if name == b"quit" {
            extra.first().copied()
        } else {
            expansion.extend(keys(extra)?);
            None
        };
        self.bindings.push(Binding {
            file: self.files,
            edit,
            trigger,
            expansion,
            status,
        });
        Ok(())
    }
    pub fn translate(&self, edit: bool, p: &mut Pending, key: Key) -> Option<Key> {
        if self.bindings.is_empty() && !self.stop[edit as usize] {
            return Some(key);
        }
        p.partial.push(key);
        // The file that was read last comes first. In one file a whole key goes
        // before a longer one, and the last line before the ones above it.
        let mut near = None;
        let mut longer = false;
        for b in self.bindings.iter().rev() {
            if b.edit != edit || !b.trigger.starts_with(&p.partial) {
                continue;
            }
            if *near.get_or_insert(b.file) != b.file {
                break;
            }
            if b.trigger.len() != p.partial.len() {
                longer = true;
                continue;
            }
            p.partial.clear();
            p.queue.extend(b.expansion.iter().cloned());
            p.status = b.status.unwrap_or(0);
            return p.queue.pop_front();
        }
        if longer {
            return None;
        }
        let mut keys = std::mem::take(&mut p.partial).into_iter();
        if self.stop[edit as usize] {
            return None;
        }
        let first = keys.next();
        p.queue.extend(keys);
        first
    }
}
