//! lesskey(1) FILE FORMAT. Translate text bindings into the pager's normal
//! key events. Extra input is queued separately so a binding cannot recurse.
use bu_screen::Key;
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Default)]
pub struct Bindings {
    bindings: Vec<Binding>,
    stop: [bool; 2],
    pub vars: BTreeMap<Vec<u8>, Vec<u8>>,
}
#[derive(Clone)]
struct Binding {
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
                let len = tail.iter().take(3).take_while(|c| matches!(c, b'0'..=b'7'));
                let (digits, after) = tail.split_at(len.count());
                rest = after;
                byte(
                    digits
                        .iter()
                        .fold(0, |n: u8, d| n.wrapping_mul(8) + (d - b'0')),
                )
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
            b"kill-line" => return Some(vec![Key::End, Key::Byte(21)]),
            b"backspace" => b"\x08",
            b"abort" => b"\x1b",
            // The last ones have nothing to stand for here: see less(1).
            b"noaction" | b"invalid" | b"forw-complete" | b"back-complete" | b"expand"
            | b"insert" | b"literal" | b"word-left" | b"word-right" | b"word-backspace"
            | b"word-delete" => b"",
            _ => return None,
        }
    } else {
        match name {
            b"goto-end" | b"goto-end-buffered" => b"G",
            b"goto-line" => b"g",
            b"percent" => b"%",
            b"forw-line" => b"j",
            b"forw-line-force" => b"J",
            b"back-line" => b"k",
            b"back-line-force" => b"K",
            b"forw-screen" | b"forw-window" => b" ",
            b"forw-screen-force" => b"\x1b ",
            b"back-screen" | b"back-window" => b"b",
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
            b"noaction" | b"invalid" | b"debug" | b"forw-bracket" | b"back-bracket"
            | b"osc8-open" | b"osc8-forw-search" | b"osc8-back-search" => b"",
            _ => return None,
        }
    };
    Some(seq.iter().copied().map(byte).collect())
}
impl Bindings {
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
        let mut faults = Vec::new();
        let mut section = 0;
        for (number, line) in source.split(|&c| c == b'\n').enumerate() {
            let line = line.trim_ascii();
            let done = match line {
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
                _ if section == 2 => self.variable(line),
                _ => self.binding(line, section == 1),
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
        let value = value.trim_ascii_start();
        if let Some(name) = name.strip_suffix(b"+") {
            self.vars
                .entry(name.to_vec())
                .or_default()
                .extend_from_slice(value)
        } else {
            self.vars.insert(name.to_vec(), value.to_vec());
        }
        Ok(())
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
        for b in self.bindings.iter().rev() {
            if b.edit != edit || !b.trigger.starts_with(&p.partial) {
                continue;
            }
            if b.trigger.len() != p.partial.len() {
                return None;
            }
            p.partial.clear();
            p.queue.extend(b.expansion.iter().cloned());
            p.status = b.status.unwrap_or(0);
            return p.queue.pop_front();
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
