//! The words that this shell offers for the options and operands of a command that nobody has given
//! rules with `complete`. `bu_complete` says what a place in the line wants, and this finds it.
//!
//! All that reads a file or runs a program happens in a copy of the shell, which has half a second
//! for one key, and the shell itself gets only the result. So a dead disk or a host that does not
//! answer gives no words, and whatever goes wrong there does not end the shell. No text that comes
//! from a file, a host, or a program is ever read as a command.
use crate::{
    ast::Bytes,
    complete::{files_at, Place, Words},
    exec::{is_executable, Found},
    help::topics,
    shell::{Flow, Shell},
    traps,
};
use bu_complete::{list_of, sources, Want};
use bu_jobs::path::program_names;
use bu_prompt::{
    around::{split, Around},
    complete::{Kind, Look, Matches},
    programmed::{host_names, Completes},
    quote::single,
    rules::Action,
    settings::Settings,
    words::{file_names, is_directory, starts, unquoted, Word},
};
use bu_sys::{
    accounts::database::{groups, users},
    screen::poll_input,
    shell as sys,
    signal::{kill, SIGKILL},
};
use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    os::{
        fd::{AsFd, AsRawFd, IntoRawFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// How long the words for one key can take.
const LIMIT: Duration = Duration::from_millis(500);
/// The most that a program can write for them.
const MOST: usize = 4 << 20;
/// The most that the copy of the shell can write.
const MOST_WORDS: usize = 64 << 20;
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

/// The settings of ssh on the line of scp that say how to get to the host, and go along.
const WAYS: [&str; 11] = [
    "addressfamily",
    "bindaddress",
    "bindinterface",
    "hostkeyalias",
    "hostname",
    "identitiesonly",
    "identityfile",
    "port",
    "preferredauthentications",
    "proxyjump",
    "user",
];
/// Those that change nothing about which files are there. Any other one could name a program or a
/// file with more settings.
const OTHERS: [&str; 14] = [
    "batchmode",
    "checkhostip",
    "ciphers",
    "compression",
    "connectionattempts",
    "connecttimeout",
    "forwardagent",
    "loglevel",
    "macs",
    "serveralivecountmax",
    "serveraliveinterval",
    "stricthostkeychecking",
    "tcpkeepalive",
    "updatehostkeys",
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

/// What has a character that no screen shows as one, also of those that UTF-8 has after ASCII.
fn has_controls(name: &[u8]) -> bool {
    let after = |pair: &[u8]| pair[0] == 0xc2 && (0x80..0xa0).contains(&pair[1]);
    name.iter().any(u8::is_ascii_control) || name.windows(2).any(after)
}

/// What a line asks for.
enum Ask {
    /// The words of another command, which starts here. It has rules of its own.
    Command(usize),
    /// What there is without the table.
    Usual,
    Words(Asked),
}

struct Asked {
    /// The name of the command, without its folder.
    name: Bytes,
    want: Want,
    /// The word at the cursor without quotes, and where the part of it starts that counts.
    text: Bytes,
    from: usize,
}

/// The word that a completion replaces, and what counts for it.
struct Spot<'a> {
    word: Word<'a>,
    settings: &'a Settings,
    name: &'a [u8],
}

impl Spot<'_> {
    /// Names that take the place of the word.
    fn names(&self, mut names: Vec<Bytes>) -> Matches {
        names.retain(|name| starts(name, &self.word.typed, self.settings));
        self.values(names)
    }

    /// The same for names that need not start with it.
    fn values(&self, mut names: Vec<Bytes>) -> Matches {
        // In double quotes, nothing keeps `!` from the history.
        let double = matches!(self.word.place.quote, Some((b'"', _)));
        // Nobody means a name with a character that has no sign on the screen.
        names.retain(|name| !has_controls(name) && !(double && name.contains(&b'!')));
        Matches {
            values: true,
            ..self.word.matches(names, b" ")
        }
    }
}

// ---- What the copy of the shell writes: each part has its length before it.

fn put(out: &mut Bytes, part: &[u8]) {
    out.extend((part.len() as u32).to_le_bytes());
    out.extend(part);
}

fn take<'a>(text: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (length, rest) = text.split_first_chunk()?;
    let (part, rest) = rest.split_at_checked(u32::from_le_bytes(*length) as usize)?;
    *text = rest;
    Some(part)
}

fn take_number(text: &mut &[u8]) -> Option<usize> {
    Some(u32::from_le_bytes(take(text)?.try_into().ok()?) as usize)
}

fn written(found: &Matches) -> Bytes {
    let mut out = Vec::new();
    for number in [found.start, found.typed] {
        put(&mut out, &(number as u32).to_le_bytes());
    }
    let flags = [
        found.opens,
        found.files,
        found.commands,
        found.pattern,
        found.ready,
        found.values,
    ];
    put(&mut out, &flags.map(u8::from));
    put(&mut out, found.quote.as_slice());
    for part in [&found.head, &found.directory, &found.suffix] {
        put(&mut out, part);
    }
    for (name, look) in found.names.iter().zip(&found.looks) {
        put(&mut out, name);
        put(&mut out, look.mark.as_slice());
        put(&mut out, &look.kinds.join(&b','));
        let slash = look.slash.as_ref();
        put(&mut out, slash.map_or(b"-", |slash| &slash[..]));
    }
    out
}

fn read_back(mut text: &[u8]) -> Option<Matches> {
    let text = &mut text;
    let [start, typed] = [take_number(text)?, take_number(text)?];
    let flags: [u8; 6] = take(text)?.try_into().ok()?;
    let [opens, files, commands, pattern, ready, values] = flags.map(|flag| flag != 0);
    let mut found = Matches {
        start,
        typed,
        opens,
        files,
        commands,
        pattern,
        ready,
        values,
        quote: take(text)?.first().copied(),
        head: take(text)?.to_vec(),
        directory: take(text)?.to_vec(),
        suffix: take(text)?.to_vec(),
        ..Matches::default()
    };
    while !text.is_empty() {
        found.names.push(take(text)?.to_vec());
        let mark = take(text)?.first().copied();
        let kinds = take(text)?.split(|&b| b == b',');
        let kinds = kinds.filter(|kind| !kind.is_empty());
        let kinds = kinds.map(<[u8]>::to_vec).collect();
        let slash = Some(take(text)?.to_vec()).filter(|slash| slash != b"-");
        found.looks.push(Look { mark, kinds, slash });
    }
    Some(found)
}

impl Shell {
    /// Run something in a copy of the shell, and give what it finds, unless the time is over first.
    /// Neither the jobs nor the traps of the user see that copy.
    fn in_time(&mut self, run: impl FnOnce(&mut Self) -> Option<Bytes>) -> Option<Bytes> {
        let ends = Instant::now() + LIMIT;
        let (reader, writer) = std::io::pipe().ok()?;
        let group = self.start_apart(true, |shell| {
            sys::close(reader.as_raw_fd());
            let mut out = &writer;
            if let Ok(null) = fs::File::options().read(true).write(true).open("/dev/null") {
                let null = null.into_raw_fd();
                for fd in (0..=2).filter(|fd| *fd != out.as_raw_fd()) {
                    let _ = sys::replace(null, fd);
                }
            }
            if let Some(text) = run(shell) {
                let _ = out.write_all(&text);
            }
        })?;
        drop(writer);
        let mut text = Vec::new();
        let whole = loop {
            let left = ends.saturating_duration_since(Instant::now());
            let ended = left.is_zero() || self.traps.interrupting().is_some();
            if ended || text.len() > MOST_WORDS {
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
            let _ = kill(-group, SIGKILL);
        }
        whole.then_some(text)
    }

    /// What a program writes. It gets no terminal, and only what it needs of the environment. Only
    /// the folders of `PATH` count that have their whole path: `.` can be a folder with a `tar` of
    /// somebody else.
    fn output(&self, words: &[&[u8]]) -> Bytes {
        let path = self.value(b"PATH").unwrap_or_default();
        let folders = path.split(|&b| b == b':');
        let folders: Vec<_> = folders.filter(|own| own.starts_with(b"/")).collect();
        let path = folders.join(&b':');
        if path.is_empty() {
            return Vec::new();
        }
        let Found::Path(program) = self.search_path(words[0], &path) else {
            return Vec::new();
        };
        let mut command = Command::new(OsStr::from_bytes(&program));
        command.args(words[1..].iter().map(|word| OsStr::from_bytes(word)));
        command.env_clear();
        command.env("PATH", OsStr::from_bytes(&path));
        for name in [
            "HOME",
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
        command.stdin(Stdio::null()).stderr(Stdio::null());
        let Ok(mut child) = command.stdout(Stdio::piped()).spawn() else {
            return Vec::new();
        };
        let mut text = Vec::new();
        if let Some(out) = child.stdout.take() {
            // What there is up to an error counts.
            let _ = out.take(MOST as u64).read_to_end(&mut text);
        }
        let _ = child.wait();
        text
    }

    /// The lines that a program writes, in order.
    fn lines(&self, words: &[&[u8]]) -> Vec<Bytes> {
        let text = self.output(words);
        let lines = text.split(|&b| b == b'\n').filter(|line| !line.is_empty());
        sources::in_order(lines.map(<[u8]>::to_vec).collect())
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
        // A line can have any number of commands that run another.
        if self.is_too_deep() {
            return Ok(None);
        }
        let ask = self.ask(line, point);
        if let Ask::Command(from) = ask {
            let found = self.programmed(&line[from..], point - from, key, how)?;
            return Ok(found.map(|found| Matches {
                start: found.start + from,
                ..found
            }));
        }
        if let Ask::Words(Asked { want, .. }) = &ask {
            let mut kinds = want.kind.unwrap_or_default().split('|');
            if kinds.any(|kind| kind == "job") {
                // Only the shell itself hears of its children.
                self.poll_jobs();
            }
        }
        let text = self.in_time(|shell| Some(written(&shell.words_for(line, point, &ask)?)));
        Ok(text.and_then(|text| read_back(&text)))
    }

    /// Find out what a line asks for, without a look at any file.
    fn ask(&self, line: &[u8], point: usize) -> Ask {
        let around = Around::find(line, point).filter(|around| !around.is_initial(point));
        let Some(around) = around else {
            return Ask::Usual;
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
            if text.first().is_some_and(|b| b"<>&|".contains(b)) {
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
        if target {
            return Ask::Usual;
        }
        let Some(want) = bu_complete::want(&name, &words, &text) else {
            return Ask::Usual;
        };
        if let Some(at) = want.command {
            let place = at.checked_sub(before).and_then(|at| places.get(at));
            return place.map_or(Ask::Usual, |place| Ask::Command(start + place));
        }
        let from = start + current.start + place_in(raw, want.at);
        Ask::Words(Asked {
            name,
            want,
            text,
            from,
        })
    }

    /// Find the words for a line. This touches files, and so it runs in the copy.
    fn words_for(&mut self, line: &[u8], point: usize, ask: &Ask) -> Option<Matches> {
        let settings = Completes::settings(self);
        let found = match ask {
            Ask::Words(asked) => {
                let Asked { want, text, .. } = asked;
                let line = &line[..point];
                let mut spot = Spot {
                    word: Word::new(line, self.place_from(line, asked.from), &settings),
                    settings: &settings,
                    name: &asked.name,
                };
                match want.kind {
                    Some("remote" | "account") => self.remote(&mut spot, want, text),
                    _ => self.first_found(&spot, want),
                }
            }
            _ => self.usual(line, point, Kind::Any, true),
        };
        let mut found = found.filter(|found| !found.names.is_empty())?;
        let mut words = Words {
            shell: self,
            command: true,
            bare: false,
        };
        found.look(&settings, &mut words);
        Some(found)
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
    fn first_found(&mut self, spot: &Spot, want: &Want) -> Option<Matches> {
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
            name: spot.name,
        };
        let mut own = want.words.clone();
        if let Some(kind) = want.dash {
            let names = self.names_of_kind(kind, spot, want).unwrap_or_default();
            own.extend(names.iter().map(|name| [b"-", &name[..]].concat()));
        }
        let kinds = want.kind.unwrap_or("-").split('|');
        for kind in kinds {
            let mut names = self.names_of_kind(kind, spot, want);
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
                    "" | "file" if want.at == 0 => self.usual(line, line.len(), Kind::Any, true),
                    _ => self.files_of_kind(kind, spot, want),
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
                return Some(found);
            }
        }
        None
    }

    /// The names of a kind, or nothing if it stands for files.
    fn names_of_kind(&mut self, kind: &str, spot: &Spot, want: &Want) -> Option<Vec<Bytes>> {
        if let Some(list) = list_of(kind) {
            return Some(list.map(|word| word.as_bytes().to_vec()).collect());
        }
        let typed = &spot.word.typed;
        let simple = spot.word.is_simple();
        let known = |shell: &mut Self, action| Some(shell.known(action, typed));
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
                let topics = topics(self);
                let names = topics.iter().map(|topic| topic.name.as_bytes().to_vec());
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
                    return Some(self.command_names(typed, settings));
                }
                let path = match spot.name {
                    b"sudo" | b"doas" | b"whereis" => [&path[..], ROOTS].concat(),
                    _ => path,
                };
                sources::in_order(program_names(typed, &path, settings))
            }
            "pid" => sources::process_ids(),
            "process" => sources::process_names(),
            "host" => all_hosts(&home, None, hosts),
            "mount" => sources::mounts(),
            "fstab" => sources::table(root),
            "filesystem" => sources::filesystems(root),
            "interface" => sources::interfaces(root),
            "shell" => sources::shells(root),
            "service" => sources::services(root),
            "unit" | "unitfile" => {
                let services = sources::services(root).into_iter();
                let units = sources::units(root, kind == "unitfile");
                sources::in_order(services.chain(units).collect())
            }
            "section" | "page" if simple => {
                let manpath = self.value(b"MANPATH");
                let folders = sources::manual_folders(manpath.as_deref(), &path);
                let sections = want.values(&["-s", "-S", "--sections"]).next_back();
                let digit = |own: &&Bytes| own.first().is_some_and(u8::is_ascii_digit);
                let named = want.operands.last().filter(digit);
                let section = sections.or(named).map(|own| &own[..]);
                match kind {
                    "page" => sources::pages(&folders, section, typed),
                    _ => sources::sections(&folders),
                }
            }
            "target" => {
                let value = |names: &[&str]| want.values(names).next_back().cloned();
                let folder = value(&["-C", "--directory"]).unwrap_or_else(|| b".".to_vec());
                let files = want.values(&["-f", "--file", "--makefile"]);
                let files: Vec<_> = files.map(|file| home_in(file, &home)).collect();
                let folder = home_in(&folder, &home);
                let files: Vec<_> = files.iter().map(|file| &file[..]).collect();
                sources::targets(Path::new(OsStr::from_bytes(&folder)), &files)
            }
            "member" => {
                let file = archive_of(want, &home)?;
                let mut names = self.lines(&[b"tar", b"-tf", &file]);
                // tar writes a character that it cannot show with a backslash.
                names.retain(|name| !name.contains(&b'\\'));
                names
            }
            "session" | "window" => {
                let mut words: Vec<&[u8]> = vec![b"tmux"];
                // Somebody else can have put a server there. In a command it is a line.
                let is_line = |own: &Bytes| own.iter().all(|b| b"-0123456789".contains(b));
                if !want.values(&["-S"]).all(is_line) {
                    return Some(Vec::new());
                }
                let own = want.values(&["-L"]).filter(|own| !own.is_empty());
                words.extend(own.flat_map(|value| [&b"-L"[..], value]));
                words.extend::<[&[u8]; 3]>(match kind {
                    "session" => [b"list-sessions", b"-F", b"#{session_name}"],
                    _ => [b"list-windows", b"-aF", b"#{session_name}:#{window_index}"],
                });
                self.lines(&words)
            }
            "device" if !typed.is_empty() || !simple => return None,
            "device" => sources::disks(root),
            _ => return None,
        };
        Some(names)
    }

    /// The files of a kind. Without one of them, others can still be a folder on the way.
    fn files_of_kind(&mut self, kind: &str, spot: &Spot, want: &Want) -> Option<Matches> {
        let Spot { word, settings, .. } = spot;
        let raw = word.raw();
        if raw.starts_with(b"~") && word.is_simple() {
            return self.usual(word.line, word.line.len(), Kind::Any, true);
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
            self.add_from_cdpath(&mut found, word, settings);
        }
        if found.names.is_empty() {
            let usual = self.usual(word.line, word.line.len(), Kind::Any, true);
            return usual.filter(|found| found.pattern);
        }
        word.finish(&mut found);
        Some(found)
    }

    /// Add the folders that `cd` finds through `CDPATH`. Each has its slash already, as it is not in
    /// this folder.
    fn add_from_cdpath(&self, found: &mut Matches, word: &Word, settings: &Settings) {
        let folders = self.value(b"CDPATH").unwrap_or_default();
        let folders = folders.split(|&b| b == b':');
        for folder in folders.filter(|folder| !matches!(*folder, b"" | b".")) {
            let folder = [folder, b"/", &found.directory].concat();
            for name in file_names(&folder, &word.typed, settings) {
                let dots = matches!(&name[..], b"." | b"..");
                let path = [&folder[..], &name].concat();
                let slashed = [&name[..], b"/"].concat();
                let known = found.names.contains(&name) || found.names.contains(&slashed);
                if !dots && !known && is_directory(&path) {
                    found.names.push(slashed);
                }
            }
        }
        found.names.sort_unstable();
    }

    /// Hosts, and for what copies files also those here and there.
    fn remote(&mut self, spot: &mut Spot, want: &Want, text: &[u8]) -> Option<Matches> {
        let copies = want.kind == Some("remote");
        let text = text.get(want.at..).unwrap_or_default();
        if let Some(there) = There::find(text).filter(|_| copies) {
            let line = spot.word.line;
            let from = spot.word.place.start;
            let from = from + place_in(&line[from..], text.len() - there.path.len());
            spot.word = Word::new(line, self.place_from(line, from), spot.settings);
            return self.remote_files(spot, want, &there);
        }
        let mut files = match copies {
            true => self.files_of_kind("file", spot, want),
            false => None,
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
        if text.contains(&b'/') {
            return files;
        }
        let home = PathBuf::from(OsStr::from_bytes(&self.home().unwrap_or_default()));
        let config = want.values(&["-F"]).next_back();
        let config = config.map(|file| home_in(file, &home));
        let mut hosts = all_hosts(&home, config, self.value(b"HOSTFILE"));
        let at = text.iter().rposition(|&b| b == b'@').map_or(0, |at| at + 1);
        let (user, typed) = text.split_at(at);
        let typed = match copies {
            true => typed.strip_prefix(b"[").unwrap_or(typed),
            false => typed,
        };
        hosts.retain(|host| starts(host, typed, spot.settings));
        let hosts = hosts.iter().map(|host| match copies {
            // The address of IPv6 has colons of its own.
            true if host.contains(&b':') => [user, b"[", host, b"]:"].concat(),
            true => [user, host, b":"].concat(),
            false => [user, host].concat(),
        });
        let mut found = spot.values(hosts.collect());
        if let Some(files) = files {
            if found.names.is_empty() {
                return Some(files);
            }
            found.names.extend(files.names.iter().map(|name| {
                let slash = is_directory(name) && !name.ends_with(b"/");
                let end: &[u8] = if slash { b"/" } else { b"" };
                [&name[..], end].concat()
            }));
            found.names.sort_unstable();
        }
        Some(found)
    }

    /// The files on another host, if ssh gets there without a question.
    fn remote_files(&mut self, spot: &Spot, want: &Want, there: &There) -> Option<Matches> {
        let There { user, host, path } = there;
        let plain = |b: &u8| b.is_ascii_alphanumeric() || b"._-@".contains(b);
        if !sources::is_host(host) || user.starts_with(b"-") || !user.iter().all(plain) {
            return None;
        }
        // What comes after HOST:: or scheme:// is no path. A home folder can be another user's.
        let folder = &path[..path.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1)];
        let own = folder.strip_prefix(b"~/").unwrap_or(folder);
        if path.starts_with(b"//") || path.starts_with(b":") || own.starts_with(b"~") {
            return None;
        }
        let given = |name: &str| self.value(name.as_bytes()).is_some();
        if spot.name == b"rsync" && given("RSYNC_RSH") {
            return None;
        }
        let signs = Signs::of(spot.name, want, given);
        // There, a path without a slash at its start is in the home folder.
        let place = match own {
            b"" => b".".to_vec(),
            own => signs.meant(own)?,
        };
        let place = single(&place);
        // The second list has a question mark for each character that is not to be shown, so there
        // a line is a name.
        let command = [b"ls -1ap -- ", &place[..], b"; echo; ls -1apq -- ", &place].concat();
        let way = way(spot.name, want)?;
        let mut words: Vec<&[u8]> = vec![b"ssh", b"-Tax"];
        // The first value of an option counts.
        let silent = SILENT.iter();
        words.extend(silent.flat_map(|option| [&b"-o"[..], option.as_bytes()]));
        words.extend(way.iter().map(|word| &word[..]));
        let target = [*user, *host].concat();
        words.extend([&b"--"[..], &target, &command]);
        let mut names = listed(&self.output(&words));
        // `.` and `..` are among them.
        let hidden = spot.word.typed.starts_with(b".");
        names.retain(|name| match &name[..] {
            b"./" | b"../" => false,
            // This would be the home folder of a user.
            name if folder.is_empty() && name.starts_with(b"~") => false,
            name => hidden || !name.starts_with(b"."),
        });
        let typed = signs.typed(&spot.word.typed);
        names.retain(|name| starts(name, &typed, spot.settings));
        let names = names.iter().filter_map(|name| signs.quoted(name));
        Some(spot.values(names.collect()))
    }
}

/// A path on another host, as `USER@HOST:PATH` or `[ADDRESS]:PATH`. The user has the sign after it.
struct There<'a> {
    user: &'a [u8],
    host: &'a [u8],
    path: &'a [u8],
}

impl<'a> There<'a> {
    /// With a slash before the colon, it is a file of this one.
    fn find(text: &'a [u8]) -> Option<Self> {
        let slash = text.iter().position(|&b| b == b'/').unwrap_or(text.len());
        let start = &text[..slash];
        let colon = start.iter().position(|&b| b == b':');
        let bracket = start.iter().position(|&b| b == b'[');
        let at = bracket.filter(|&at| at == 0 || text[at - 1] == b'@');
        if let Some(at) = at.filter(|&at| colon.is_none_or(|colon| at < colon)) {
            let end = at + start[at..].windows(2).position(|pair| pair == b"]:")?;
            return Some(Self {
                user: &text[..at],
                host: &text[at + 1..end],
                path: &text[end + 2..],
            });
        }
        let colon = colon?;
        let at = text[..colon].iter().rposition(|&b| b == b'@');
        let at = at.map_or(0, |at| at + 1);
        Some(Self {
            user: &text[..at],
            host: &text[at..colon],
            path: &text[colon + 1..],
        })
    }
}

/// How the program that gets a path of another host reads it.
enum Signs {
    /// A backslash takes the meaning of one of these away. Without the flag, it can also be that
    /// they have none.
    Pattern(&'static [u8], bool),
    /// A shell reads it over there too.
    Shell,
}

impl Signs {
    fn of(name: &[u8], want: &Want, given: impl Fn(&str) -> bool) -> Self {
        if name == b"rsync" {
            let shell = has(
                want,
                &["-s", "--secluded-args", "--protect-args", "--old-args"],
            );
            if shell || given("RSYNC_OLD_ARGS") || given("RSYNC_PROTECT_ARGS") {
                return Self::Shell;
            }
            // Before another character, a backslash is one there.
            return Self::Pattern(b"*?[]", true);
        }
        if has(want, &["-O", "-R"]) {
            return Self::Shell;
        }
        // The first one is a source, which is a pattern. The last one is the target, which is none.
        Self::Pattern(b"*?[]\\", want.operands.is_empty())
    }

    /// The path that a text means, or nothing if it is a pattern or not certain.
    fn meant(&self, text: &[u8]) -> Option<Bytes> {
        let Self::Pattern(signs, escapes) = self else {
            return self.quoted(text);
        };
        if !escapes {
            return self.quoted(text);
        }
        let mut out = Vec::new();
        let mut bytes = text.iter().copied().peekable();
        while let Some(b) = bytes.next() {
            match bytes.peek() {
                Some(next) if b == b'\\' && (signs.contains(next) || signs.contains(&b)) => {
                    out.extend(bytes.next());
                }
                _ if b != b'\\' && signs.contains(&b) => return None,
                _ => out.push(b),
            }
        }
        Some(out)
    }

    /// The start of a name, of which the end can still come. A sign alone stands for itself.
    fn typed(&self, text: &[u8]) -> Bytes {
        let Self::Pattern(signs, true) = self else {
            return text.to_vec();
        };
        let mut out = Vec::new();
        let mut bytes = text.iter().copied().peekable();
        while let Some(b) = bytes.next() {
            match bytes.peek() {
                Some(next) if b == b'\\' && (signs.contains(next) || signs.contains(&b)) => {
                    out.extend(bytes.next());
                }
                None if b == b'\\' => {}
                _ => out.push(b),
            }
        }
        out
    }

    /// The text that means a name, or nothing if no text surely does.
    fn quoted(&self, name: &[u8]) -> Option<Bytes> {
        match self {
            Self::Pattern(signs, true) => {
                let mut out = Vec::new();
                for &b in name {
                    out.extend(signs.contains(&b).then_some(b'\\'));
                    out.push(b);
                }
                Some(out)
            }
            Self::Pattern(signs, false) => {
                let plain = !name.iter().any(|b| signs.contains(b));
                plain.then(|| name.to_vec())
            }
            Self::Shell => {
                let plain = |b: &u8| b.is_ascii_alphanumeric() || b"/._-+,:@%".contains(b);
                name.iter().all(plain).then(|| name.to_vec())
            }
        }
    }
}

/// The names of two lists of ls with an empty line between them. A name with a newline has two
/// lines in the first list. In the second, each character that is not to be shown is a question
/// mark, and so such a list has no empty line.
fn listed(text: &[u8]) -> Vec<Bytes> {
    let Some(at) = text.windows(2).rposition(|pair| pair == b"\n\n") else {
        return Vec::new();
    };
    let lines = |text: &[u8]| -> Vec<Bytes> {
        let lines = text.split(|&b| b == b'\n').filter(|line| !line.is_empty());
        lines.map(<[u8]>::to_vec).collect()
    };
    let (names, mut shown) = (lines(&text[..at]), lines(&text[at + 2..]));
    if names.len() == shown.len() {
        return names;
    }
    shown.retain(|name| !name.contains(&b'?'));
    shown
}

/// The options with which ssh gets to where a command goes, or nothing if one of them names a
/// program or a file of settings, which can be somebody else's: a completion runs ssh only with the
/// settings of the person and the system.
fn way(name: &[u8], want: &Want) -> Option<Vec<Bytes>> {
    if name == b"rsync" {
        let own = has(want, &["-e", "--rsh"]);
        return (!own).then(Vec::new);
    }
    let mut words = Vec::new();
    for (option, value) in &want.given {
        let is_plain = |b: &u8| b.is_ascii_alphanumeric() || b"._-@:,[]%".contains(b);
        let own: Bytes = match &option[..] {
            b"-F" | b"-S" | b"-D" => return None,
            b"-4" | b"-6" => {
                words.push(option.clone());
                continue;
            }
            b"-i" => option.clone(),
            b"-J" if !value.starts_with(b"-") && value.iter().all(is_plain) => option.clone(),
            b"-P" if value.iter().all(u8::is_ascii_digit) => b"-p".to_vec(),
            b"-J" | b"-P" => return None,
            b"-o" => {
                let end = value.iter().position(|b| b"= \t".contains(b))?;
                let key = value[..end].to_ascii_lowercase();
                let is = |own: &&str| own.as_bytes() == key;
                if OTHERS.iter().any(&is) {
                    continue;
                }
                if has_controls(value) || !WAYS.iter().any(&is) {
                    return None;
                }
                option.clone()
            }
            _ => continue,
        };
        words.extend([own, value.clone()]);
    }
    Some(words)
}

/// The archive whose members a tar command names, if there is one to read.
fn archive_of(want: &Want, home: &Path) -> Option<Bytes> {
    if has(want, &WRITES) {
        return None;
    }
    let file = want.values(&["-f", "--file"]).next_back()?;
    let file = home_in(file, home);
    // With a colon before a slash, tar would ask another host.
    let file = match file.starts_with(b"/") {
        true => file,
        false => [b"./", &file[..]].concat(),
    };
    let data = fs::metadata(OsStr::from_bytes(&file));
    data.is_ok_and(|data| data.is_file()).then_some(file)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Program;

    static BASH: Program = Program {
        name: "bash",
        version: "",
        help: "",
        bash: true,
        dash: false,
        loadables: &[],
    };

    #[test]
    fn every_command_takes_any_word() {
        let mut shell = Shell::new(&BASH, b"bash".to_vec(), Vec::new());
        // Without PATH, no program runs.
        let nowhere = std::env::temp_dir().join("bu-shell-nowhere");
        let _ = shell.assign(b"HOME", nowhere.as_os_str().as_bytes().to_vec());
        let words: [&[u8]; 7] = [b"", b"''", b"\xff", b"-\xff", b"[", b"a:", b"[::1]:"];
        for command in bu_complete::commands() {
            for last in words {
                for first in [&b""[..], b"''"] {
                    let line = [command.as_bytes(), first, last].join(&b' ');
                    let ask = shell.ask(&line, line.len());
                    let found = shell.words_for(&line, line.len(), &ask);
                    if let Some(found) = found {
                        assert!(found.start <= line.len(), "{line:?}");
                        assert_eq!(read_back(&written(&found)), Some(found), "{line:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_path_has_a_host() {
        let of = |text: &'static str| {
            let there = There::find(text.as_bytes())?;
            let text = |own: &[u8]| String::from_utf8_lossy(own).into_owned();
            Some([there.user, there.host, there.path].map(text).join("|"))
        };
        for (text, parts) in [
            ("a:b", Some("|a|b")),
            ("u@a:b/c:d", Some("u@|a|b/c:d")),
            ("[2001:db8::42]:b", Some("|2001:db8::42|b")),
            ("u@[::1]:", Some("u@|::1|")),
            ("[2001:db8", None),
            ("a[1]:b", Some("|a[1]|b")),
            ("./a:b", None),
            ("a", None),
        ] {
            assert_eq!(of(text).as_deref(), parts, "{text}");
        }
    }

    #[test]
    fn a_name_there_is_written_as_it_is_read() {
        let of = |line: &str| {
            let mut words = line.split(' ').map(|word| word.as_bytes().to_vec());
            let name = words.next().unwrap_or_default();
            let words: Vec<_> = words.collect();
            let want = bu_complete::want(&name, &words, b"").unwrap_or_default();
            (Signs::of(&name, &want, |_| false), way(&name, &want))
        };
        let name = b"a[1]*\\?";
        for (line, text) in [
            ("scp", Some(&b"a\\[1\\]\\*\\\\\\?"[..])),
            ("scp x", None),
            ("scp -O", None),
            ("rsync -a", Some(b"a\\[1\\]\\*\\\\?")),
            ("rsync -as", None),
        ] {
            let signs = of(line).0;
            let quoted = signs.quoted(name);
            assert_eq!(quoted.as_deref(), text, "{line}");
            if let Some(quoted) = quoted {
                assert_eq!(signs.meant(&quoted).as_deref(), Some(&name[..]), "{line}");
                assert_eq!(signs.typed(&quoted), name, "{line}");
            }
            assert!(signs.meant(b"a*/").is_none(), "{line}");
            assert_eq!(signs.quoted(b"a.b").as_deref(), Some(&b"a.b"[..]));
        }
        for (line, expected) in [
            ("scp -P 22 -i k", Some("-p 22 -i k")),
            ("scp -oUser=a -o Compression=no", Some("-o User=a")),
            ("scp -F config", None),
            ("scp -rFconfig", None),
            ("scp -S program", None),
            ("scp -D program", None),
            ("scp -oProxyCommand=x", None),
            ("scp -o KnownHostsCommand=x", None),
            ("scp -o PKCS11Provider=x", None),
            ("scp -o \"ProxyCommand\"=x", None),
            ("scp -J -oProxyCommand=x", None),
            ("rsync -avP", Some("")),
            ("rsync -i", Some("")),
            ("rsync -ave x", None),
            ("rsync --rsh=x", None),
        ] {
            let words = of(line).1.map(|words| words.join(&b' '));
            assert_eq!(words.as_deref(), expected.map(str::as_bytes), "{line}");
        }
    }

    #[test]
    fn a_line_of_two_is_no_name() {
        let of = |text: &str| listed(text.as_bytes()).join(&b'|');
        assert_eq!(
            of("./\na b\nc\u{e9}\n\n./\na b\nc??\n"),
            "./|a b|c\u{e9}".as_bytes()
        );
        assert_eq!(of("./\na\nb\nc\n\n./\na?b\nc\n"), b"./|c");
        assert_eq!(of("a\n\nb\nc\n\na??b\nc\n"), b"c");
        assert_eq!(of("a\nb\n"), b"");
        assert!(has_controls("a\u{9b}1m".as_bytes()) && !has_controls("a\u{e9}".as_bytes()));
    }
}
