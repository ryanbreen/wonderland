//! POSIX.1-2024 ex, Set and Edit Options in ex, and the options of Vim's reference
//! manual (options.txt) that people set most.
use super::{address::number, Editor, Result, WRITE};
use bu_bytes::ByteSlice;
use std::{collections::BTreeMap, io::Write, os::unix::ffi::OsStringExt};

#[derive(Clone, Copy)]
enum DefaultValue {
    Flag(bool),
    Number(usize),
    Text(&'static [u8]),
}
use DefaultValue::{Flag, Number, Text};
type Entry = (&'static str, &'static str, DefaultValue);

// Names, abbreviations, and defaults from Edit Options and from Vim. The unspecified
// tags path is the local tags file. Use 0 for automatic sizing.
const OPTIONS: &[Entry] = &[
    ("autoindent", "ai", Flag(false)),
    ("autoprint", "ap", Flag(true)),
    ("autowrite", "aw", Flag(false)),
    ("beautify", "bf", Flag(false)),
    ("directory", "dir", Text(b"")),
    ("edcompatible", "ed", Flag(false)),
    ("errorbells", "eb", Flag(false)),
    ("expandtab", "et", Flag(false)),
    ("exrc", "", Flag(false)),
    ("gdefault", "gd", Flag(false)),
    ("hlsearch", "hls", Flag(false)),
    ("ignorecase", "ic", Flag(false)),
    ("incsearch", "is", Flag(false)),
    ("joinspaces", "js", Flag(true)),
    ("list", "", Flag(false)),
    ("magic", "", Flag(true)),
    ("mesg", "", Flag(true)),
    ("number", "nu", Flag(false)),
    (
        "paragraphs",
        "para",
        Text(b"IPLPPPQPP TPHPLIPpLpItpplpipbp"),
    ),
    ("paste", "", Flag(false)),
    ("prompt", "", Flag(true)),
    ("readonly", "ro", Flag(false)),
    ("redraw", "", Flag(false)),
    ("relativenumber", "rnu", Flag(false)),
    ("remap", "", Flag(true)),
    ("report", "", Number(2)),
    ("scroll", "scr", Number(0)),
    ("scrolloff", "so", Number(0)),
    ("sections", "sect", Text(b"SHNHH HUnhsh")),
    ("shell", "sh", Text(b"sh")),
    ("shiftround", "sr", Flag(false)),
    ("shiftwidth", "sw", Number(8)),
    ("showmatch", "sm", Flag(false)),
    ("showmode", "smd", Flag(true)),
    ("slowopen", "slow", Flag(false)),
    ("smartcase", "scs", Flag(false)),
    ("smartindent", "si", Flag(false)),
    ("smarttab", "sta", Flag(false)),
    ("softtabstop", "sts", Number(0)),
    ("tabstop", "ts", Number(8)),
    ("taglength", "tl", Number(0)),
    ("tags", "tag", Text(b"tags")),
    ("term", "", Text(b"")),
    ("terse", "", Flag(false)),
    ("textwidth", "tw", Number(0)),
    ("warn", "", Flag(true)),
    ("window", "", Number(0)),
    ("wrapmargin", "wm", Number(0)),
    ("wrapscan", "ws", Flag(true)),
    ("writeany", "wa", Flag(false)),
];

/// Options of Vim that have one value here. Setting that value does nothing, and any other
/// is refused. A setting is an option's name, with "no" or with its value.
const FIXED: &[(&str, &str, &[&str])] = &[
    ("backspace", "bs", &["=indent,eol,start", "=2", "=3"]),
    ("backup", "bk", &["no"]),
    ("compatible", "cp", &["no"]),
    ("encoding", "enc", &["=utf-8", "=utf8"]),
    ("fixendofline", "fixeol", &[""]),
    ("hidden", "hid", &["no"]),
    ("modeline", "ml", &["no"]),
    ("mouse", "", &["="]),
    ("ruler", "ru", &[""]),
    ("startofline", "sol", &[""]),
    ("swapfile", "swf", &[""]),
    ("wrap", "", &["no"]),
];

/// What paste turns off while it is on, so that typed text stays as it is.
const PASTED: &[&str] = &[
    "autoindent",
    "expandtab",
    "showmatch",
    "smartindent",
    "smarttab",
    "softtabstop",
    "textwidth",
    "wrapmargin",
];

fn lookup(key: &[u8]) -> Option<Entry> {
    OPTIONS.iter().copied().find(|(name, alias, _)| {
        !key.is_empty() && (name.as_bytes() == key || alias.as_bytes() == key)
    })
}

pub(crate) struct Settings {
    flags: BTreeMap<&'static str, bool>,
    numbers: BTreeMap<&'static str, usize>,
    strings: BTreeMap<&'static str, Vec<u8>>,
    shell: Vec<u8>,
    term: Vec<u8>,
    lines: Option<usize>,
}

impl Default for Settings {
    fn default() -> Self {
        let env = |key| std::env::var_os(key).unwrap_or_default().into_vec();
        Self {
            flags: BTreeMap::new(),
            numbers: BTreeMap::new(),
            strings: BTreeMap::new(),
            shell: env("SHELL"),
            term: env("TERM"),
            lines: std::env::var("LINES")
                .ok()
                .and_then(|n| n.parse().ok())
                .filter(|&n| n > 0),
        }
    }
}

fn blanks(mut s: &[u8]) -> &[u8] {
    while matches!(s.first(), Some(b' ' | b'\t')) {
        s = &s[1..];
    }
    s
}

fn string(s: &mut &[u8]) -> Vec<u8> {
    let mut value = Vec::new();
    while let Some((&b, rest)) = s.split_first() {
        if matches!(b, b' ' | b'\t') {
            break;
        }
        *s = rest;
        if b == b'\\'
            && matches!(
                rest.first(),
                Some(b' ' | b'\t' | b'\\' | b'|' | b'"' | b'\n')
            )
        {
            value.push(rest[0]);
            *s = &rest[1..];
        } else {
            value.push(b);
        }
    }
    value
}

impl Editor {
    /// An option's value as the editor uses it now.
    pub fn flag(&self, name: &str) -> bool {
        self.stored_flag(name) && !(PASTED.contains(&name) && self.stored_flag("paste"))
    }

    fn stored_flag(&self, name: &str) -> bool {
        let Some((key, _, Flag(default))) = lookup(name.as_bytes()) else {
            return false;
        };
        match key {
            "number" => self.numbered,
            "ignorecase" => self.ignore_case,
            "readonly" => self.options.readonly,
            _ => self.settings.flags.get(key).copied().unwrap_or(default),
        }
    }

    fn window_limit(&self) -> usize {
        // bu-screen Terminal::window uses btest's 24-row PTY as fallback.
        self.terminal
            .as_ref()
            .map_or(24, |tty| tty.window().0)
            .saturating_sub(1)
    }

    fn default_number(&self, key: &str, default: usize) -> usize {
        match key {
            "window" => self
                .settings
                .lines
                .unwrap_or(usize::MAX)
                .min(self.window_limit()),
            "scroll" => self.window_limit() / 2,
            _ => default,
        }
    }

    pub fn num(&self, name: &str) -> usize {
        if PASTED.contains(&name) && self.stored_flag("paste") {
            return 0;
        }
        self.stored_number(name)
    }

    /// The columns of one step of indent.
    pub fn shift_width(&self) -> usize {
        match self.num("shiftwidth") {
            0 => self.num("tabstop"),
            width => width,
        }
        .max(1)
    }

    /// The blanks that cover some columns from a column on, as expandtab has them.
    pub fn gap(&self, from: usize, cells: usize) -> Vec<u8> {
        if self.flag("expandtab") {
            return vec![b' '; cells];
        }
        let stop = self.num("tabstop").max(1);
        let end = from + cells;
        let tabs = end / stop - from / stop;
        if tabs == 0 {
            return vec![b' '; cells];
        }
        let mut blanks = vec![b'\t'; tabs];
        blanks.resize(tabs + end % stop, b' ');
        blanks
    }

    fn stored_number(&self, name: &str) -> usize {
        let Some((key, _, Number(default))) = lookup(name.as_bytes()) else {
            return 0;
        };
        if key == "window" {
            if let Some(n) = self.options.window {
                let limit = self.window_limit();
                return if n == 0 { limit } else { n.min(limit) };
            }
        }
        self.settings
            .numbers
            .get(key)
            .copied()
            .unwrap_or_else(|| self.default_number(key, default))
    }

    fn default_text(&self, key: &str, default: &'static [u8]) -> &[u8] {
        match key {
            "shell" if !self.settings.shell.is_empty() => &self.settings.shell,
            "term" => &self.settings.term,
            _ => default,
        }
    }

    pub fn value(&self, name: &str) -> &[u8] {
        let Some((key, _, Text(default))) = lookup(name.as_bytes()) else {
            return b"";
        };
        self.settings
            .strings
            .get(key)
            .map_or_else(|| self.default_text(key, default), Vec::as_slice)
    }

    fn show_option(
        &self,
        (key, _, kind): Entry,
        changed_only: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        match kind {
            Flag(default) => {
                let on = self.stored_flag(key);
                if changed_only && on == default {
                    return Ok(());
                }
                writeln!(out, "{}{key}", if on { "" } else { "no" })
            }
            Number(default) => {
                let n = self.stored_number(key);
                if changed_only && n == self.default_number(key, default) {
                    return Ok(());
                }
                writeln!(out, "{key}={n}")
            }
            Text(default) => {
                let value = self.value(key);
                if changed_only && key != "term" && value == self.default_text(key, default) {
                    return Ok(());
                }
                write!(out, "{key}=").map_err(|_| WRITE)?;
                out.write_all(value).map_err(|_| WRITE)?;
                writeln!(out)
            }
        }
        .map_err(|_| WRITE)
    }

    fn set_flag(&mut self, key: &'static str, on: bool) {
        match key {
            "number" => self.numbered = on,
            "ignorecase" => self.ignore_case = on,
            "readonly" => self.options.readonly = on,
            "prompt" => {
                self.prompt = on && !self.options.script;
                if self.prompt {
                    self.options.prompt = Some(b":".to_vec());
                }
            }
            _ => {}
        }
        self.settings.flags.insert(key, on);
    }

    pub(crate) fn set(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut s = blanks(args);
        if s.is_empty() {
            for &entry in OPTIONS {
                self.show_option(entry, true, out)?;
            }
        }
        while !s.is_empty() && s[0] != b'"' {
            let end = s.iter().take_while(|b| !blank(b)).count();
            let start = s;
            let result = self.set_one(&mut s, out);
            if result.is_err() {
                self.detail = start[..end].to_vec();
            }
            result?;
            if !s.is_empty() && blanks(s) == s {
                self.detail = start[..end].to_vec();
                return Err(INVALID);
            }
            s = blanks(s);
        }
        Ok(())
    }

    /// Set or show one option. Vim's reference manual, set-option.
    fn set_one(&mut self, s: &mut &[u8], out: &mut dyn Write) -> Result<()> {
        let n = s.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        let (name, rest) = s.split_at(n);
        let whole = *s;
        *s = rest;
        if let Some(tail) = blanks(rest).strip_prefix(b"?") {
            let entry = lookup(name).ok_or(UNKNOWN_OPTION)?;
            *s = tail;
            return self.show_option(entry, false, out);
        }
        if name == b"all" && rest.first().is_none_or(blank) {
            for &entry in OPTIONS {
                self.show_option(entry, false, out)?;
            }
            return Ok(());
        }
        let (entry, turn) = match (name.strip_prefix(b"no"), name.strip_prefix(b"inv")) {
            _ if lookup(name).is_some() => (lookup(name), Turn::On),
            (Some(name), _) if lookup(name).is_some() => (lookup(name), Turn::Off),
            (_, Some(name)) => (lookup(name), Turn::Over),
            _ => (None, Turn::On),
        };
        let Some(entry @ (key, _, kind)) = entry else {
            *s = blanks(&whole[whole.iter().take_while(|b| !blank(b)).count()..]);
            return fixed(&whole[..whole.len() - rest.len()], rest);
        };
        if let Some(tail) = rest.strip_prefix(b"&") {
            *s = tail;
            return self.set_default(entry);
        }
        if let Flag(_) = kind {
            let on = match turn {
                Turn::On if rest.starts_with(b"!") => {
                    *s = &rest[1..];
                    !self.stored_flag(key)
                }
                Turn::On => true,
                Turn::Off => false,
                Turn::Over => !self.stored_flag(key),
            };
            if s.first().is_some_and(|b| !blank(b)) {
                return Err(INVALID);
            }
            self.set_flag(key, on);
            return Ok(());
        }
        if !matches!(turn, Turn::On) {
            return Err(INVALID);
        }
        let (change, tail) = match rest {
            [] | [b' ' | b'\t', ..] => return self.show_option(entry, false, out),
            [b'=' | b':', tail @ ..] => (b'=', tail),
            [change @ (b'+' | b'-' | b'^'), b'=', tail @ ..] => (*change, tail),
            _ => return Err(INVALID),
        };
        *s = tail;
        if let Number(_) = kind {
            let n = number(s)
                .map_err(|_| "Invalid number")?
                .ok_or("Invalid number")?;
            if s.first().is_some_and(|b| !blank(b)) {
                return Err("Invalid number");
            }
            let old = self.stored_number(key);
            let n = match change {
                b'+' => old.saturating_add(n),
                b'-' => old.saturating_sub(n),
                b'^' => old.saturating_mul(n),
                _ => n,
            };
            return self.set_number(key, n);
        }
        let new = string(s);
        let old = self.value(key);
        let value = match change {
            b'+' => [old, &new].concat(),
            b'^' => [&new, old].concat(),
            b'-' => {
                let found = old.windows(new.len().max(1)).position(|part| part == new);
                match found {
                    Some(at) => [&old[..at], &old[at + new.len()..]].concat(),
                    None => old.to_vec(),
                }
            }
            _ => new,
        };
        if matches!(key, "paragraphs" | "sections") && !value.units().count().is_multiple_of(2) {
            return Err("Expected character pairs");
        }
        self.settings.strings.insert(key, value);
        Ok(())
    }

    pub(crate) fn set_number(&mut self, key: &'static str, n: usize) -> Result<()> {
        if n == 0 && matches!(key, "tabstop" | "scroll") {
            return Err("Expected positive number");
        }
        // Local resource limit for indentation and display expansion.
        if matches!(key, "shiftwidth" | "tabstop" | "softtabstop") && n > u16::MAX as usize {
            return Err("Column size too large");
        }
        if key == "window" {
            let limit = self.window_limit();
            self.options.window = Some(if n == 0 { limit } else { n.min(limit) });
        } else {
            self.settings.numbers.insert(key, n);
        }
        Ok(())
    }

    fn set_default(&mut self, (key, _, kind): Entry) -> Result<()> {
        match kind {
            Flag(on) => self.set_flag(key, on),
            Number(_) => {
                self.settings.numbers.remove(key);
            }
            Text(_) => {
                self.settings.strings.remove(key);
            }
        }
        Ok(())
    }
}

pub(crate) const INVALID: &str = "Invalid option";
pub(crate) const UNKNOWN_OPTION: &str = "Unknown option";

fn blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}

/// What a flag's name asks for: itself, or with "no" or "inv" before it.
enum Turn {
    On,
    Off,
    Over,
}

/// Check a setting of an option that has one value here.
fn fixed(name: &[u8], rest: &[u8]) -> Result<()> {
    let end = rest.iter().take_while(|b| !blank(b)).count();
    let named = |wanted: &[u8]| {
        FIXED.iter().find(|(name, alias, _)| {
            !wanted.is_empty() && (name.as_bytes() == wanted || alias.as_bytes() == wanted)
        })
    };
    let bare = name.strip_prefix(b"no").unwrap_or(name);
    let Some((_, _, values)) = named(name).or_else(|| named(bare)) else {
        return Err(UNKNOWN_OPTION);
    };
    let asked: &[u8] = match named(name) {
        Some(_) => &rest[..end],
        None if end == 0 => b"no",
        None => return Err(INVALID),
    };
    if values.iter().any(|value| value.as_bytes() == asked) {
        Ok(())
    } else {
        Err("This option has one value here, and it cannot change")
    }
}
