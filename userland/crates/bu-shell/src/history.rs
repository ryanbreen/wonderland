//! The command history of bash: the variables and the file that bash(1)
//! lists under HISTORY, the expansion of `!`, and the built-ins `history`
//! and `fc`.
use crate::{
    ast::Bytes,
    builtins::{letters, usage, write_out},
    exec,
    fc::{self, SHOWN},
    input::Input,
    joined::{Between, Lines},
    pattern::Pattern,
    prompt::now,
    shell::{Flow, Opt, Shell},
    toggles::Toggle,
};
use bu_diag::{file_error, FAILURE};
use bu_prompt::{
    expansion::{self, Memory, Rules},
    history::{Entry, History},
};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    time::Duration,
};

/// How many commands the history keeps unless `HISTSIZE` says.
const SIZE: &[u8] = b"500";

#[derive(Default)]
pub struct Past {
    pub list: History,
    /// What an expansion can use again.
    pub memory: Memory,
    /// Whether the file has been read.
    open: bool,
    /// How many of the last commands the file does not have.
    fresh: usize,
    /// How many lines of the file have been read.
    lines: usize,
    /// The lines of the command that is being read.
    reading: Lines,
    /// Whether that command is the last one in the list.
    recorded: bool,
    /// Whether `fc -s` runs the line again. A list that this one writes has
    /// its own entry as well.
    again: bool,
}

fn path(name: &[u8]) -> PathBuf {
    OsStr::from_bytes(name).into()
}

/// The time in a line of the file such as `#1700000000`.
fn stamp(line: &[u8]) -> Option<i64> {
    let digits = line.strip_prefix(b"#")?;
    let known = !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(digits)
        .ok()?
        .parse()
        .ok()
        .filter(|_| known)
}

/// The commands in the lines of a file. With `times`, those after a time are
/// one command, if the first line is one.
fn entries(lines: &[&[u8]], times: bool) -> Vec<Entry> {
    let whole = times && lines.first().is_some_and(|line| stamp(line).is_some());
    let mut out: Vec<Entry> = Vec::new();
    let mut time = None;
    let mut starts = true;
    for line in lines {
        if let Some(seconds) = stamp(line) {
            (time, starts) = (Some(seconds), true);
            continue;
        }
        match out.last_mut() {
            Some(entry) if whole && !starts => {
                entry.text.push(b'\n');
                entry.text.extend(*line);
            }
            _ if line.is_empty() => continue,
            _ => out.push(Entry::new(line, Some(time.take().unwrap_or_else(now)))),
        }
        starts = false;
    }
    out
}

fn lines(text: &[u8]) -> Vec<&[u8]> {
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    if text.is_empty() {
        return Vec::new();
    }
    text.split(|&b| b == b'\n').collect()
}

fn count_lines(text: &[u8]) -> usize {
    text.iter().filter(|&&b| b == b'\n').count()
}

/// How often a shell looks whether the file is free, and how long it waits
/// after each time.
const TRIES: usize = 50;
const WAIT: Duration = Duration::from_millis(10);

/// Keep other shells from changing the file as long as the result lives. One
/// that holds it for long, and a file system without locks, do not keep this
/// shell from its work.
fn hold(name: &Path) -> Option<File> {
    for _ in 0..TRIES {
        if !fs::metadata(name).ok()?.is_file() {
            return None;
        }
        let file = File::open(name).ok()?;
        match bu_sys::lock_exclusive(file.as_fd()) {
            Ok(()) => {
                // Another shell can have put a new file in its place.
                let place = |file: fs::Metadata| (file.dev(), file.ino());
                let now = fs::metadata(name).ok().map(place);
                if now == file.metadata().ok().map(place) {
                    return Some(file);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(WAIT),
            Err(_) => return None,
        }
    }
    None
}

/// Add text to the end of a file.
fn append(name: &Path, text: &[u8]) -> io::Result<()> {
    let _held = hold(name);
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(name);
    file?.write_all(text)
}

/// Replace the text of a file. Whoever reads it meanwhile, and a failure,
/// find the old text.
fn replace(name: &Path, text: &[u8], mode: Option<u32>) -> io::Result<()> {
    let name = fs::canonicalize(name).unwrap_or_else(|_| name.into());
    let old = fs::metadata(&name).ok();
    let own = old
        .as_ref()
        .is_none_or(|old| old.uid() == bu_sys::user_ids().1);
    let mode = mode.or(old.as_ref().map(|old| old.mode() & 0o7777));
    if own
        && old
            .as_ref()
            .is_none_or(|old| old.is_file() && old.nlink() == 1)
    {
        let mut new = name.clone().into_os_string();
        new.push(format!("-{:05}.tmp", std::process::id()));
        let made = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new);
        if let Ok(mut file) = made {
            let mode = fs::Permissions::from_mode(mode.unwrap_or(0o600));
            let done = file
                .write_all(text)
                .and_then(|()| file.set_permissions(mode))
                .and_then(|()| fs::rename(&new, &name));
            if done.is_err() {
                // Nothing else is there to do about it.
                let _ = fs::remove_file(&new);
            }
            return done;
        }
    }
    fs::write(&name, text)
}

/// Keep only the last commands of a file, with their times.
fn shorten(name: &Path, most: usize) -> io::Result<()> {
    if !fs::metadata(name)?.is_file() {
        return Ok(());
    }
    let _held = hold(name);
    let text = fs::read(name)?;
    let all = lines(&text);
    let commands = || all.iter().filter(|line| stamp(line).is_none()).count();
    if commands() <= most {
        return Ok(());
    }
    let mut left = most;
    let mut start = all.len();
    while start > 0 {
        let is_time = stamp(all[start - 1]).is_some();
        if !is_time {
            if left == 0 {
                break;
            }
            left -= 1;
        } else if start == all.len() {
            break;
        }
        start -= 1;
    }
    let mut kept = all[start..].join(&b'\n');
    if !kept.is_empty() {
        kept.push(b'\n');
    }
    replace(name, &kept, None)
}

/// Text that a pattern takes as it is.
fn escaped(text: &[u8]) -> Bytes {
    text.iter().flat_map(|&b| [b'\\', b]).collect()
}

// The list.

impl Shell {
    /// The size in a variable, without one for no limit.
    fn history_size(&self, name: &[u8]) -> Option<usize> {
        let value = self.value(name)?;
        let number: i64 = std::str::from_utf8(&value).ok()?.trim().parse().ok()?;
        usize::try_from(number).ok()
    }

    fn history_file(&self) -> Option<Bytes> {
        self.value(b"HISTFILE")
    }

    /// Whether the file has the times of the commands.
    fn keeps_times(&self) -> bool {
        self.value(b"HISTTIMEFORMAT").is_some()
    }

    /// Read the history file, when the shell starts to keep a history.
    pub fn load_history(&mut self) {
        if std::mem::replace(&mut self.past.open, true) || !self.past.list.is_empty() {
            return;
        }
        if self.value(b"HISTSIZE").is_none() {
            self.set_default("HISTSIZE", SIZE);
        }
        if self.value(b"HISTFILESIZE").is_none() {
            let size = self.value(b"HISTSIZE").unwrap_or_default();
            self.set_default("HISTFILESIZE", &size);
        }
        self.follow_history(b"HISTSIZE");
        self.follow_history(b"HISTFILESIZE");
        if let Some(name) = self.history_file() {
            // There can be no file yet.
            let _ = self.read_history(&name, 0);
        }
    }

    /// Follow a new value of one of the variables.
    pub fn follow_history(&mut self, name: &[u8]) {
        if !self.past.open {
            return;
        }
        match name {
            b"HISTSIZE" => {
                let size = self.history_size(name);
                self.past.list.set_limit(size);
            }
            b"HISTFILESIZE" => self.shorten_history(),
            _ => {}
        }
    }

    fn shorten_history(&self) {
        let size = self.history_size(b"HISTFILESIZE");
        if let (Some(name), Some(size)) = (self.history_file(), size) {
            // There can be no file yet.
            let _ = shorten(&path(&name), size);
        }
    }

    /// Add the commands of a file, but not those of its first lines.
    fn read_history(&mut self, name: &[u8], known: usize) -> io::Result<()> {
        let text = fs::read(path(name))?;
        let all = lines(&text);
        let new = all.get(known..).unwrap_or_default();
        for entry in entries(new, self.keeps_times()) {
            self.past.list.push(entry);
        }
        self.past.lines = all.len();
        Ok(())
    }

    /// The last commands as the file has them.
    fn history_text(&self, count: usize) -> Bytes {
        let times = self.keeps_times();
        let list = &self.past.list;
        let mut text = Vec::new();
        for entry in list.iter().skip(list.len().saturating_sub(count)) {
            if let Some(time) = entry.time.filter(|_| times) {
                text.extend(format!("#{time}\n").as_bytes());
            }
            text.extend(entry.original.as_ref().unwrap_or(&entry.text));
            text.push(b'\n');
        }
        text
    }

    /// Add the new commands to a file.
    fn append_history(&mut self, name: &[u8]) -> io::Result<()> {
        let text = self.history_text(self.past.fresh);
        append(&path(name), &text)?;
        self.past.lines += count_lines(&text);
        self.past.fresh = 0;
        Ok(())
    }

    /// Save the history before the shell ends.
    pub fn save_history(&mut self) {
        let past = &self.past;
        let own = past.open && self.subshells == 0 && std::process::id() == self.pid;
        if !own || past.fresh == 0 || !self.option(Opt::History) {
            return;
        }
        let Some(name) = self.history_file().filter(|name| !name.is_empty()) else {
            return;
        };
        let all = past.fresh <= past.list.len();
        // A failure cannot be of use to anyone now.
        let _ = if all || self.toggles.is(Toggle::HistAppend) {
            self.append_history(&name)
        } else {
            let text = self.history_text(usize::MAX);
            replace(&path(&name), &text, None)
        };
        self.past.fresh = 0;
        self.shorten_history();
    }

    /// The number of the last command, or of the next one.
    pub fn history_number(&self, next: bool) -> usize {
        let list = &self.past.list;
        let last = list.base() - 1 + list.len();
        last + usize::from(next)
    }

    fn push_history(&mut self, text: &[u8]) {
        self.past.list.push(Entry::new(text, Some(now())));
        // A list for no commands takes none.
        self.past.fresh += usize::from(self.past.list.limit() != Some(0));
    }

    /// Take the command that runs out of the history.
    pub fn forget_line(&mut self) {
        if std::mem::take(&mut self.past.recorded) {
            self.remove_history(self.past.list.len().wrapping_sub(1));
        }
    }

    fn remove_history(&mut self, place: usize) {
        let past = &mut self.past;
        if place >= past.list.len() {
            return;
        }
        let is_fresh = place + past.fresh >= past.list.len();
        past.list.remove(place);
        past.fresh = past.fresh.saturating_sub(usize::from(is_fresh));
    }

    /// Put a line in the history, if `HISTCONTROL` and `HISTIGNORE` let it.
    fn remember(&mut self, text: &[u8]) -> bool {
        let control = self.value(b"HISTCONTROL").unwrap_or_default();
        let has = |name: &[u8]| control.split(|&b| b == b':').any(|own| own == name);
        let both = has(b"ignoreboth");
        let list = &self.past.list;
        let last = list.text(list.len().wrapping_sub(1));
        let blank = matches!(text.first(), Some(b' ' | b'\t'));
        if (both || has(b"ignorespace")) && blank
            || (both || has(b"ignoredups")) && last == Some(text)
        {
            return false;
        }
        let ignored = self.value(b"HISTIGNORE").unwrap_or_default();
        if !ignored.is_empty() && self.is_ignored(&ignored, text) {
            return false;
        }
        if has(b"erasedups") {
            for place in (0..self.past.list.len()).rev() {
                if self.past.list.text(place) == Some(text) {
                    self.remove_history(place);
                }
            }
        }
        self.push_history(text);
        true
    }

    /// Whether one of the patterns of `HISTIGNORE` matches the whole line.
    fn is_ignored(&self, patterns: &[u8], text: &[u8]) -> bool {
        let list = &self.past.list;
        let last = escaped(list.text(list.len().wrapping_sub(1)).unwrap_or_default());
        let mut pattern = Vec::new();
        let mut all = Vec::new();
        let mut bytes = patterns.iter().copied();
        while let Some(b) = bytes.next() {
            match b {
                b':' => all.push(std::mem::take(&mut pattern)),
                b'&' => pattern.extend(&last),
                b'\\' => {
                    pattern.push(b);
                    pattern.extend(bytes.next());
                }
                _ => pattern.push(b),
            }
        }
        all.push(pattern);
        let charset = self.charset();
        let mut all = all.iter().filter(|pattern| !pattern.is_empty());
        all.any(|pattern| Pattern::plain(pattern, charset).matches(text))
    }

    /// Put a line of input in the history. `starts` is whether it is the
    /// first one of a command.
    pub fn record_line(&mut self, starts: bool, line: &[u8]) {
        self.record_as(starts, line, self.option(Opt::History));
    }

    /// The same with `keeps` in place of the option.
    pub fn record_as(&mut self, starts: bool, line: &[u8], keeps: bool) {
        if starts {
            self.past.reading = Lines::default();
            self.past.recorded = false;
        }
        let open = self.past.reading.open();
        self.past.reading.add(line);
        if !keeps {
            return;
        }
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        if starts || !self.toggles.is(Toggle::CmdHist) {
            if !text.is_empty() {
                self.past.recorded = self.remember(text);
            }
            return;
        }
        let keeps = self.toggles.is(Toggle::LitHist);
        let last = self.past.list.len().wrapping_sub(1);
        let Some(entry) = self.past.list.get_mut(last) else {
            return;
        };
        let comment = !keeps && text.trim_ascii_start().starts_with(b"#");
        let empty = text.is_empty() && !open.commented && !(keeps && open.ended);
        let dropped = (empty || comment) && !open.inside;
        if !self.past.recorded || dropped {
            return;
        }
        let word = text.trim_ascii_start();
        let word = word.split(|b| b" \t\n;".contains(b)).next();
        let between: &[u8] = match open.between {
            Between::Semicolon if open.named && !keeps && word == Some(b"in") => b" ",
            Between::Semicolon if open.named && !keeps && word == Some(b"do") => b";",
            Between::Nothing => {
                entry.text.pop();
                b""
            }
            _ if keeps => b"\n",
            // As the original does for a line that could have a here-document.
            _ if !open.elements && text.windows(2).any(|two| two == b"<<") => b"\n",
            Between::Blank => b" ",
            Between::Semicolon => b"; ",
            Between::Newline => b"\n",
        };
        entry.text.extend(between);
        entry.text.extend(text);
        if open.document && self.past.reading.open().ended {
            entry.text.push(b'\n');
        }
    }
}

// The expansion of `!`.

impl Shell {
    /// How `!` works now, by `histchars` and the options.
    pub fn event_rules(&self) -> Rules {
        let comments = self.interactive || self.option(Opt::HistExpand);
        let mut rules = Rules {
            patterns: self.toggles.is(Toggle::ExtGlob),
            strict: self.option(Opt::Posix),
            // Without `set -H` a script has no comments here until histchars
            // names one.
            comment: if comments { b'#' } else { 0 },
            ..Rules::default()
        };
        if !self.bash {
            // psh has no events.
            rules.event = 0;
        } else if let Some(own) = self.value(b"histchars") {
            rules.event = own.first().copied().unwrap_or(0);
            rules.quick = own.get(1).copied().unwrap_or(rules.quick);
            rules.comment = own.get(2).copied().unwrap_or(rules.comment);
        }
        rules
    }

    /// Expand the events in a line of input. Without a result there is
    /// nothing to run: the message is written, or the line is only to see.
    pub fn expand_events(&mut self, starts: bool, line: Bytes) -> Result<Bytes, Bytes> {
        // Without a history there are no events.
        if !self.option(Opt::HistExpand) || !self.option(Opt::History) {
            return Ok(line);
        }
        let mut rules = self.event_rules();
        let mut place = self.past.list.len();
        if !starts {
            let open = self.past.reading.open();
            if open.document {
                return Ok(line);
            }
            rules.quote = open.quote;
            place -= usize::from(self.past.recorded).min(place);
        }
        if rules.event == 0 || !line.contains(&rules.event) && !line.starts_with(&[rules.quick]) {
            return Ok(line);
        }
        let text = line.strip_suffix(b"\n").unwrap_or(&line);
        let past = &mut self.past;
        let found = match expansion::expand(text, &past.list, place, &mut past.memory, rules) {
            Ok(found) => found,
            Err(message) => {
                // The line has not been counted yet.
                self.line += 1;
                self.error(&message);
                self.line -= 1;
                return Err(text.to_vec());
            }
        };
        if !found.changed && !found.only_shown {
            return Ok(line);
        }
        let own = [&found.text[..], b"\n"].concat();
        if found.only_shown {
            self.error_text(&own);
            self.record_line(starts, &own);
            return Err(Bytes::new());
        }
        if self.toggles.is(Toggle::HistVerify) && self.edits_keys() {
            self.typing.draft = Some(found.text);
            return Err(Bytes::new());
        }
        self.error_text(&own);
        Ok(own)
    }
}

// The built-ins.

const SYNOPSIS: &str =
    "[-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]";
const FC_SYNOPSIS: &str = "[-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]";

/// The offsets in the argument of `-d`, one or two with a hyphen between.
fn offsets(text: &[u8]) -> Option<(i64, Option<i64>)> {
    let number = |text: &[u8]| std::str::from_utf8(text).ok()?.parse::<i64>().ok();
    let hyphen = text.iter().skip(1).position(|&b| b == b'-');
    match hyphen {
        Some(at) => Some((number(&text[..=at])?, Some(number(&text[at + 2..])?))),
        None => Some((number(text)?, None)),
    }
}

pub fn history(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    // Only `-d` has an argument.
    let mut words = args.to_vec();
    let mut offset = None;
    let mut at = 1;
    while let Some(word) = words.get(at).cloned() {
        if word == b"--" || !word.starts_with(b"-") || word.len() < 2 {
            break;
        }
        if let Some(place) = word.iter().position(|&b| b == b'd') {
            let known = word[1..place].iter().all(|b| b"acnprsw".contains(b));
            if known {
                let own = if place + 1 < word.len() {
                    word[place + 1..].to_vec()
                } else if at + 1 < words.len() {
                    words.remove(at + 1)
                } else {
                    shell.error(b"history: -d: option requires an argument");
                    return Ok(usage(shell, "history", SYNOPSIS));
                };
                offset = Some(own);
                words[at].truncate(place);
                if words[at].len() < 2 {
                    words.remove(at);
                    continue;
                }
            }
        }
        at += 1;
    }
    let (letters, rest) = match letters(shell, &words, b"acnprsw", SYNOPSIS) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let has = |letter| letters.contains(&letter);
    let files = b"anrw".iter().filter(|letter| has(**letter)).count();
    if files > 1 {
        shell.error(b"history: cannot use more than one of -anrw");
        return Ok(FAILURE.into());
    }
    if has(b'c') {
        shell.past.list.clear();
        shell.past.fresh = 0;
        shell.past.recorded = false;
        if files == 0 && offset.is_none() {
            return Ok(0);
        }
    }
    if has(b's') {
        if !rest.is_empty() {
            shell.forget_line();
            shell.remember(&rest.join(&b' '));
        }
        return Ok(0);
    }
    if has(b'p') {
        return show_expanded(shell, rest);
    }
    if let Some(offset) = offset {
        return remove(shell, &offset);
    }
    if files > 0 {
        let given = rest.first().cloned();
        if let Some(name) = given.as_ref().filter(|name| name.contains(&b'/')) {
            if shell.refuses(&[b"history: ", &name[..]].concat()) {
                return Ok(1);
            }
        }
        let name = given.or_else(|| shell.history_file());
        return with_file(shell, has, name);
    }
    list(shell, rest)
}

/// `history -p`: write the arguments with their events expanded.
fn show_expanded(shell: &mut Shell, words: &[Bytes]) -> Flow<i32> {
    shell.forget_line();
    let rules = shell.event_rules();
    let mut out = Vec::new();
    let mut status = 0;
    for word in words {
        let past = &mut shell.past;
        let place = past.list.len();
        match expansion::expand(word, &past.list, place, &mut past.memory, rules) {
            Ok(found) => out.extend([&found.text[..], b"\n"].concat()),
            Err(_) => {
                write_out(shell, b"history", &std::mem::take(&mut out))?;
                let subject = [b"history: ", &word[..]].concat();
                shell.error_about(&subject, "history expansion failed");
                status = 1;
            }
        }
    }
    Ok(write_out(shell, b"history", &out)?.max(status))
}

/// `history -d`.
fn remove(shell: &mut Shell, offset: &[u8]) -> Flow<i32> {
    let count = shell.past.list.len() as i64;
    let base = shell.past.list.base() as i64;
    let refuse = |shell: &Shell, what: &[u8]| {
        let subject = [b"history: ", what].concat();
        shell.error_about(&subject, "history position out of range");
        Ok(FAILURE.into())
    };
    let place = |number: i64| {
        let place = if number < 0 {
            count + number
        } else {
            number - base
        };
        (0..count).contains(&place).then_some(place as usize)
    };
    let Some((first, last)) = offsets(offset) else {
        return refuse(shell, offset);
    };
    let last = last.unwrap_or(first);
    let Some(from) = place(first) else {
        return refuse(shell, first.to_string().as_bytes());
    };
    let Some(to) = place(last) else {
        return refuse(shell, last.to_string().as_bytes());
    };
    let (first, last) = (from, to);
    if last + 1 == shell.past.list.len() && last >= first {
        shell.past.recorded = false;
    }
    for place in (first..=last).rev() {
        shell.remove_history(place);
    }
    Ok(0)
}

/// `history -a`, `-n`, `-r`, and `-w`.
fn with_file(shell: &mut Shell, has: impl Fn(u8) -> bool, name: Option<Bytes>) -> Flow<i32> {
    let Some(name) = name else {
        return Ok(has(b'a').into());
    };
    let result = if has(b'a') {
        if shell.past.fresh == 0 {
            return Ok(0);
        }
        shell.append_history(&name)
    } else if has(b'w') {
        let text = shell.history_text(usize::MAX);
        let path = path(&name);
        if path.exists() {
            replace(&path, &text, None)
        } else {
            let new = OpenOptions::new()
                .write(true)
                .create(true)
                .mode(0o600)
                .open(path);
            new.and_then(|mut file: File| file.write_all(&text))
        }
    } else {
        let known = if has(b'n') { shell.past.lines } else { 0 };
        shell.read_history(&name, known)
    };
    if let (Err(error), true) = (&result, has(b'a')) {
        let subject = [b"history: ", &name[..], b": cannot create"].concat();
        shell.error_about(&subject, &file_error(error));
    }
    Ok(result.is_err().into())
}

impl Shell {
    /// Debian's name for the editor that the system has, or another without it.
    pub fn usual_editor(&self, other: &[u8]) -> Bytes {
        let path = self.value(b"PATH").unwrap_or_default();
        let known = matches!(exec::search(b"editor", &path), exec::Found::Path(_));
        if known { b"editor" } else { other }.to_vec()
    }
}

/// `history` or `history n`.
fn list(shell: &mut Shell, rest: &[Bytes]) -> Flow<i32> {
    let mut count = usize::MAX;
    if let Some(word) = rest.first() {
        let number = crate::builtins::number(word);
        let Some(number) = number else {
            let subject = [b"history: ", &word[..]].concat();
            shell.error_about(&subject, "numeric argument required");
            return Ok(FAILURE.into());
        };
        if rest.len() > 1 {
            shell.error(b"history: too many arguments");
            return Err(shell.discard());
        }
        count = number.unsigned_abs() as usize;
    }
    let format = shell
        .value(b"HISTTIMEFORMAT")
        .filter(|format| !format.is_empty());
    let format = format.map(|format| (format, shell.time_writer()));
    let list = &shell.past.list;
    let skipped = list.len().saturating_sub(count);
    let mut out = Vec::new();
    for (place, entry) in list.iter().enumerate().skip(skipped) {
        let mark = if entry.original.is_some() { '*' } else { ' ' };
        out.extend(format!("{:5}{mark} ", place + list.base()).as_bytes());
        if let Some((format, write)) = &format {
            match entry.time {
                Some(time) => out.extend(write(time, format)),
                None => out.extend(b"??"),
            }
        }
        out.extend(&entry.text);
        out.push(b'\n');
    }
    write_out(shell, b"history", &out)
}

/// What a command operand of `fc` can be.
#[derive(Clone, Copy, PartialEq)]
enum End {
    First,
    Last,
}

/// The place of a command that an operand of `fc` names, among the first
/// `count` of them.
fn find(shell: &Shell, word: &[u8], count: usize, end: End, lists: bool) -> Option<usize> {
    let list = &shell.past.list;
    let last = count.saturating_sub(1);
    let Some(number) = fc::number(word) else {
        let has = |place: &usize| list.text(*place).is_some_and(|text| text.starts_with(word));
        return (0..count).rev().find(has);
    };
    if number == 0 {
        // `-0` is the command that runs.
        let own = lists && word.starts_with(b"-") && count < list.len();
        return Some(last + usize::from(own));
    }
    let place = if number < 0 {
        count as i64 + number
    } else {
        number - list.base() as i64
    };
    match usize::try_from(place) {
        Ok(place) if place <= last => Some(place),
        Ok(_) if end == End::Last => Some(last),
        _ => Some(0),
    }
}

/// `fc` of bash, which has the history itself and no copy in a file.
pub fn fc(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (request, operands) = match fc::options(shell, args, FC_SYNOPSIS) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let missing = |shell: &Shell| {
        shell.error(b"fc: no command found");
        Ok(FAILURE.into())
    };
    let all = shell.past.list.len();
    let own = shell.past.recorded && !shell.past.again;
    let mut count = all - usize::from(own).min(all);
    if request.again && !request.list {
        return again(shell, operands, count);
    }
    if count == 0 && request.list {
        count = all;
    }
    if count == 0 {
        return if request.list { Ok(0) } else { missing(shell) };
    }
    let place = |shell: &Shell, word: &Bytes, end| find(shell, word, count, end, request.list);
    let first = match operands.first() {
        Some(word) => place(shell, word, End::First),
        None if request.list => Some(count.saturating_sub(SHOWN as usize)),
        None => Some(count - 1),
    };
    let last = match operands.get(1) {
        Some(word) => place(shell, word, End::Last),
        None if request.list => Some(first.unwrap_or(0).max(count - 1)),
        None => first,
    };
    let (Some(first), Some(last)) = (first, last) else {
        return missing(shell);
    };
    let mut places: Vec<usize> = (first.min(last)..=first.max(last)).collect();
    if request.reverse != (first > last) {
        places.reverse();
    }
    let list = &shell.past.list;
    let mut text = Vec::new();
    for place in places {
        let Some(entry) = list.get(place) else {
            continue;
        };
        if request.list {
            if !request.plain {
                text.extend((place + list.base()).to_string().as_bytes());
            }
            text.push(b'\t');
            if !shell.option(Opt::Posix) {
                text.push(if entry.original.is_some() { b'*' } else { b' ' });
            }
        }
        text.extend(&entry.text);
        text.push(b'\n');
    }
    if request.list {
        return write_out(shell, b"fc", &text);
    }
    shell.forget_line();
    let editor = request.editor.or_else(|| {
        let mut named = [&b"FCEDIT"[..], b"EDITOR"].into_iter();
        named.find_map(|name| shell.value(name).filter(|value| !value.is_empty()))
    });
    let editor = editor.unwrap_or_else(|| shell.usual_editor(b"vi"));
    // The file gets its last newline when it is written.
    text.pop();
    match shell.edit_text(&editor, b"fc", &text)? {
        Some(text) => run_again(shell, text),
        None => Ok(FAILURE.into()),
    }
}

/// `fc -s`: run a command again after some substitutions.
fn again(shell: &mut Shell, operands: &[Bytes], count: usize) -> Flow<i32> {
    let changes = operands.iter().take_while(|word| word.contains(&b'='));
    let changes: Vec<_> = changes
        .filter_map(|word| {
            let equals = word.iter().position(|&b| b == b'=')?;
            Some((&word[..equals], &word[equals + 1..]))
        })
        .collect();
    let found = match operands.get(changes.len()) {
        // A number that is too high is the newest command.
        Some(word) => find(shell, word, count, End::Last, false),
        None => count.checked_sub(1),
    };
    let text = found
        .filter(|_| count > 0)
        .and_then(|place| shell.past.list.text(place));
    let Some(mut text) = text.map(<[u8]>::to_vec) else {
        shell.error(b"fc: no command found");
        return Ok(FAILURE.into());
    };
    for (old, new) in changes {
        let mut out = Vec::new();
        let mut rest = &text[..];
        while let Some(&b) = rest.first() {
            match rest.strip_prefix(old) {
                Some(after) if !old.is_empty() => {
                    out.extend(new);
                    rest = after;
                }
                _ => {
                    out.push(b);
                    rest = &rest[1..];
                }
            }
        }
        text = out;
    }
    shell.forget_line();
    text.push(b'\n');
    let outer = std::mem::replace(&mut shell.past.again, true);
    let result = run_again(shell, text);
    shell.past.again = outer;
    result
}

/// Run commands that go in the history in place of this one.
fn run_again(shell: &mut Shell, text: Bytes) -> Flow<i32> {
    let line = shell.line;
    let result = shell.run(&mut Input::again(text, Vec::new(), line), "");
    shell.line = line;
    result?;
    Ok(shell.status)
}

/// `logout`, which ends a login shell as `exit` does.
pub fn logout(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if !shell.toggles.is(Toggle::LoginShell) {
        shell.error(b"logout: not login shell: use `exit'");
        return Ok(FAILURE.into());
    }
    crate::builtins::leave(shell, args)
}

#[cfg(test)]
mod tests {
    use super::{append, shorten};
    use std::{fs, thread};

    #[test]
    fn shells_that_shorten_the_file_at_once_lose_no_line() {
        const LINES: usize = 100;
        let name = std::env::temp_dir().join(format!("history-{}", std::process::id()));
        fs::write(&name, "old\n".repeat(4 * LINES)).unwrap();
        thread::scope(|scope| {
            for shell in 0..4 {
                let name = &name;
                scope.spawn(move || {
                    for line in 0..LINES {
                        append(name, format!("{shell} {line}\n").as_bytes()).unwrap();
                        shorten(name, 4 * LINES).unwrap();
                    }
                });
            }
        });
        let text = fs::read_to_string(&name).unwrap();
        fs::remove_file(&name).unwrap();
        assert_eq!(text.lines().count(), 4 * LINES);
        assert!(!text.contains("old"));
    }
}
