//! The words that this shell offers for the options and operands of a command that nobody has given
//! rules with `complete`. `bu_complete` says what a place in the line wants, and this finds it.
//!
//! What reads files or runs a program does so in a copy of the shell, and all of it has half a
//! second for one key: a dead disk or a host that does not answer gives no words. No text that comes
//! from a file, a host, or a program is ever read as a command.
use crate::{
    ast::Bytes,
    complete::{directory_of, files_at, Place},
    exec::{is_executable, Found},
    help::TOPICS,
    shell::{Flow, Shell},
    traps,
};
use bu_complete::{list_of, sources, Want};
use bu_jobs::path::program_names;
use bu_prompt::{
    around::{split, Around},
    complete::{Kind, Matches},
    programmed::{host_names, Completes},
    quote::single,
    rules::Action,
    settings::Settings,
    words::{file_names, is_directory, starts, unquoted, Word},
};
use bu_sys::{
    accounts::database::{groups, users},
    screen::poll_input,
    shell::{self as sys, Fork},
    signal::{kill, Signal, SignalSet, SIGKILL},
};
use std::{
    ffi::OsStr,
    fs,
    io::Write,
    os::{
        fd::{AsFd, AsRawFd, IntoRawFd},
        unix::{ffi::OsStrExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// How long the words for one key can take.
const LIMIT: Duration = Duration::from_millis(500);
/// The most that a program can write for them.
const MOST: usize = 4 << 20;
/// Where the programs are that only root needs.
const ROOTS: &[u8] = b":/usr/local/sbin:/usr/sbin:/sbin";
/// The built-ins whose words can be any name that starts a command, and not only a program.
const SHELL: [&str; 8] = [
    "command", "exec", "eval", "coproc", "complete", "compgen", "compopt", "type",
];
/// The options with which tar writes an archive, the first two of which make a new one.
const WRITES: [&str; 9] = [
    "-c",
    "--create",
    "-r",
    "--append",
    "-u",
    "--update",
    "-A",
    "--catenate",
    "--concatenate",
];
/// What keeps ssh from asking, from learning a new host, and from doing more than one command.
const SILENT: [&str; 9] = [
    "BatchMode=yes",
    "StrictHostKeyChecking=yes",
    "UpdateHostKeys=no",
    "ConnectTimeout=1",
    "ControlMaster=no",
    "ClearAllForwardings=yes",
    "PermitLocalCommand=no",
    "RemoteCommand=none",
    "LogLevel=quiet",
];

/// The endings of the files that a kind stands for.
fn endings(kind: &str) -> &'static [&'static str] {
    match kind {
        "archive" => &[
            ".tar",
            ".tar.gz",
            ".tgz",
            ".tar.bz2",
            ".tbz",
            ".tbz2",
            ".tar.xz",
            ".txz",
            ".tar.zst",
            ".tzst",
            ".tar.lzma",
            ".tar.Z",
            ".tar.lz4",
        ],
        "zip" => &[
            ".zip", ".jar", ".apk", ".docx", ".xlsx", ".pptx", ".odt", ".epub", ".whl",
        ],
        "gz" => &[".gz", ".tgz", ".Z", ".z"],
        "bz2" => &[".bz2", ".tbz", ".tbz2"],
        "xz" => &[".xz", ".txz", ".lzma"],
        "zst" => &[".zst", ".tzst"],
        _ => &[],
    }
}

fn has(want: &Want, options: &[&str]) -> bool {
    want.values(options).next().is_some()
}

/// How much of a word has so many bytes without its quotes.
fn place_in(word: &[u8], bytes: usize) -> usize {
    let whole = |at: &usize| unquoted(&word[..*at]).len() >= bytes;
    (0..=word.len()).find(whole).unwrap_or(word.len())
}

/// The word that a completion replaces, and what counts for it.
struct Spot<'a> {
    word: Word<'a>,
    settings: &'a Settings,
    /// The name of the command, without its folder.
    name: Bytes,
    ends: Instant,
}

impl Spot<'_> {
    /// Names that take the place of the word.
    fn names(&self, names: Vec<Bytes>) -> Matches {
        // In double quotes, nothing keeps `!` from the history.
        let double = matches!(self.word.place.quote, Some((b'"', _)));
        let odd = |b: &u8| *b < b' ' || *b == 0x7f || double && *b == b'!';
        let names = names.into_iter();
        let names = names.filter(|name| starts(name, &self.word.typed, self.settings));
        // Nobody means a name with a character that has no sign on the screen.
        let names = names.filter(|name| !name.iter().any(odd));
        Matches {
            values: true,
            ..self.word.matches(names.collect(), b" ")
        }
    }
}

impl Shell {
    /// Run something in a copy of the shell, and give what it writes, unless the time is over first.
    fn in_time(&mut self, ends: Instant, run: impl FnOnce(&mut fs::File)) -> Flow<Option<Bytes>> {
        let (reader, writer) = self.pipe()?;
        // Ctrl-C before the copy is there is for the line, which then shows it. `spawn` would take
        // it for a command.
        let mut keys = SignalSet::default();
        keys.insert(Signal::INT);
        let old = keys.block().ok();
        let copy = match self.traps.interrupting() {
            Some(_) => None,
            None => Some(self.spawn(None)),
        };
        if let Some(old) = old {
            let _ = old.restore();
        }
        let Some(copy) = copy else {
            return Ok(None);
        };
        let pid = match copy? {
            Fork::Child => {
                let _ = sys::set_group(0, 0);
                drop(reader);
                if let Ok(null) = fs::File::options().read(true).write(true).open("/dev/null") {
                    let null = null.into_raw_fd();
                    for fd in 0..=2 {
                        let _ = sys::replace(null, fd);
                    }
                }
                run(&mut writer.into());
                std::process::exit(0)
            }
            Fork::Parent(pid) => pid,
        };
        // Both sides do this, so neither can be too early.
        let _ = sys::set_group(pid, pid);
        drop(writer);
        let mut text = Vec::new();
        let whole = loop {
            let left = ends.saturating_duration_since(Instant::now());
            if left.is_zero() || text.len() > MOST || self.traps.interrupting().is_some() {
                break false;
            }
            match poll_input(Some(reader.as_fd()), left) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break false,
            }
            match sys::read_more(reader.as_fd(), &mut text, 1 << 16) {
                Ok(0) => break true,
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break false,
            }
        };
        if !whole {
            // It fails if there is nobody left.
            let _ = kill(-pid, SIGKILL);
        }
        // One that waits for a dead disk does not even end now. Then the shell collects it later,
        // as it does with any other process.
        for turn in 0..100 {
            if self.jobs.look(pid, false, false).is_some() {
                break;
            }
            if turn == 50 {
                let _ = kill(-pid, SIGKILL);
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        Ok(whole.then_some(text))
    }

    /// Names that a function finds, in time.
    fn names_in_time(
        &mut self,
        ends: Instant,
        find: impl FnOnce() -> Vec<Bytes>,
    ) -> Flow<Vec<Bytes>> {
        let text = self.in_time(ends, |out| {
            let _ = out.write_all(&find().join(&0));
        })?;
        let text = text.unwrap_or_default();
        let names = text.split(|&b| b == 0).filter(|name| !name.is_empty());
        Ok(names.map(<[u8]>::to_vec).collect())
    }

    /// The lines that a program writes, in order. It gets no terminal, and only what it needs of
    /// the environment.
    fn lines_in_time(&mut self, ends: Instant, words: &[&[u8]]) -> Flow<Vec<Bytes>> {
        let path = self.value(b"PATH").unwrap_or_default();
        let Found::Path(program) = self.search_path(words[0], &path) else {
            return Ok(Vec::new());
        };
        let mut command = Command::new(OsStr::from_bytes(&program));
        command.args(words[1..].iter().map(|word| OsStr::from_bytes(word)));
        command.env_clear();
        for name in [
            "HOME",
            "PATH",
            "USER",
            "LOGNAME",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "TMPDIR",
            "SSH_AUTH_SOCK",
            "TMUX",
            "TMUX_TMPDIR",
        ] {
            if let Some(value) = self.value(name.as_bytes()) {
                command.env(name, OsStr::from_bytes(&value));
            }
        }
        let text = self.in_time(ends, |out| {
            if sys::replace(out.as_raw_fd(), 1).is_ok() {
                // This comes back only if the program does not start.
                let _ = command.exec();
            }
        })?;
        let text = text.unwrap_or_default();
        let lines = text.split(|&b| b == b'\n').filter(|line| !line.is_empty());
        Ok(sources::in_order(lines.map(<[u8]>::to_vec).collect()))
    }

    /// Whether the folder of a word answers in time. A copy of the shell looks first at everything
    /// that the shell looks at then.
    fn answers(&mut self, word: &Word, settings: &Settings, ends: Instant) -> Flow<bool> {
        let directory = directory_of(word, self).1;
        let typed = &word.typed;
        let seen = self.in_time(ends, |_| {
            for name in file_names(&directory, typed, settings) {
                is_directory(&[&directory[..], &name].concat());
            }
        })?;
        Ok(seen.is_some())
    }

    /// What there is without the table, if the folder of the word answers.
    fn usual_in_time(&mut self, line: &[u8], point: usize, ends: Instant) -> Flow<Option<Matches>> {
        let settings = Completes::settings(self);
        let place = Place::find(&line[..point], &self.breaks());
        let word = Word::new(&line[..point], place, &settings);
        Ok(match self.answers(&word, &settings, ends)? {
            true => self.usual(line, point, Kind::Any, true),
            false => None,
        })
    }

    /// The words of an alias, if it stands for a command of the table and this name is none.
    fn alias_words(&self, name: &[u8]) -> Option<Vec<Bytes>> {
        let value = self.aliases.get(name)?;
        let words = split(value, b"").into_iter();
        let words: Vec<_> = words.map(|word| unquoted(&value[word])).collect();
        bu_complete::knows(words.first()?).then_some(words)
    }

    /// Whether `offers` looks at a word: one that is no name of a command. A word with something to
    /// expand completes as it does without the table.
    pub fn has_offers(&self, line: &[u8], point: usize) -> bool {
        let around = Around::find(line, point);
        let start = Place::find(&line[..point], b"").start;
        let varies = line[start..point].iter().any(|b| b"$`".contains(b));
        !varies && around.is_none_or(|around| !around.is_initial(point))
    }

    /// Find what a word can be that is not the name of a command, and for which there is no rule.
    pub fn offers(&mut self, line: &[u8], point: usize, key: u8, how: u8) -> Flow<Option<Matches>> {
        let ends = Instant::now() + LIMIT;
        let around = Around::find(line, point).filter(|around| !around.is_initial(point));
        let Some(around) = around else {
            return self.usual_in_time(line, point, ends);
        };
        let start = around.name.start;
        let own = &line[start..point];
        let mut name = unquoted(&line[around.name.clone()]);
        let slash = name.iter().rposition(|&b| b == b'/');
        name.drain(..slash.map_or(0, |at| at + 1));
        let mut words: Vec<Bytes> = Vec::new();
        // Where each of the words is that the line has.
        let mut places = Vec::new();
        if !bu_complete::knows(&name) {
            if let Some(alias) = self.alias_words(&name) {
                let mut alias = alias.into_iter();
                name = alias.next().unwrap_or_default();
                words.extend(alias);
            }
        }
        let before = words.len();
        let mut ranges = split(own, b"").into_iter().skip(1).peekable();
        let mut current = own.len()..own.len();
        let mut target = false;
        while let Some(range) = ranges.next() {
            let text = &own[range.clone()];
            let next = ranges.peek().map(|next| (next.start, own[next.start]));
            if b"<>&|".contains(&text[0]) {
                // `<(` has the words of another command up to its end.
                if text.contains(&b'(') {
                    while ranges.next().is_some_and(|range| own[range.start] != b')') {}
                    words.push(Vec::new());
                    places.push(range.start);
                } else {
                    target = true;
                }
                continue;
            }
            if range.end == own.len() {
                current = range;
                break;
            }
            let digits = text.iter().all(u8::is_ascii_digit);
            let number =
                digits && next.is_some_and(|(at, b)| at == range.end && b"<>".contains(&b));
            if !std::mem::take(&mut target) && !number {
                words.push(unquoted(text));
                places.push(range.start);
            }
        }
        let raw = &own[current.clone()];
        let text = unquoted(raw);
        let want = if target {
            None
        } else {
            bu_complete::want(&name, &words, &text)
        };
        let Some(want) = want else {
            return self.usual_in_time(line, point, ends);
        };
        if let Some(at) = want.command {
            let Some(at) = at.checked_sub(before) else {
                return self.usual_in_time(line, point, ends);
            };
            let from = start + places[at];
            let found = self.programmed(&line[from..], point - from, key, how)?;
            return Ok(found.map(|found| Matches {
                start: found.start + from,
                ..found
            }));
        }
        let settings = Completes::settings(self);
        let line = &line[..point];
        let from = start + current.start + place_in(raw, want.at);
        let mut spot = Spot {
            word: Word::new(line, self.place_from(line, from), &settings),
            settings: &settings,
            name,
            ends,
        };
        if want.kind == Some("remote") || want.kind == Some("account") {
            return self.remote(&mut spot, &want, &text);
        }
        self.first_found(&spot, &want)
    }

    /// The word that starts at a place, whatever character ends one for the user.
    fn place_from(&self, line: &[u8], from: usize) -> Place {
        let place = Place::find(line, b"");
        Place {
            start: from,
            tail: place.tail.max(from),
            command: false,
            ..place
        }
    }

    /// The first kind of names that has some, with the words that stand for themselves.
    fn first_found(&mut self, spot: &Spot, want: &Want) -> Flow<Option<Matches>> {
        let line = spot.word.line;
        // Names take the place of the whole word, also of one with a slash.
        let start = spot.word.place.start;
        let place = Place {
            tail: start,
            ..self.place_from(line, start)
        };
        let whole = Spot {
            word: Word::new(line, place, spot.settings),
            settings: spot.settings,
            name: spot.name.clone(),
            ends: spot.ends,
        };
        let mut own = want.words.clone();
        if let Some(kind) = want.dash {
            let names = self.names_of_kind(kind, spot, want)?.unwrap_or_default();
            own.extend(names.iter().map(|name| [b"-", &name[..]].concat()));
        }
        let kinds = want.kind.unwrap_or("-").split('|');
        for kind in kinds {
            let mut names = self.names_of_kind(kind, spot, want)?;
            let files = names.is_none();
            if want.operand {
                // It would be an option.
                names
                    .iter_mut()
                    .for_each(|names| names.retain(|name| !name.starts_with(b"-")));
            }
            let words = own.iter().cloned().chain(names.unwrap_or_default());
            let mut found = whole.names(words.collect());
            if found.names.is_empty() && files {
                let more = match kind {
                    "" | "file" if want.at == 0 => {
                        self.usual_in_time(line, line.len(), spot.ends)?
                    }
                    _ => self.files_of_kind(kind, spot, want)?,
                };
                let Some(more) = more else {
                    continue;
                };
                found = more;
                if want.operand && found.files && found.head.is_empty() && found.start == start {
                    // The same, but a file has a longer name too.
                    for name in found.names.iter_mut().filter(|name| name.starts_with(b"-")) {
                        name.splice(..0, *b"./");
                    }
                }
            }
            if !found.names.is_empty() {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// The names of a kind, or nothing if it stands for files.
    fn names_of_kind(&mut self, kind: &str, spot: &Spot, want: &Want) -> Flow<Option<Vec<Bytes>>> {
        if let Some(list) = list_of(kind) {
            return Ok(Some(list.map(|word| word.as_bytes().to_vec()).collect()));
        }
        let (typed, ends) = (&spot.word.typed, spot.ends);
        let simple = spot.word.is_simple();
        let known = |shell: &mut Self, action| Ok(Some(shell.known(action, typed)));
        let home = PathBuf::from(OsStr::from_bytes(&self.home().unwrap_or_default()));
        let root = Path::new("/");
        let path = self.value(b"PATH").unwrap_or_default();
        let hosts = self.value(b"HOSTFILE");
        let names = match kind {
            "-" => Vec::new(),
            "alias" => return known(self, Action::Alias),
            "builtin" => return known(self, Action::Builtin),
            "function" => return known(self, Action::Function),
            "setopt" => return known(self, Action::SetOpt),
            "shopt" => return known(self, Action::Shopt),
            "variable" => return known(self, Action::Variable),
            "export" => {
                let names = self.known(Action::Variable, typed).into_iter();
                let takes = !want.given.iter().any(|(option, _)| option == b"-n");
                let sign: &[u8] = if takes { b"=" } else { b"" };
                names.map(|name| [&name[..], sign].concat()).collect()
            }
            "topic" => {
                let names = TOPICS.iter().map(|topic| topic.name.as_bytes().to_vec());
                names.collect()
            }
            "binding" => {
                let names = bu_prompt::functions::FUNCTIONS.iter();
                names.map(|(name, _)| name.as_bytes().to_vec()).collect()
            }
            "keymap" => {
                let names = [
                    "emacs",
                    "emacs-ctlx",
                    "emacs-meta",
                    "vi",
                    "vi-command",
                    "vi-insert",
                ];
                names.map(|name| name.as_bytes().to_vec()).into()
            }
            "job" => {
                self.poll_jobs();
                let jobs = self.jobs.list.iter().filter(|job| !job.hidden);
                jobs.map(|job| format!("%{}", job.number).into_bytes())
                    .collect()
            }
            "signal" => {
                let names = traps::conditions().into_iter();
                let whole = typed.strip_prefix(b"-").unwrap_or(typed);
                let whole = whole.starts_with(b"SIG");
                let own = spot.name == b"trap";
                let short = names.filter_map(|name| match name.strip_prefix(b"SIG") {
                    Some(short) if !whole => Some(short.to_vec()),
                    Some(_) => Some(name),
                    None => own.then_some(name),
                });
                short.collect()
            }
            "user" | "owner" => users().into_iter().map(|user| user.name).collect(),
            "group" => groups().into_iter().map(|group| group.name).collect(),
            "command" | "program" | "name" if simple && !typed.starts_with(b"~") => {
                let settings = spot.settings;
                if SHELL.iter().any(|own| own.as_bytes() == spot.name) {
                    return Ok(Some(self.command_names(typed, settings)));
                }
                let path = match &spot.name[..] {
                    b"sudo" | b"doas" | b"whereis" => [&path[..], ROOTS].concat(),
                    _ => path,
                };
                self.names_in_time(ends, || {
                    sources::in_order(program_names(typed, &path, settings))
                })?
            }
            "pid" => self.names_in_time(ends, sources::process_ids)?,
            "process" => self.names_in_time(ends, sources::process_names)?,
            "host" => self.names_in_time(ends, || all_hosts(&home, None, hosts))?,
            "mount" => self.names_in_time(ends, sources::mounts)?,
            "fstab" => self.names_in_time(ends, || sources::table(root))?,
            "filesystem" => self.names_in_time(ends, || sources::filesystems(root))?,
            "interface" => self.names_in_time(ends, || sources::interfaces(root))?,
            "shell" => self.names_in_time(ends, || sources::shells(root))?,
            "service" => self.names_in_time(ends, || sources::services(root))?,
            "unit" | "unitfile" => self.names_in_time(ends, || {
                let services = sources::services(root).into_iter();
                let units = sources::units(root, kind == "unitfile");
                sources::in_order(services.chain(units).collect())
            })?,
            "section" | "page" if simple => {
                let manpath = self.value(b"MANPATH");
                let folders = sources::manual_folders(manpath.as_deref(), &path);
                let sections = want.values(&["-s", "-S", "--sections"]).next_back();
                let named = want.operands.last().filter(|own| own[0].is_ascii_digit());
                let section = sections.or(named).cloned();
                self.names_in_time(ends, || match kind {
                    "page" => sources::pages(&folders, section.as_deref(), typed),
                    _ => sources::sections(&folders),
                })?
            }
            "target" => {
                let value = |names: &[&str]| want.values(names).next_back().cloned();
                let folder = value(&["-C", "--directory"]).unwrap_or_else(|| b".".to_vec());
                let files = want.values(&["-f", "--file", "--makefile"]);
                let files: Vec<_> = files.map(|file| home_in(file, &home)).collect();
                let folder = home_in(&folder, &home);
                self.names_in_time(ends, || {
                    let files: Vec<_> = files.iter().map(|file| &file[..]).collect();
                    sources::targets(Path::new(OsStr::from_bytes(&folder)), &files)
                })?
            }
            "member" => match self.archive_of(want, &home) {
                Some(file) => {
                    let mut names = self.lines_in_time(ends, &[b"tar", b"-tf", &file])?;
                    // tar writes a character that it cannot show with a backslash.
                    names.retain(|name| !name.contains(&b'\\'));
                    names
                }
                None => return Ok(None),
            },
            "session" | "window" => {
                let mut words: Vec<&[u8]> = vec![b"tmux"];
                let own = want.given.iter();
                let own = own.filter(|(option, _)| matches!(&option[..], b"-L" | b"-S"));
                words.extend(own.flat_map(|(option, value)| [&option[..], value]));
                words.extend::<[&[u8]; 3]>(match kind {
                    "session" => [b"list-sessions", b"-F", b"#{session_name}"],
                    _ => [b"list-windows", b"-aF", b"#{session_name}:#{window_index}"],
                });
                self.lines_in_time(ends, &words)?
            }
            "device" if !typed.is_empty() || !simple => return Ok(None),
            "device" => self.names_in_time(ends, || sources::disks(root))?,
            _ => return Ok(None),
        };
        Ok(Some(names))
    }

    /// The archive whose members a tar command names, if there is one to read.
    fn archive_of(&self, want: &Want, home: &Path) -> Option<Bytes> {
        if has(want, &WRITES) {
            return None;
        }
        let file = want.values(&["-f", "--file"]).next_back()?;
        let file = home_in(file, home);
        // With a colon before a slash, tar would ask another host.
        let file = if file.starts_with(b"/") {
            file
        } else {
            [b"./", &file[..]].concat()
        };
        let is_file = |file: fs::Metadata| file.is_file();
        fs::metadata(OsStr::from_bytes(&file))
            .is_ok_and(is_file)
            .then_some(file)
    }

    /// The files of a kind. Without one of them, others can still be a folder on the way.
    fn files_of_kind(&mut self, kind: &str, spot: &Spot, want: &Want) -> Flow<Option<Matches>> {
        let Spot { word, settings, .. } = spot;
        let raw = word.raw();
        if raw.starts_with(b"~") && word.is_simple() {
            return Ok(self.usual(word.line, word.line.len(), Kind::Any, true));
        }
        if !self.answers(word, settings, spot.ends)? {
            return Ok(None);
        }
        let mut found = files_at(self, word);
        let folder = found.directory.clone();
        let path = |name: &Bytes| [&folder[..], name].concat();
        let ends = endings(kind);
        match kind {
            "dir" | "cdpath" => found.names.retain(|name| is_directory(&path(name))),
            "command" | "program" | "name" => {
                let runs = |name: &Bytes| is_directory(&path(name)) || is_executable(&path(name));
                found.names.retain(runs);
            }
            _ if !ends.is_empty() && !(kind == "archive" && has(want, &WRITES[..2])) => {
                let fits = |name: &Bytes| ends.iter().any(|end| name.ends_with(end.as_bytes()));
                let kept: Vec<_> = found
                    .names
                    .iter()
                    .map(|name| fits(name) || is_directory(&path(name)))
                    .collect();
                if kept.contains(&true) {
                    let mut kept = kept.into_iter();
                    found.names.retain(|_| kept.next() == Some(true));
                }
            }
            _ => {}
        }
        if kind == "cdpath" && !raw.starts_with(b"/") && !raw.starts_with(b".") {
            self.add_from_cdpath(&mut found, word, settings, spot.ends)?;
        }
        if found.names.is_empty() {
            let usual = self.usual(word.line, word.line.len(), Kind::Any, true);
            return Ok(usual.filter(|found| found.pattern));
        }
        word.finish(&mut found);
        Ok(Some(found))
    }

    /// Add the folders that `cd` finds through `CDPATH`. Each has its slash already, as it is not in
    /// this folder.
    fn add_from_cdpath(
        &mut self,
        found: &mut Matches,
        word: &Word,
        settings: &Settings,
        ends: Instant,
    ) -> Flow {
        let folders = self.value(b"CDPATH").unwrap_or_default();
        let folders: Vec<Bytes> = folders
            .split(|&b| b == b':')
            .filter(|folder| !matches!(*folder, b"" | b"."))
            .map(|folder| [folder, b"/", &found.directory].concat())
            .collect();
        if folders.is_empty() {
            return Ok(());
        }
        let typed = &word.typed;
        let more = self.names_in_time(ends, || {
            let mut names = Vec::new();
            for folder in folders {
                let own = file_names(&folder, typed, settings).into_iter();
                names.extend(own.filter(|name| is_directory(&[&folder[..], name].concat())));
            }
            sources::in_order(names)
        })?;
        for name in more
            .into_iter()
            .filter(|name| !matches!(&name[..], b"." | b".."))
        {
            if !found.names.contains(&name) {
                found.names.push([&name[..], b"/"].concat());
            }
        }
        found.names.sort_unstable();
        Ok(())
    }

    /// Hosts, and for what copies files also those here and there.
    fn remote(&mut self, spot: &mut Spot, want: &Want, text: &[u8]) -> Flow<Option<Matches>> {
        let copies = want.kind == Some("remote");
        let text = &text[want.at..];
        let slash = text.iter().position(|&b| b == b'/').unwrap_or(text.len());
        if let Some(colon) = text[..slash]
            .iter()
            .position(|&b| b == b':')
            .filter(|_| copies)
        {
            let line = spot.word.line;
            let from = spot.word.place.start;
            let from = from + place_in(&line[from..], colon + 1);
            spot.word = Word::new(line, self.place_from(line, from), spot.settings);
            return self.remote_files(spot, want, &text[..colon], &text[colon + 1..]);
        }
        let mut files = if copies {
            self.files_of_kind("file", spot, want)?
        } else {
            None
        };
        if let Some(files) = &mut files {
            files.values = true;
            // It would be an option, or a host.
            let other = |name: &Bytes| name.starts_with(b"-") || name.contains(&b':');
            let own = files.names.iter_mut().filter(|name| other(name));
            for name in own.filter(|_| files.head.is_empty()) {
                name.splice(..0, *b"./");
            }
        }
        if slash < text.len() {
            return Ok(files);
        }
        let home = PathBuf::from(OsStr::from_bytes(&self.home().unwrap_or_default()));
        let config = want
            .values(&["-F"])
            .next_back()
            .map(|file| home_in(file, &home));
        let file = self.value(b"HOSTFILE");
        let hosts = self
            .names_in_time(spot.ends, || all_hosts(&home, config, file))?
            .into_iter();
        let at = text.iter().rposition(|&b| b == b'@').map_or(0, |at| at + 1);
        let end: &[u8] = if copies { b":" } else { b"" };
        let hosts = hosts.map(|host| [&text[..at], &host, end].concat());
        let mut found = spot.names(hosts.collect());
        if let Some(files) = files {
            if found.names.is_empty() {
                return Ok(Some(files));
            }
            found.names.extend(files.names.iter().map(|name| {
                let slash = is_directory(name) && !name.ends_with(b"/");
                let end: &[u8] = if slash { b"/" } else { b"" };
                [&name[..], end].concat()
            }));
            found.names.sort_unstable();
        }
        Ok(Some(found))
    }

    /// The files on another host, if ssh gets there without a question and in time.
    fn remote_files(
        &mut self,
        spot: &Spot,
        want: &Want,
        host: &[u8],
        path: &[u8],
    ) -> Flow<Option<Matches>> {
        let name = host.rsplit(|&b| b == b'@').next().unwrap_or_default();
        let user = &host[..host.len() - name.len()];
        let plain = |b: &u8| b.is_ascii_alphanumeric() || b"._-@".contains(b);
        if !sources::is_host(name) || user.starts_with(b"-") || !user.iter().all(plain) {
            return Ok(None);
        }
        let folder = &path[..path.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1)];
        // There, a path without a slash at its start is in the home folder.
        let folder = folder.strip_prefix(b"~/").unwrap_or(folder);
        if folder.starts_with(b"~") {
            return Ok(None);
        }
        let folder = if folder.is_empty() { b"." } else { folder };
        let command = [b"ls -1ap -- ", &single(folder)[..]].concat();
        let mut words: Vec<&[u8]> = vec![b"ssh", b"-Tax"];
        // The first value of an option counts.
        words.extend(
            SILENT
                .iter()
                .flat_map(|option| [&b"-o"[..], option.as_bytes()]),
        );
        for (option, value) in &want.given {
            match &option[..] {
                b"-F" | b"-i" | b"-J" => words.extend([&option[..], value]),
                // One that names a command runs it only with the whole line.
                b"-o"
                    if !value
                        .to_ascii_lowercase()
                        .windows(7)
                        .any(|own| own == b"command") =>
                {
                    words.extend([&option[..], value]);
                }
                b"-P" => words.extend([&b"-p"[..], value]),
                _ => {}
            }
        }
        words.extend([&b"--"[..], host, &command]);
        let names = self.lines_in_time(spot.ends, &words)?.into_iter();
        // `.` and `..` are among them.
        let hidden = spot.word.typed.starts_with(b".");
        let names = names.filter(|name| match &name[..] {
            b"./" | b"../" => false,
            name => hidden || !name.starts_with(b"."),
        });
        Ok(Some(spot.names(names.collect())))
    }
}

/// The hosts of ssh and those of `/etc/hosts`, or of the file that `HOSTFILE` names.
fn all_hosts(home: &Path, config: Option<Bytes>, hosts: Option<Bytes>) -> Vec<Bytes> {
    let config = config
        .as_deref()
        .map(|file| Path::new(OsStr::from_bytes(file)));
    let mut names = sources::ssh_hosts(home, Path::new("/etc"), config);
    let known = host_names(hosts).into_iter();
    names.extend(known.filter(|name| sources::is_host(name)));
    sources::in_order(names)
}

/// A path whose `~/` stands for the home folder, as the shell gives it to a command.
fn home_in(path: &[u8], home: &Path) -> Bytes {
    match path.strip_prefix(b"~/") {
        Some(rest) => [home.as_os_str().as_bytes(), b"/", rest].concat(),
        None => path.to_vec(),
    }
}
