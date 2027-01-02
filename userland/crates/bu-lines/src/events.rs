//! Commands that run by themselves: :autocmd and :augroup, and with them :filetype. Vim's
//! reference manual, autocmd.txt and filetype.txt.
mod given;

use super::{
    kinds,
    names::in_class,
    plugins::Part,
    script::{full_name, THROWN},
    seen,
    settings::Scope,
    startup::Source,
    value::Value,
    Editor, Input, Result, WRITE,
};
use bu_bytes::ByteSlice;
use std::{
    io::{self, Write},
    os::unix::ffi::OsStrExt,
};

/// How sure it is what type a file has: Vim's reference manual, :setfiletype.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Typed {
    #[default]
    No,
    /// FALLBACK: another rule can say so better.
    Perhaps,
    Surely,
}

/// The commands about events.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Events {
    Command,
    Group,
    Do,
    DoAll,
    Types,
    Type,
    /// Make a command, take one away, or take all away.
    Own,
    NotOwn,
    NoOwn,
}

/// The events that are here. The other name that some have comes after the first.
const EVENTS: &[(&str, &str)] = &[
    ("BufAdd", "BufCreate"),
    ("BufDelete", ""),
    ("BufEnter", ""),
    ("BufFilePost", ""),
    ("BufFilePre", ""),
    ("BufHidden", ""),
    ("BufLeave", ""),
    ("BufNew", ""),
    ("BufNewFile", ""),
    ("BufReadCmd", ""),
    ("BufReadPost", "BufRead"),
    ("BufReadPre", ""),
    ("BufUnload", ""),
    ("BufWinEnter", ""),
    ("BufWinLeave", ""),
    ("BufWipeout", ""),
    ("BufWriteCmd", ""),
    ("BufWritePost", ""),
    ("BufWritePre", "BufWrite"),
    ("CmdlineChanged", ""),
    ("CmdlineEnter", ""),
    ("CmdlineLeave", ""),
    ("CmdUndefined", ""),
    ("CmdwinEnter", ""),
    ("CmdwinLeave", ""),
    ("ColorScheme", ""),
    ("ColorSchemePre", ""),
    ("CompleteChanged", ""),
    ("CompleteDone", ""),
    ("CompleteDonePre", ""),
    ("CursorHold", ""),
    ("CursorHoldI", ""),
    ("CursorMoved", ""),
    ("CursorMovedC", ""),
    ("CursorMovedI", ""),
    ("DiffUpdated", ""),
    ("DirChanged", ""),
    ("DirChangedPre", ""),
    ("ExitPre", ""),
    ("FileAppendCmd", ""),
    ("FileAppendPost", ""),
    ("FileAppendPre", ""),
    ("FileChangedRO", ""),
    ("FileReadCmd", ""),
    ("FileReadPost", ""),
    ("FileReadPre", ""),
    ("FileType", ""),
    ("FileWriteCmd", ""),
    ("FileWritePost", ""),
    ("FileWritePre", ""),
    ("FuncUndefined", ""),
    ("InsertChange", ""),
    ("InsertCharPre", ""),
    ("InsertEnter", ""),
    ("InsertLeave", ""),
    ("InsertLeavePre", ""),
    ("ModeChanged", ""),
    ("OptionSet", ""),
    ("QuickFixCmdPost", ""),
    ("QuickFixCmdPre", ""),
    ("QuitPre", ""),
    ("SafeState", ""),
    ("SessionLoadPost", ""),
    ("SessionWritePost", ""),
    ("ShellCmdPost", ""),
    ("ShellFilterPost", ""),
    ("SourceCmd", ""),
    ("SourcePost", ""),
    ("SourcePre", ""),
    ("Syntax", ""),
    ("TabClosed", ""),
    ("TabClosedPre", ""),
    ("TabEnter", ""),
    ("TabLeave", ""),
    ("TabNew", ""),
    ("TerminalOpen", ""),
    ("TerminalWinOpen", ""),
    ("TextChanged", ""),
    ("TextChangedI", ""),
    ("TextChangedP", ""),
    ("TextYankPost", ""),
    ("User", ""),
    ("VimEnter", ""),
    ("VimLeave", ""),
    ("VimLeavePre", ""),
    ("VimResized", ""),
    ("VimResume", ""),
    ("VimSuspend", ""),
    ("WinClosed", ""),
    ("WinEnter", ""),
    ("WinLeave", ""),
    ("WinNew", ""),
    ("WinNewPre", ""),
    ("WinResized", ""),
    ("WinScrolled", ""),
];

/// The other events of Vim. Their commands are kept, for :doautocmd, but nothing leads to them.
const NEVER: &[&str] = &[
    "EncodingChanged",
    "FileChangedShell",
    "FileChangedShellPost",
    "FilterReadPost",
    "FilterReadPre",
    "FilterWritePost",
    "FilterWritePre",
    "FocusGained",
    "FocusLost",
    "GUIEnter",
    "GUIFailed",
    "KeyInputPre",
    "MenuPopup",
    "RemoteReply",
    "SafeStateAgain",
    "SpellFileMissing",
    "StdinReadPost",
    "StdinReadPre",
    "SwapExists",
    "TermChanged",
    "TermResponse",
    "TermResponseAll",
    "TextChangedT",
];

pub(crate) const NO_GROUP: &str = "No such group";
pub(crate) const NO_KIND: &str = "No such group or event";
pub(crate) const NOT_FOR_ALL: &str = "Cannot define autocommands for ALL events";
/// How deep events lead to others.
const DEPTH: usize = 10;

/// What runs when an event comes.
#[derive(Clone, Debug, PartialEq)]
enum Action {
    Command(Vec<u8>),
    /// Find out what type a file is.
    Detect,
    /// Set the options that go with a type, or how its lines are indented.
    Settings,
    Indent,
}

#[derive(Clone, Debug)]
struct Auto {
    group: Vec<u8>,
    event: &'static str,
    /// A pattern for names, or the number of the one file that it is for.
    pattern: Vec<u8>,
    file: Option<usize>,
    once: bool,
    nested: bool,
    /// The file that has it, and the number of the script whose own names it knows.
    from: Option<Vec<u8>>,
    row: usize,
    script: usize,
    action: Action,
}

#[derive(Default)]
pub(crate) struct Registry {
    list: Vec<Auto>,
    /// The groups that have been named, and the one that new commands go to.
    groups: Vec<Vec<u8>>,
    group: Vec<u8>,
    /// How many events lead to the command that runs, and whether it is one of a file type.
    depth: usize,
    /// The same with those that led to a command that waited, so that no ring of them goes on.
    pub(crate) level: usize,
    typing: bool,
    /// Whether these events have found out the type of the file.
    typed: Typed,
    /// Whether a type gives no colors now.
    pub(crate) plain: bool,
    /// The files that got a type while that was so.
    pub(crate) bare: std::collections::HashSet<usize>,
    /// The file of the event whose commands run, and what their patterns are for: its full
    /// name, or a type.
    pub file: Option<Vec<u8>>,
    /// The number that the file had when the event came. A command can go to another one.
    pub number: usize,
    pub about: Option<Vec<u8>>,
    /// Those whose commands wait, and the number and what else goes with the one that runs next.
    /// Each has the level that it came at.
    pub(crate) coming: std::collections::VecDeque<(usize, super::coming::Coming)>,
    pub(crate) told: Option<(usize, Option<Vec<u8>>)>,
    /// The number of a text that is there only until the file of its window is read, which
    /// nobody is told of, and whether the next new file was told of already.
    pub(crate) passing: Option<usize>,
    pub(crate) known: bool,
    /// Commands for an event read the file, or went to another one.
    pub(crate) read: bool,
    /// The command that runs is one of an event, and leads to no other.
    off: bool,
    /// :noautocmd is in front of the command that runs. Measured: then the option filetype
    /// leads to no event either.
    pub none: bool,
}

impl Registry {
    /// Whether a command of an event runs.
    pub(crate) fn runs(&self) -> bool {
        self.depth > 0
    }
    pub(crate) fn is_off(&self) -> bool {
        self.off
    }
}

/// The event that a name stands for.
fn event(name: &[u8]) -> Option<&'static str> {
    // Most events have no other name.
    let same = |own: &str| !own.is_empty() && own.as_bytes().eq_ignore_ascii_case(name);
    let known = EVENTS.iter().find(|(own, other)| same(own) || same(other));
    let never = NEVER.iter().find(|own| same(own));
    known.map(|(own, _)| *own).or(never.copied())
}

/// Measured: whether eventignorewin takes an event.
fn of_window(name: &str) -> bool {
    let kinds = [
        "Buf", "Cursor", "File", "Filter", "Insert", "Text", "WinC", "WinE", "WinL", "WinR", "WinS",
    ];
    name == "ShellFilterPost" || kinds.iter().any(|kind| name.starts_with(kind))
}
/// Whether eventignore, or the option for one window, can have a value.
pub(crate) fn can_ignore(value: &[u8], window: bool) -> bool {
    let value = value.strip_suffix(b",").unwrap_or(value);
    let fits = |word: &[u8]| {
        word.eq_ignore_ascii_case(b"all")
            || !word.is_empty() && event(word).is_some_and(|name| !window || of_window(name))
    };
    value.is_empty() || value.split(|&b| b == b',').all(fits)
}

/// The parts of a list between commas that are not in braces. Fails if a brace has no other one.
fn listed(list: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut depth = 0;
    let mut parts = vec![Vec::new()];
    let mut rest = list;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        let part = parts.last_mut().expect("there is one");
        match (b, tail.split_first()) {
            (b'\\', Some((&next, after))) => {
                part.extend([b, next]);
                rest = after;
                continue;
            }
            (b'{', _) => depth += 1,
            (b'}', _) => depth = usize::checked_sub(depth, 1).ok_or("E219: Missing {.")?,
            (b',', _) if depth == 0 => {
                parts.push(Vec::new());
                continue;
            }
            _ => {}
        }
        part.push(b);
    }
    if depth > 0 {
        return Err("E220: Missing }.");
    }
    parts.retain(|part| !part.is_empty());
    Ok(parts)
}

/// Whether a pattern fits a name: Vim's reference manual, file-pattern. Without a slash it is for
/// the last part of the name, and with one for all of it, or for the full name.
fn fits(pattern: &[u8], name: &[u8], full: &[u8]) -> bool {
    if pattern.contains(&b'/') {
        return fits_all(pattern, name) || fits_all(pattern, full);
    }
    let start = name.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
    fits_all(pattern, &name[start..])
}
/// Whether a pattern fits all of a name. All the ways to match go on side by side, so that
/// braces do not multiply the work, however many alternatives they make together.
pub(crate) fn fits_all(pattern: &[u8], name: &[u8]) -> bool {
    // Where in the name the pattern can be so far.
    let mut here = vec![false; name.len() + 1];
    here[0] = true;
    // For each brace that is open, where it could start, and where its alternatives could end.
    let mut open: Vec<[Vec<bool>; 2]> = Vec::new();
    let widths = |at: usize| name[at..].units().next().map_or(0, |unit| unit.width());
    let step = |here: &[bool], fits: &dyn Fn(usize, usize) -> bool| {
        let mut next = vec![false; here.len()];
        for at in (0..name.len()).filter(|&at| here[at]) {
            let width = widths(at);
            if fits(at, width) {
                next[at + width] = true;
            }
        }
        next
    };
    let byte = |here: &[bool], b: u8| {
        let mut next = vec![false; here.len()];
        for at in (0..name.len()).filter(|&at| here[at] && name[at] == b) {
            next[at + 1] = true;
        }
        next
    };
    let join = |all: &mut Vec<bool>, more: &[bool]| {
        all.iter_mut().zip(more).for_each(|(a, b)| *a |= b);
    };
    let mut at = 0;
    while let Some(&b) = pattern.get(at) {
        at += 1;
        match b {
            b'\\' if at < pattern.len() => {
                here = byte(&here, pattern[at]);
                at += 1;
            }
            b'{' => {
                let none = vec![false; here.len()];
                open.push([here.clone(), none]);
            }
            b',' if !open.is_empty() => {
                if let Some([start, ends]) = open.last_mut() {
                    join(ends, &here);
                    here.clone_from(start);
                }
            }
            b'}' if !open.is_empty() => {
                if let Some([_, ends]) = open.pop() {
                    join(&mut here, &ends);
                }
            }
            b'*' => {
                let mut any = false;
                for place in &mut here {
                    any |= *place;
                    *place = any;
                }
            }
            b'?' => here = step(&here, &|_, _| true),
            b'[' => match in_class(&pattern[at - 1..], b"") {
                Some((length, _)) => {
                    let class = &pattern[at - 1..];
                    at += length - 1;
                    here = step(&here, &|at, width| {
                        in_class(class, &name[at..at + width]).is_some_and(|found| found.1)
                    });
                }
                None => here = byte(&here, b),
            },
            _ => here = byte(&here, b),
        }
    }
    here[name.len()]
}

/// The next word of the arguments.
fn word<'a>(s: &mut &'a [u8]) -> &'a [u8] {
    let text = s.trim_ascii_start();
    let end = text.iter().position(u8::is_ascii_whitespace);
    let (word, rest) = text.split_at(end.unwrap_or(text.len()));
    *s = rest.trim_ascii_start();
    word
}

/// The command that gives the options of a type the values again that they had.
fn undone(settings: &str) -> Vec<u8> {
    let mut command = b"setlocal".to_vec();
    // A backslash keeps a blank in a value.
    let settings = settings.replace("\\ ", "");
    for word in settings.split_ascii_whitespace() {
        let name = word.split(|c: char| !c.is_ascii_alphabetic()).next();
        let name = name.unwrap_or_default();
        let on = name
            .strip_prefix("no")
            .filter(|name| super::settings::is_flag(name));
        command.extend([b" ", on.unwrap_or(name).as_bytes(), b"<"].concat());
    }
    command
}

impl Editor {
    pub(crate) fn has_event(&self, name: &[u8]) -> bool {
        if let Some(name) = name.strip_prefix(b"#") {
            return event(name).is_some_and(|event| !NEVER.contains(&event));
        }
        // Vim's reference manual, exists(): a group, an event, and a pattern as it was typed.
        let mut parts = name.split(|&b| b == b'#').peekable();
        let is_group = |name: &&[u8]| self.events.groups.iter().any(|group| group == name);
        let group = parts.next_if(is_group);
        let Some(name) = parts.next() else {
            return group.is_some();
        };
        let pattern = parts.next();
        event(name).is_some_and(|event| {
            self.events.list.iter().any(|auto| {
                auto.event == event
                    && group.is_none_or(|group| auto.group == group)
                    && pattern.is_none_or(|pattern| auto.pattern == pattern)
            })
        })
    }

    /// :augroup.
    pub(crate) fn augroup(&mut self, args: &[u8], bang: bool, out: &mut dyn Write) -> Result<()> {
        let events = &mut self.events;
        if bang {
            let Some(at) = events.groups.iter().position(|group| group == args) else {
                return Err(self.blame(args, NO_GROUP));
            };
            events.groups.remove(at);
            events.list.retain(|auto| auto.group != args);
            return Ok(());
        }
        if args.is_empty() {
            let mut all = seen(&events.groups.join(&b"  "[..])).into_owned();
            all.push(b'\n');
            return out.write_all(&all).map_err(|_| WRITE);
        }
        if args.eq_ignore_ascii_case(b"end") {
            events.group.clear();
            return Ok(());
        }
        if !events.groups.iter().any(|group| group == args) {
            events.groups.push(args.to_vec());
        }
        events.group = args.to_vec();
        Ok(())
    }

    /// Whether a bar comes before :autocmd names a pattern.
    pub(crate) fn bar_before_pattern(&self, args: &[u8]) -> bool {
        let mut rest = args.trim_ascii_start();
        self.group_first(&mut rest);
        let names = word(&mut rest);
        names.contains(&b'|') || rest.starts_with(b"|")
    }

    /// The group that a command names first, if it does.
    fn group_first(&self, s: &mut &[u8]) -> Option<Vec<u8>> {
        let mut rest = *s;
        let name = word(&mut rest);
        let group = self.events.groups.iter().find(|group| *group == name)?;
        *s = rest;
        Some(group.clone())
    }

    /// :autocmd.
    pub(crate) fn autocmd(&mut self, args: &[u8], bang: bool, out: &mut dyn Write) -> Result<()> {
        let mut s = args.trim_ascii_start();
        let named = self.group_first(&mut s);
        let group = named.clone().unwrap_or_else(|| self.events.group.clone());
        let names = word(&mut s);
        let mut unknown = None;
        let mut chosen: Vec<&'static str> = Vec::new();
        for name in names.split(|&b| b == b',').filter(|name| !name.is_empty()) {
            match event(name) {
                _ if name == b"*" => chosen.extend(EVENTS.iter().map(|(name, _)| name)),
                Some(event) => chosen.push(event),
                None => unknown = Some(name.to_vec()),
            }
        }
        let patterns = word(&mut s);
        let mut own = Vec::new();
        for pattern in listed(patterns).map_err(|error| self.blame(patterns, error))? {
            // Vim's reference manual, autocmd-buflocal.
            let number = match pattern.strip_prefix(b"<buffer") {
                Some(b">") => Some(self.number),
                Some([b'=', digits @ .., b'>']) => {
                    let number = std::str::from_utf8(digits)
                        .ok()
                        .and_then(|n| n.parse().ok());
                    Some(number.ok_or("Invalid argument")?)
                }
                _ => None,
            };
            own.push(match (number, &pattern[..]) {
                (Some(_), _) => (pattern, number),
                (None, [b'~' | b'$', ..]) => (super::files::expanded(&pattern), None),
                _ => (pattern, None),
            });
        }
        let (mut once, mut nested) = (false, false);
        loop {
            let mut rest = s;
            match word(&mut rest) {
                b"++once" => once = true,
                b"++nested" | b"nested" => nested = true,
                _ => break,
            }
            s = rest;
        }
        if names == b"*" && !s.is_empty() {
            return Err(NOT_FOR_ALL);
        }
        let chosen_all = names.is_empty() || names == b"*";
        if !bang && s.is_empty() && unknown.is_none() {
            return self.list_events(named.as_deref(), &chosen, patterns, out);
        }
        if bang {
            self.events.list.retain(|auto| {
                let gone = auto.group == group
                    && (chosen_all || chosen.contains(&auto.event))
                    && (own.is_empty() || own.iter().any(|(pattern, _)| *pattern == auto.pattern));
                !gone
            });
        }
        if !s.is_empty() {
            let from = self.sources.last().and_then(|source| source.file.clone());
            let row = self.sources.last().map_or(0, |source| source.row);
            for &event in &chosen {
                for (pattern, file) in &own {
                    self.events.list.push(Auto {
                        group: group.clone(),
                        event,
                        pattern: pattern.clone(),
                        file: *file,
                        once,
                        nested,
                        from: from.clone(),
                        row,
                        script: self.script,
                        action: Action::Command(s.to_vec()),
                    });
                }
            }
        }
        match unknown {
            Some(name) => Err(self.blame(&name, NO_KIND)),
            None => Ok(()),
        }
    }

    fn list_events(
        &self,
        group: Option<&[u8]>,
        chosen: &[&str],
        patterns: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut text = b"--- Autocommands ---\n".to_vec();
        for event in EVENTS.iter().map(|(event, _)| event).chain(NEVER) {
            let mut before = None;
            let mut shown: &[u8] = b"";
            for auto in &self.events.list {
                let Action::Command(command) = &auto.action else {
                    continue;
                };
                let listed = auto.event == *event
                    && (chosen.is_empty() || chosen.contains(event))
                    && group.is_none_or(|group| auto.group == group)
                    && (patterns.is_empty() || patterns == b"*" || auto.pattern == patterns);
                if !listed {
                    continue;
                }
                if before != Some(&auto.group) {
                    if !auto.group.is_empty() {
                        text.extend([&auto.group[..], b"  "].concat());
                    }
                    text.extend([event.as_bytes(), b"\n"].concat());
                    (before, shown) = (Some(&auto.group), b"");
                }
                let name = if shown == auto.pattern {
                    b""
                } else {
                    &auto.pattern[..]
                };
                shown = &auto.pattern;
                let mut line = [b"    ", name].concat();
                line.resize(line.len().max(if line.len() < 14 { 14 } else { 0 }), b' ');
                if name.len() >= 10 {
                    line.push(b'\n');
                    line.extend([b' '; 14]);
                }
                text.extend([&line[..], command, b"\n"].concat());
            }
        }
        out.write_all(&seen(&text)).map_err(|_| WRITE)
    }

    /// Whether an event has commands that would run now.
    pub fn awaits(&self, name: &str) -> bool {
        let events = &self.events;
        !events.off
            && !events.none
            && self.options.ex
            && events.list.iter().any(|a| a.event == name)
            && !self.ignores(name)
    }
    /// Whether eventignore or eventignorewin keeps the commands of an event from running.
    fn ignores(&self, name: &str) -> bool {
        let has = |option: &str| {
            let mut words = self.value(option).split(|&b| b == b',');
            words.any(|word| word.eq_ignore_ascii_case(b"all") || event(word) == Some(name))
        };
        has("eventignore") || of_window(name) && has("eventignorewin")
    }
    /// Whether it has some for this file.
    pub(crate) fn awaits_for(&self, name: &str, file: &[u8]) -> bool {
        let full = super::absolute(file);
        let mut all = self.events.list.iter().filter(|auto| auto.event == name);
        self.awaits(name) && all.any(|auto| fits(&auto.pattern, file, &full))
    }
    /// Run the commands for an event of a file.
    pub fn fire(&mut self, name: &str, file: &[u8], out: &mut dyn Write) -> Result<()> {
        if self.has_coming() {
            self.run_coming(out)?;
        }
        match self.awaits(name) {
            true => self.run_event(name, None, file, out).map(drop),
            false => Ok(()),
        }
    }
    /// Run the commands for an event that comes before a file is used, and tell the name that
    /// this file has after them: they can go to another folder. Measured: a name is that of
    /// a file in the folder where it was typed.
    pub(crate) fn fire_before(
        &mut self,
        event: &str,
        about: &[u8],
        name: &[u8],
        out: &mut dyn Write,
    ) -> Result<Vec<u8>> {
        let folder = || std::env::current_dir().ok();
        let (before, whole) = (folder(), super::recovery::key(name));
        self.fire(event, about, out)?;
        let now = folder();
        if now == before || name.is_empty() {
            return Ok(name.to_vec());
        }
        let now = now.unwrap_or_default();
        Ok(super::names::under(
            &whole?,
            now.as_os_str().as_bytes(),
            b"",
        ))
    }
    /// Run what is to be done at the end.
    pub fn leave(&mut self, out: &mut dyn Write) {
        let quit = std::mem::take(&mut self.quit);
        // The windows are still there, so that a session can be written.
        for event in ["BufWinLeave", "BufUnload"] {
            let mut files = match event {
                _ if !self.awaits(event) => Vec::new(),
                "BufUnload" => self.loaded(),
                _ => {
                    let mut all = self.windows_now(out).unwrap_or_default();
                    all.sort_by_key(|shape| (shape.page, shape.number));
                    all.iter().map(|shape| shape.file).collect()
                }
            };
            let mut seen = std::collections::HashSet::new();
            files.retain(|&file| seen.insert(file));
            for file in files {
                let name = self.name_of(file).unwrap_or_default().to_vec();
                if let Err(error) = self.fire_of(event, &name, file, out) {
                    // The editor ends all the same.
                    let _ = self.report(error, out);
                }
            }
        }
        for event in ["VimLeavePre", "VimLeave"] {
            let name = self.name.clone();
            if let Err(error) = self.fire(event, &name, out) {
                // The editor ends all the same.
                let _ = self.report(error, out);
            }
        }
        self.end_jobs();
        self.quit = quit;
    }
    /// Run something that has nothing to do with the command that runs now, if one does.
    pub(crate) fn apart_from_all<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let branches = std::mem::take(&mut self.branches);
        let forced = std::mem::take(&mut self.forced);
        let ended = std::mem::take(&mut self.ended);
        let (here, frames) = (self.here.take(), std::mem::take(&mut self.frames));
        let (script, trying) = (self.script, std::mem::take(&mut self.trying));
        let (note, quiet, hushed) = (self.take_note(), self.quiet, self.hushed);
        let result = run(self);
        self.branches = branches;
        (self.forced, self.ended) = (forced, ended);
        (self.here, self.frames) = (here, frames);
        (self.script, self.trying) = (script, trying);
        if self.note.is_empty() || !note.is_empty() {
            self.note = note;
        }
        (self.quiet, self.hushed) = (quiet, hushed);
        self.reported = None;
        result
    }
    pub(crate) fn run_event(
        &mut self,
        name: &str,
        group: Option<&[u8]>,
        file: &[u8],
        out: &mut dyn Write,
    ) -> Result<bool> {
        let (number, about) = self.events.told.take().unwrap_or((self.number, None));
        if self.ignores(name) {
            return Ok(false);
        }
        let theme = name.starts_with("ColorScheme");
        // What the patterns are for: the file, or what the event says of it.
        let matched = about.clone();
        let full = match (name, about) {
            (_, Some(about)) => about,
            ("FileType" | "User" | "MenuPopup", _) => file.to_vec(),
            _ if theme => file.to_vec(),
            _ if file.is_empty() => Vec::new(),
            _ => super::absolute(file),
        };
        if self.events.level >= DEPTH {
            return Err("Events lead to each other too deeply");
        }
        if self.events.depth == 0 && name != "FileType" {
            self.events.typed = Typed::No;
        }
        let wanted = |auto: &Auto| {
            auto.event == name
                && group.is_none_or(|group| auto.group == group)
                && auto.file.is_none_or(|own| own == number)
                && (auto.file.is_some()
                    || fits(&auto.pattern, matched.as_deref().unwrap_or(file), &full))
        };
        let list: Vec<Auto> = self
            .events
            .list
            .iter()
            .filter(|a| wanted(a))
            .cloned()
            .collect();
        if list.is_empty() {
            return Ok(false);
        }
        self.events.list.retain(|auto| !(auto.once && wanted(auto)));
        let own = match name {
            "FileType" => self.name.clone(),
            _ if theme => self.name.clone(),
            _ => file.to_vec(),
        };
        let before = std::mem::replace(&mut self.events.file, Some(own));
        let about = std::mem::replace(&mut self.events.about, Some(full));
        let number = std::mem::replace(&mut self.events.number, number);
        let branches = std::mem::take(&mut self.branches);
        // Its ++ff and the like, and :finish, are those of the command that led here.
        let forced = std::mem::take(&mut self.forced);
        let ended = std::mem::take(&mut self.ended);
        let (here, frames) = (self.here.take(), std::mem::take(&mut self.frames));
        let (script, trying) = (self.script, self.trying);
        let (note, quiet, hushed) = (self.take_note(), self.quiet, self.hushed);
        let mut result = self.say_pending(out);
        let mut thrown = false;
        for auto in list {
            self.events.depth += 1;
            self.events.level += 1;
            // Commands of an event lead to no other, if they do not say so.
            let off = std::mem::replace(&mut self.events.off, !auto.nested);
            let done = match &auto.action {
                Action::Detect => self.find_type(true, out),
                Action::Settings => self.set_type_options(file, true, out),
                Action::Indent => self.set_type_options(file, false, out),
                Action::Command(command) => {
                    let place = format!("{name} Autocommands for \"");
                    let place = [place.as_bytes(), &auto.pattern, b"\""].concat();
                    self.sources.push(Source {
                        file: auto.from.clone(),
                        from: (0, auto.row),
                        ..Source::other(&place)
                    });
                    let mut nobody = io::empty();
                    let mut typed = Input::typed(&mut nobody);
                    let mut nothing = io::empty();
                    self.script = auto.script;
                    let new = self.speak_as(auto.script);
                    let done = self.execute(command, &mut typed.within(&mut nothing), out);
                    self.speak(new);
                    let done = done.and(self.say_pending(out));
                    let ended = std::mem::take(&mut self.ended) || self.quit;
                    let open = self.branches.last().map(super::script::Branch::missing);
                    let done = done.and(open.filter(|_| !ended).map_or(Ok(()), Err));
                    self.branches.clear();
                    self.trying = trying;
                    let done = match done {
                        Err(error) if self.trying > 0 => {
                            Err(self.caught_error(error, &full_name(command)))
                        }
                        done => done,
                    };
                    // Measured: an exception ends the command that led here, before a write
                    // that is the write itself. An error that nothing tries only says so.
                    thrown = done == Err(THROWN);
                    let said = !thrown || self.muted.is_some() && self.trying == 0;
                    let done = match done {
                        Err(error) if !self.aborted && said && self.muted.is_some() => {
                            self.pass_over(error, &mut io::sink())
                        }
                        Err(error) if !self.aborted && said => self.report(error, out),
                        done => done,
                    };
                    self.sources.pop();
                    done
                }
            };
            self.events.off = off;
            self.events.depth -= 1;
            self.events.level -= 1;
            result = result.and(done);
            if self.quit || self.aborted || thrown {
                break;
            }
        }
        self.reported = None;
        (self.forced, self.ended) = (forced, ended);
        (self.here, self.frames, self.branches) = (here, frames, branches);
        (self.script, self.trying) = (script, trying);
        (self.events.file, self.events.about) = (before, about);
        self.events.number = number;
        (self.note, self.quiet, self.hushed) = (note, quiet, hushed);
        if self.events.level == 0 {
            // At the start of the editor no command line is around the event, which would give
            // the line of an empty text back.
            self.settle_text();
        }
        result.map(|()| true)
    }

    /// :doautocmd, which runs the commands of an event.
    pub(crate) fn do_event(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut s = args.trim_ascii_start();
        if s.starts_with(b"<nomodeline>") {
            word(&mut s);
        }
        let group = self.group_first(&mut s);
        let name = word(&mut s);
        let Some(event) = event(name) else {
            return Err(self.blame(name, NO_KIND));
        };
        if self.events.none {
            return Ok(());
        }
        let file = match (s, event) {
            (b"", "FileType") => self.value("filetype").to_vec(),
            (b"", _) => self.name.clone(),
            _ => s.to_vec(),
        };
        if !self.run_event(event, group.as_deref(), &file, out)? {
            let what = [event.as_bytes(), b" ", s].concat();
            let what = String::from_utf8_lossy(what.trim_ascii_end()).into_owned();
            self.note = format!("No matching autocommands: {what}");
        }
        Ok(())
    }

    /// :doautoall, which runs them in each file that has its text here.
    pub(crate) fn do_event_everywhere(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        for file in self.loaded() {
            self.checkpoint()?;
            let run = |editor: &mut Self| editor.do_event(args, out);
            self.there_do(file, run).unwrap_or(Ok(()))?;
            self.note.clear();
        }
        Ok(())
    }

    /// :filetype.
    pub(crate) fn filetype(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let groups: [(&[u8], &'static str, Action); 4] = [
            (b"filetypedetect", "BufNewFile", Action::Detect),
            (b"filetypedetect", "BufReadPost", Action::Detect),
            (b"filetypeplugin", "FileType", Action::Settings),
            (b"filetypeindent", "FileType", Action::Indent),
        ];
        let is_on = |editor: &Self, action: &Action| {
            editor.events.list.iter().any(|auto| auto.action == *action)
        };
        if args.is_empty() {
            let word = |action| if is_on(self, &action) { "ON" } else { "OFF" };
            let (detect, plugin) = (word(Action::Detect), word(Action::Settings));
            let indent = word(Action::Indent);
            let line = format!("filetype detection:{detect}  plugin:{plugin}  indent:{indent}\n");
            return out.write_all(line.as_bytes()).map_err(|_| WRITE);
        }
        let (mut plugin, mut indent) = (false, false);
        let mut turn = None;
        for word in args.split(u8::is_ascii_whitespace) {
            match word {
                b"" => {}
                b"plugin" => plugin = true,
                b"indent" => indent = true,
                b"on" => turn = Some(true),
                b"off" => turn = Some(false),
                b"detect" => {
                    turn = Some(true);
                    self.find_type(true, out)?;
                }
                _ => return Err("Invalid argument"),
            }
        }
        let on = turn.ok_or("Invalid argument")?;
        for (group, event, action) in groups {
            let asked = match action {
                Action::Settings => plugin,
                Action::Indent => indent,
                _ => on || !(plugin || indent),
            };
            if !asked {
                continue;
            }
            // Plug-ins ask for these.
            let known: &[u8] = match action {
                Action::Settings => b"g:did_load_ftplugin",
                Action::Indent => b"g:did_indent_on",
                _ => b"g:did_load_filetypes",
            };
            match on {
                true => self.set_variable(known, Value::Number(1))?,
                false => drop(self.forget_variable(known)),
            }
            if !on {
                self.events.list.retain(|auto| auto.action != action);
            } else if !self
                .events
                .list
                .iter()
                .any(|a| a.action == action && a.event == event)
            {
                self.events.list.push(Auto {
                    group: group.to_vec(),
                    event,
                    pattern: b"*".to_vec(),
                    file: None,
                    once: false,
                    nested: false,
                    from: None,
                    row: 0,
                    script: 0,
                    action,
                });
            }
        }
        if on {
            self.own_types(out)?;
        }
        Ok(())
    }

    /// The user's own rules for the types of files. Vim's reference manual, new-filetype.
    fn own_types(&mut self, out: &mut dyn Write) -> Result<()> {
        if self
            .events
            .groups
            .iter()
            .any(|group| group == b"filetypedetect")
        {
            return Ok(());
        }
        self.events.groups.push(b"filetypedetect".to_vec());
        self.as_types(|editor| {
            // The first rules that fit say what the type is, and the last ones what else it is.
            editor.read_own(editor.own_files(&["filetype.vim"], Part::All), out)?;
            let events = &mut editor.events.list;
            let is_own = |auto: &Auto| auto.action == Action::Detect;
            let (own, others): (Vec<_>, Vec<_>) = events.drain(..).partition(is_own);
            events.extend(others.into_iter().chain(own));
            editor.read_own(editor.own_files(&["ftdetect/*.vim"], Part::All), out)
        })
    }
    /// Run something whose events are those that find out types.
    pub(crate) fn as_types<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let before = std::mem::replace(&mut self.events.group, b"filetypedetect".to_vec());
        let result = run(self);
        self.events.group = before;
        result
    }
    /// Whether :filetype on is what holds.
    pub(crate) fn finds_types(&self) -> bool {
        self.events
            .list
            .iter()
            .any(|auto| auto.action == Action::Detect)
    }

    /// Find out what type the file is, if nothing has said so yet.
    /// `own` says whether the user's own files that look at the text have a say.
    pub(crate) fn find_type(&mut self, own: bool, out: &mut dyn Write) -> Result<()> {
        if own && self.events.typed != Typed::No || !own && !self.value("filetype").is_empty() {
            return Ok(());
        }
        if self.value("buftype") == b"help" {
            return self.set_type(b"help", out);
        }
        let nothing = self.name.is_empty() && self.buffer.is_empty();
        if own && !nothing && kinds::type_of(&self.name, b"", b"").is_none() {
            // Those of the user's own that look at the text.
            self.read_own(self.own_files(&["scripts.vim"], Part::All), out)?;
            if self.events.typed != Typed::No {
                return Ok(());
            }
        }
        let line = |row| self.buffer.line(row).unwrap_or_default();
        let kind = kinds::type_of(&self.name, line(1), line(2));
        let kind = kind.or_else(|| {
            let comment = (1..=5).any(|row| line(row).starts_with(b"#"));
            comment.then_some("conf")
        });
        let Some(kind) = kind else { return Ok(()) };
        self.set_type(kind.as_bytes(), out)?;
        // Another rule can know more than that.
        if kind == "conf" && kinds::type_of(&self.name, b"", b"").is_none() {
            self.events.typed = Typed::Perhaps;
        }
        Ok(())
    }
    /// Whether the events that run now have found out the type for sure.
    pub(crate) fn has_type(&self) -> bool {
        self.events.depth > 0 && self.events.typed == Typed::Surely
    }
    /// :setfiletype, which leaves a type that is known.
    pub(crate) fn set_new_type(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let kind = args.strip_prefix(b"FALLBACK ");
        if self.has_type() {
            return Ok(());
        }
        self.set_type(kind.unwrap_or(args).trim_ascii(), out)?;
        if kind.is_some() {
            self.events.typed = Typed::Perhaps;
        }
        Ok(())
    }
    fn set_type(&mut self, kind: &[u8], out: &mut dyn Write) -> Result<()> {
        self.set_options(Scope::Local, &[b"filetype=", kind].concat(), out)
    }
    /// Run what goes with a type that the option filetype has got.
    pub(crate) fn type_changed(&mut self, out: &mut dyn Write) -> Result<()> {
        if std::mem::replace(&mut self.events.typing, true) {
            return Ok(());
        }
        self.events.typed = Typed::Surely;
        let off = std::mem::replace(&mut self.events.off, false);
        let kind = self.value("filetype").to_vec();
        if self.colors.on && self.events.plain {
            self.events.bare.insert(self.number);
        } else if self.colors.on && !self.colors.manual {
            self.events.bare.remove(&self.number);
            self.set_text("syntax", kind.clone());
        }
        // Measured: what is said of the option itself comes after these.
        let waiting = std::mem::take(&mut self.events.coming);
        let mut result = Ok(());
        if self.colors.on && !self.events.plain && !self.colors.manual {
            result = self.load_syntax(out);
            self.tell_syntax();
        }
        let result = result.and(self.fire("FileType", &kind, out));
        for (at, one) in waiting.into_iter().enumerate() {
            self.events.coming.insert(at, one);
        }
        self.events.off = off;
        self.events.typing = false;
        result
    }
    /// The options that go with a type here, and around them the user's own files for it. A type
    /// with dots is one after the other.
    fn set_type_options(&mut self, kind: &[u8], plugin: bool, out: &mut dyn Write) -> Result<()> {
        // The user's own file can say that it is all there is.
        let (last_word, undo): (&[u8], &[u8]) = match plugin {
            true => (b"b:did_ftplugin", b"b:undo_ftplugin"),
            false => (b"b:did_indent", b"b:undo_indent"),
        };
        // What the last type did goes first: Vim's reference manual, undo_ftplugin.
        if let Some(command) = self.variable(undo).and_then(|value| value.text().ok()) {
            self.forget_variable(undo);
            let mut nobody = io::empty();
            self.execute(&command, &mut Input::typed(&mut nobody), out)?;
        }
        self.forget_variable(last_word);
        if !plugin && !self.value("indentexpr").is_empty() {
            self.set_options(Scope::Local, b"indentexpr=", out)?;
        }
        let of_name = |b: &u8| b.is_ascii_alphanumeric() || b"_-".contains(b);
        for name in kind.split(|&b| b == b'.') {
            let Some(name) = std::str::from_utf8(name)
                .ok()
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            if !name.bytes().all(|b| of_name(&b)) {
                continue;
            }
            let (settings, places) = match plugin {
                true => (
                    kinds::settings(name),
                    vec![
                        format!("ftplugin/{name}.vim"),
                        format!("ftplugin/{name}_*.vim"),
                        format!("ftplugin/{name}/*.vim"),
                    ],
                ),
                false => (kinds::indents(name), vec![format!("indent/{name}.vim")]),
            };
            let places: Vec<_> = places.iter().map(|place| &place[..]).collect();
            self.read_own(self.own_files(&places, Part::Before), out)?;
            if !settings.is_empty() && !self.has_variable(last_word) {
                self.set_options(Scope::Local, settings.as_bytes(), out)?;
                if plugin {
                    self.set_text_here("commentstring", kinds::comment(name, settings));
                }
                self.set_variable(last_word, Value::Number(1))?;
                let mut command = undone(settings);
                if plugin {
                    command.extend_from_slice(b" commentstring<");
                }
                if let Some(pairs) = kinds::pairs(name).filter(|_| plugin) {
                    // The text is over more than one line there.
                    let words = pairs.replace("\\\n", "").into_bytes();
                    self.set_variable(b"b:match_words", Value::Text(words))?;
                    command.extend_from_slice(b" | unlet! b:match_words");
                }
                self.set_variable(undo, Value::Text(command))?;
            }
            self.read_own(self.own_files(&places, Part::After), out)?;
        }
        Ok(())
    }
}

/// The names of all events, also of those that never happen here.
pub(crate) fn names() -> Vec<&'static str> {
    let own = EVENTS.iter().flat_map(|(name, other)| [*name, *other]);
    let own = own.filter(|name| !name.is_empty());
    own.chain(NEVER.iter().copied()).collect()
}
impl Editor {
    /// The names of the groups of :augroup.
    pub(crate) fn group_names(&self) -> Vec<Vec<u8>> {
        self.events.groups.clone()
    }
}
