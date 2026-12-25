//! The init file, and the lists of what it can change.
use crate::{
    editor::Editor,
    functions::{Function, FUNCTIONS},
    history::History,
    keymap::{Binding, Mode},
    keys::{self, ESCAPE},
    settings::{Change, Switch},
};

/// A keymap by the name that `bind -m` takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub mode: Mode,
    /// The key before all of its sequences.
    pub start: &'static [u8],
}

const KEYMAPS: [(&str, Target); 8] = {
    const fn at(mode: Mode, start: &'static [u8]) -> Target {
        Target { mode, start }
    }
    [
        ("emacs", at(Mode::Emacs, b"")),
        ("emacs-standard", at(Mode::Emacs, b"")),
        ("emacs-meta", at(Mode::Emacs, &[ESCAPE])),
        ("emacs-ctlx", at(Mode::Emacs, &[0x18])),
        ("vi", at(Mode::Command, b"")),
        ("vi-move", at(Mode::Command, b"")),
        ("vi-command", at(Mode::Command, b"")),
        ("vi-insert", at(Mode::Insert, b"")),
    ]
};

impl Target {
    pub fn named(name: &[u8]) -> Option<Self> {
        let same = |own: &str| own.as_bytes().eq_ignore_ascii_case(name);
        let found = KEYMAPS.iter().find(|(own, _)| same(own));
        found.map(|(_, target)| *target)
    }

    pub fn name(self) -> &'static str {
        let found = KEYMAPS.iter().find(|(_, target)| *target == self);
        found.map_or("emacs", |(name, _)| name)
    }

    fn keys(self, sequence: &[u8]) -> Vec<u8> {
        [self.start, sequence].concat()
    }
}

/// What the conditions of an init file compare with.
pub struct Surroundings<'a> {
    pub application: &'a str,
    pub terminal: &'a [u8],
    /// Read another file.
    pub read: &'a dyn Fn(&[u8]) -> Option<Vec<u8>>,
}

/// The version that `$if version` compares with.
const VERSION: (u32, u32) = (8, 2);
/// The conditions that are open: whether the lines count, and whether there
/// was an `$else`.
#[derive(Default)]
struct Conditions(Vec<(bool, bool)>);

impl Conditions {
    fn hold(&self) -> bool {
        self.0.iter().all(|(holds, _)| *holds)
    }
}

fn trimmed(text: &[u8]) -> &[u8] {
    text.trim_ascii()
}

/// The first word and the rest.
fn cut(text: &[u8]) -> (&[u8], &[u8]) {
    let end = text.iter().position(u8::is_ascii_whitespace);
    let (word, rest) = text.split_at(end.unwrap_or(text.len()));
    (word, trimmed(rest))
}

/// Read an init file into the editor. The result is the messages, each with
/// the name of the file and the line.
pub fn read(
    editor: &mut Editor,
    history: &mut History,
    name: &[u8],
    text: &[u8],
    around: &Surroundings,
) -> Vec<u8> {
    let mut out = Vec::new();
    editor.prepare();
    read_file(editor, history, &[name], text, around, &mut out);
    out
}

/// Read a file, whose name comes last in the names of those that are open.
fn read_file(
    editor: &mut Editor,
    history: &mut History,
    names: &[&[u8]],
    text: &[u8],
    around: &Surroundings,
    out: &mut Vec<u8>,
) {
    let name = names.last().copied().unwrap_or_default();
    let mut conditions = Conditions::default();
    // As in the original, a message after a file that this one includes names
    // no place.
    let mut included = false;
    for (i, line) in text.split(|&b| b == b'\n').enumerate() {
        let line = trimmed(line);
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        let mut say = |message: &[u8]| {
            let mut place = [name, format!(": line {}: ", i + 1).as_bytes()].concat();
            if included {
                place.clear();
            }
            out.extend([b"readline: ", &place[..], message, b"\n"].concat());
        };
        if let Some(rest) = line.strip_prefix(b"$") {
            let (word, rest) = cut(rest);
            match word.to_ascii_lowercase().as_slice() {
                b"if" => {
                    let holds = conditions.hold() && condition(editor, rest, around);
                    conditions.0.push((holds, false));
                }
                b"else" => match conditions.0.last_mut() {
                    Some((holds, _)) => *holds = !*holds,
                    None => say(b"$else found without matching $if"),
                },
                b"endif" => {
                    if conditions.0.pop().is_none() {
                        say(b"$endif without matching $if");
                    }
                }
                // One that is open already would never end.
                b"include" if conditions.hold() && !names.contains(&rest) => {
                    if let Some(text) = (around.read)(rest) {
                        let names = [names, &[rest]].concat();
                        read_file(editor, history, &names, &text, around, out);
                        included = true;
                    }
                }
                b"include" => {}
                _ => say(&unknown(word)),
            }
            continue;
        }
        if conditions.hold() {
            if let Err(message) = apply(editor, history, line) {
                say(&message);
            }
        }
    }
}

fn condition(editor: &Editor, text: &[u8], around: &Surroundings) -> bool {
    let (word, _) = cut(text);
    let lower = word.to_ascii_lowercase();
    if let Some(name) = lower.strip_prefix(b"term=") {
        let own = around.terminal.to_ascii_lowercase();
        let base = own.split(|&b| b == b'-').next().unwrap_or(&own);
        return name == own || name == base;
    }
    if let Some(mode) = lower.strip_prefix(b"mode=") {
        let own: &[u8] = if editor.is_vi() { b"vi" } else { b"emacs" };
        return mode == own;
    }
    // A comparison can have blanks around its sign.
    let sign = text.iter().position(|b| b"=!<>".contains(b));
    let Some(at) = sign else {
        return lower == around.application.to_ascii_lowercase().as_bytes();
    };
    let name = trimmed(&text[..at]);
    let length = text[at..]
        .iter()
        .take_while(|b| b"=!<>".contains(b))
        .count();
    let (sign, value) = text[at..].split_at(length);
    let (value, _) = cut(trimmed(value));
    if name.eq_ignore_ascii_case(b"version") {
        let value = String::from_utf8_lossy(value);
        let (major, minor) = value.split_once('.').unwrap_or((&value, "0"));
        let (Ok(major), Ok(minor)) = (major.parse::<u32>(), minor.parse::<u32>()) else {
            return false;
        };
        let wanted = (major, minor);
        return match sign {
            b"=" | b"==" => VERSION == wanted,
            b"!=" => VERSION != wanted,
            b"<=" => VERSION <= wanted,
            b">=" => VERSION >= wanted,
            b"<" => VERSION < wanted,
            b">" => VERSION > wanted,
            _ => false,
        };
    }
    let list = editor.variables(0);
    let own = list
        .iter()
        .find(|(own, _)| own.as_bytes().eq_ignore_ascii_case(name));
    let same = own.is_some_and(|(_, own)| own.eq_ignore_ascii_case(value));
    match sign {
        b"=" | b"==" => same,
        b"!=" => own.is_some() && !same,
        _ => false,
    }
}

/// Apply one line that is no directive: a variable or a binding. An error is
/// the message.
pub fn apply(editor: &mut Editor, history: &mut History, line: &[u8]) -> Result<(), Vec<u8>> {
    editor.prepare();
    let convert = editor.settings.is(Switch::ConvertMeta);
    let line = trimmed(line);
    let (word, rest) = cut(line);
    if word.eq_ignore_ascii_case(b"set") {
        let (name, value) = cut(rest);
        return set(editor, history, name, value);
    }
    if line.is_empty() || line.starts_with(b"#") {
        return Ok(());
    }
    if let Some(word) = word.strip_prefix(b"$") {
        // The conditions of an init file mean nothing for one line.
        return match word.to_ascii_lowercase().as_slice() {
            b"if" | b"else" | b"endif" | b"include" => Ok(()),
            _ => Err(unknown(word)),
        };
    }
    let (keys, rest) = if let Some(text) = line.strip_prefix(b"\"") {
        let mut end = 0;
        while end < text.len() && text[end] != b'"' {
            end += if text[end] == b'\\' { 2 } else { 1 };
        }
        if end >= text.len() {
            return Err([line, b": no closing `\"' in key binding"].concat());
        }
        // One character ends the keys, so a blank before the colon makes the
        // colon a part of the name.
        let rest = &text[end + 1..];
        let ends = |b: &u8| *b == b':' || b.is_ascii_whitespace();
        let rest = rest
            .iter()
            .position(ends)
            .map_or(&[][..], |at| &rest[at + 1..]);
        (keys::parse(&text[..end], convert), rest)
    } else {
        let Some(colon) = line.iter().skip(1).position(|&b| b == b':') else {
            if line.starts_with(b":") {
                return Err(missing(line));
            }
            return Err([line, b": no key sequence terminator"].concat());
        };
        if line.starts_with(b":") {
            return Err(missing(line));
        }
        let (name, rest) = line.split_at(colon + 1);
        let name = trimmed(name);
        let (name, _) = cut(name);
        let Some(keys) = keys::named(name, convert) else {
            return Err([name, b": unknown key modifier"].concat());
        };
        if keys.is_empty() {
            return Ok(());
        }
        (keys, &rest[1..])
    };
    let target = editor.target;
    let keys = target.keys(&keys);
    let rest = trimmed(rest);
    let map = editor.map_mut(target.mode);
    match rest.first() {
        None => map.unbind(&keys),
        Some(&quote @ (b'"' | b'\'')) => {
            let text = &rest[1..];
            let mut end = 0;
            while end < text.len() && text[end] != quote {
                end += if text[end] == b'\\' { 2 } else { 1 };
            }
            if end >= text.len() {
                let message = b"': missing closing quote for macro";
                return Err([b"`", rest, &message[..]].concat());
            }
            let text = keys::parse(&text[..end], convert);
            map.bind(&keys, Binding::Macro(text));
        }
        Some(_) => {
            let (name, _) = cut(rest);
            // A name that is none of the editor's leaves the keys alone.
            match Function::named(name) {
                Some(function) => map.bind(&keys, Binding::Run(function)),
                None => map.unbind(&keys),
            }
        }
    }
    Ok(())
}

fn unknown(directive: &[u8]) -> Vec<u8> {
    [directive, b": unknown parser directive"].concat()
}

fn missing(line: &[u8]) -> Vec<u8> {
    let reason = b"': invalid key binding: missing key sequence";
    [b"`", line, &reason[..]].concat()
}

/// Give a variable its value.
pub fn set(
    editor: &mut Editor,
    history: &mut History,
    name: &[u8],
    value: &[u8],
) -> Result<(), Vec<u8>> {
    let refused = || {
        let message = b": could not set value to `";
        Err([name, &message[..], value, b"'"].concat())
    };
    match editor.settings.set(name, value) {
        Change::Done => {
            if let Some(size) = editor.settings.history_size.take() {
                history.set_limit(usize::try_from(size).ok());
            }
            Ok(())
        }
        Change::Mode(vi) => {
            editor.set_vi(vi);
            let mode = if vi { Mode::Insert } else { Mode::Emacs };
            editor.target = Target { mode, start: b"" };
            Ok(())
        }
        Change::Keymap => match Target::named(value) {
            Some(target) => {
                editor.target = target;
                Ok(())
            }
            None => refused(),
        },
        Change::Unknown => Err([name, b": unknown variable name"].concat()),
        Change::Refused => refused(),
    }
}

impl Editor {
    /// Every variable with its value.
    pub fn variables(&self, history: i64) -> Vec<(&'static str, Vec<u8>)> {
        self.settings
            .list(self.is_vi(), self.target.name(), history)
    }

    /// The sequences of a keymap that run a command, as `parse` reads them.
    pub fn sequences(&self, target: Target, function: Function) -> Vec<String> {
        let map = self.map(target.mode);
        let own = map.list(target.start);
        let own = own
            .into_iter()
            .filter(|(_, binding)| **binding == Binding::Run(function.known()));
        own.map(|(keys, _)| self.shown_keys(target, keys)).collect()
    }

    /// A sequence that is also the start of longer ones ends with a NUL.
    fn shown_keys(&self, target: Target, sequence: &[u8]) -> String {
        let meta = self.settings.is(Switch::ConvertMeta);
        let mut text = keys::show(sequence, meta);
        let whole = target.keys(sequence);
        if self.map(target.mode).goes_on(&whole) {
            text = keys::show(&[sequence, b"\0"].concat(), meta);
            text.truncate(text.len() - "\\C-@".len());
            text += "\\000";
        }
        text
    }
}

/// `bind -p`, or `-P` for people.
pub fn functions(editor: &Editor, target: Target, reusable: bool) -> Vec<u8> {
    let mut out = String::from("\n");
    for (name, function) in FUNCTIONS {
        let keys = editor.sequences(target, *function);
        if reusable {
            if keys.is_empty() {
                out += &format!("# {name} (not bound)\n");
            }
            for keys in keys {
                out += &format!("\"{keys}\": {name}\n");
            }
        } else if keys.is_empty() {
            out += &format!("{name} is not bound to any keys\n");
        } else {
            let shown: Vec<_> = keys
                .iter()
                .take(5)
                .map(|keys| format!("\"{keys}\""))
                .collect();
            let more = if keys.len() > 5 { ", ...\n" } else { ".\n" };
            out += &format!("{name} can be found on {}{more}", shown.join(", "));
        }
    }
    out.into()
}

/// `bind -s`, or `-S` for people.
pub fn macros(editor: &Editor, target: Target, reusable: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for (keys, binding) in editor.map(target.mode).list(target.start) {
        if let Binding::Macro(text) = binding {
            let keys = editor.shown_keys(target, keys).into_bytes();
            let text = keys::show_macro(text);
            if reusable {
                out.extend([b"\"", &keys[..], b"\": \"", &text, b"\"\n"].concat());
            } else {
                out.extend([&keys[..], b" outputs ", &text, b"\n"].concat());
            }
        }
    }
    out
}

/// `bind -X`.
pub fn commands(editor: &Editor, target: Target) -> Vec<u8> {
    let mut out = Vec::new();
    for (keys, binding) in editor.map(target.mode).list(target.start) {
        if let Binding::Command(text) = binding {
            let keys = editor.shown_keys(target, keys).into_bytes();
            let text = keys::show_macro(text);
            out.extend([b"\"", &keys[..], b"\": \"", &text, b"\"\n"].concat());
        }
    }
    out
}

/// `bind -v`, or `-V` for people.
pub fn variables(editor: &Editor, history: i64, reusable: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in editor.variables(history) {
        if reusable {
            out.extend([b"set ", name.as_bytes(), b" ", &value, b"\n"].concat());
        } else {
            out.extend([name.as_bytes(), b" is set to `", &value, b"'\n"].concat());
        }
    }
    out
}
