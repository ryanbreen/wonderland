//! zip(1): choose files and entries, then write the archive that results.
//! The old archive stays in place until the new one is complete and tested,
//! and -m deletes files only after that.
use super::options::{self, Mode, Options, Refusal, Unicode};
use super::place::{Named, Place};
use super::record::{Output, Verb};
use super::report::{Progress, Report};
use super::volumes::{Pause, Source, Volumes};
use super::*;
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The type of a socket in a file's mode, as stat(2) has it.
const SOCKET: u32 = 0o140_000;

const CURRENT: &[u8] = b" up to date";
pub(super) const NOT_FOUND: &str = "File not found or no read permission";
const NO_OUTPUT: &str = "Could not create output file";
const BAD_TEST: &str =
    "Zip file invalid, could not spawn unzip, or wrong unzip (original files unmodified)";

pub(super) fn run(version: &str, argv: Vec<Vec<u8>>) -> Result<u8> {
    let o = match Options::parse(argv.into_iter()) {
        Ok(o) => o,
        Err(Refusal::Patterns(e, option, file)) => {
            let text = format!(
                "zip I/O error: {}\nzip error: {NOT_FOUND} ({option} pattern file '",
                bu_diag::file_error(&e)
            );
            return Err(fail(
                bu_sys::stdout(),
                &[text.as_bytes(), &file, b"')\n"],
                18,
            ));
        }
        Err(Refusal::Words(mut lines)) => {
            let reason = lines.pop().unwrap_or_default();
            let mut text = Vec::new();
            for line in lines {
                text.extend([b"\tzip warning: ", &line[..], b"\n"].concat());
            }
            text.extend(b"\nzip error: Invalid command arguments (");
            text.extend(reason);
            return Err(fail(bu_sys::stdout(), &[&text, b")\n"], 16));
        }
    };
    let mut out = bu_sys::stdout();
    let bare = o.paths.is_empty() && o.typed.len() == 1;
    if o.has("h") || o.has("H") || o.has("?") {
        return line(&mut out, options::HELP.as_bytes()).map(|()| 0);
    }
    if o.has("h2") {
        return line(&mut out, options::MORE.as_bytes()).map(|()| 0);
    }
    if o.has("L") {
        let text = "zip is part of Wonderland. You may use, copy, change, and share it under\nthe MIT License or the Apache License 2.0, whichever you prefer.\nIt comes without warranty of any kind.\n";
        return out.write_all(text.as_bytes()).map(|()| 0);
    }
    if o.has("so") {
        return out.write_all(options::listing().as_bytes()).map(|()| 0);
    }
    if o.has("v") && bare {
        bu_diag::print_version("zip", version)?;
        writeln!(
            out,
            "Methods: store, deflate, and bzip2\nZIP64 and split archives: yes\nEncryption: traditional PKWARE only"
        )?;
        for name in ["ZIPOPT", "ZIP"] {
            let value = std::env::var_os(name).map_or(b"[none]".to_vec(), OsString::into_vec);
            line(&mut out, &[name.as_bytes(), b": ", &value].concat())?;
        }
        return Ok(0);
    }
    drop(out);
    Zip::start(o)?.run()
}

/// The one form in which a name in the archive and that of a file are compared: ./a//b and
/// /a/b are a/b. A folder keeps the slash at its end.
fn plain(name: &[u8]) -> Vec<u8> {
    let parts = name.split(|&b| b == b'/');
    let parts: Vec<_> = parts.filter(|part| !matches!(part, [] | [b'.'])).collect();
    let mut plain = parts.join(&b'/');
    if !plain.is_empty() && name.ends_with(b"/") {
        plain.push(b'/');
    }
    plain
}

/// The archive and the choices made so far.
pub(super) struct Zip {
    pub o: Options,
    pub report: Report,
    /// The archive to read, and the one to write.
    pub name: Vec<u8>,
    target: Vec<u8>,
    pub archive: Archive,
    existed: bool,
    /// Names of new entries and the files behind them.
    chosen: BTreeMap<Vec<u8>, PathBuf>,
    /// Where the entries of the archive that was read stand, by name.
    old: HashMap<Vec<u8>, usize>,
    /// The same by the plain forms of their names.
    alike: HashMap<Vec<u8>, usize>,
    /// The file that the target names, by device and inode, once it matters.
    replaced: OnceCell<Option<(u64, u64)>>,
    /// The directories around the file that is read.
    directories: Vec<(u64, u64)>,
    missing: Vec<Vec<u8>>,
    /// Names whose files, or folders whose lists of names, could not be read.
    unread: Vec<Vec<u8>>,
    /// No operand names the archive, which goes to standard output.
    implied: bool,
    /// The walk began at a bare dot, which messages leave out.
    here: bool,
}

/// An archive name without a dot gains .zip.
fn archive_name(mut name: Vec<u8>) -> Vec<u8> {
    let last = name.rsplit(|&b| b == b'/').next().unwrap_or_default();
    if name != b"-" && !last.contains(&b'.') {
        name.extend(b".zip");
    }
    name
}

/// An 8.3 name: the parts of each component around its first dot, without
/// the characters that MS-DOS doesn't allow.
fn dos_name(name: &[u8]) -> Vec<u8> {
    let parts = name.split(|&b| b == b'/').map(|part| {
        let start = part.iter().position(|&b| b != b'.').unwrap_or(part.len());
        let mut fields = part[start..].split(|&b| b == b'.').map(|field| {
            field
                .iter()
                .filter(|b| !b" \"*+,:;<=>?[\\]|".contains(b))
                .map(u8::to_ascii_uppercase)
                .collect::<Vec<u8>>()
        });
        let mut name: Vec<u8> = fields.next().unwrap_or_default();
        name.truncate(8);
        if let Some(ext) = fields.next() {
            name.push(b'.');
            name.extend(ext.iter().take(3));
        }
        name
    });
    parts.collect::<Vec<_>>().join(&b'/')
}

fn standard_input() -> Option<fs::Metadata> {
    use std::os::fd::AsFd;
    let input = std::io::stdin().as_fd().try_clone_to_owned().ok()?;
    File::from(input).metadata().ok()
}

/// The Unicode name in an Info-ZIP path field, §4.6.9, and whether the CRC in
/// it belongs to the entry's name.
fn unicode_field(e: &Member) -> Option<(Vec<u8>, bool)> {
    let mut rest = &e.extra[..];
    while let [a, b, lo, hi, tail @ ..] = rest {
        let len = usize::from(u16::from_le_bytes([*lo, *hi]));
        let value = tail.get(..len)?;
        if [*a, *b] == *b"up" && len > 5 && value[0] == 1 {
            let crc = u32::from_le_bytes([value[1], value[2], value[3], value[4]]);
            return Some((value[5..].to_vec(), crc == bu_crc::crc32(0, &e.name)));
        }
        rest = &tail[len..];
    }
    None
}
/// §4.4.4 bit 11: the name itself is UTF-8.
pub(super) const UTF8: u16 = 1 << 11;
fn escaped(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in String::from_utf8_lossy(name).chars() {
        match u32::from(c) {
            n @ 0..=0x7f => out.push(n as u8),
            n @ 0x80..=0xffff => out.extend(format!("#U{n:04x}").bytes()),
            n => out.extend(format!("#L{n:06x}").bytes()),
        }
    }
    out
}

impl Zip {
    fn start(mut o: Options) -> Result<Self> {
        let stdin_names = o.has("@");
        let mut early = Report::new(&o, true);
        if o.has("sc") {
            let mut text = b"command line:\n'zip'  ".to_vec();
            for arg in o.typed.iter().chain(&o.paths) {
                text.extend([b"'", &arg[..], b"'  "].concat());
            }
            let lines: &[&[u8]] = &[&text, b"\n\nzip error: Interrupted (show command line)\n"];
            return Err(fail(bu_sys::stdout(), lines, 9));
        }
        let edits = matches!(
            o.mode,
            Mode::Delete | Mode::Freshen | Mode::Update | Mode::Copy
        );
        let implied = o.paths.is_empty();
        if implied && !io::stdout().is_terminal() {
            if stdin_names {
                // Without an archive operand the archive is stdout and the data
                // stdin, which the names would also need.
                let reason: &[u8] = b"Invalid command arguments (can't use - and -@ together)";
                return Err(early.fail(&[reason], 16));
            }
            o.paths.push(b"-".to_vec());
            if !edits && !o.has("g") {
                o.paths.push(b"-".to_vec());
            }
        }
        if o.paths.is_empty() {
            return Err(bad("archive name required"));
        }
        let arguments: Vec<_> = o.typed.iter().chain(&o.paths).cloned().collect();
        if stdin_names {
            // The archive is the first operand wherever -@ stands, and
            // the names read come before the names given as operands. A line's
            // carriage return is dropped; other blanks are part of the name.
            let mut names = Vec::new();
            for line in io::stdin().lock().split(b'\n') {
                let mut line = line?;
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if !line.is_empty() {
                    names.push(line)
                }
            }
            o.paths.splice(1..1, names);
        }
        // A repair works on the file as named, if there is one. -A has no other name.
        let repairs = ["J", "F", "FF"].iter().any(|r| o.has(r));
        let name = if o.has("A") || repairs && path(&o.paths[0]).exists() {
            o.paths[0].clone()
        } else {
            archive_name(o.paths[0].clone())
        };
        let target = o.out.clone().map_or_else(|| name.clone(), archive_name);
        let mut report = Report::new(&o, target == b"-");
        if name == b"-" && (edits || o.has("g")) {
            let reason: &[u8] =
                b"Invalid command arguments (can't use -d, -f, -u, -U, or -g on stdout\n)";
            return Err(report.fail(&[reason], 16));
        }
        if o.split.is_some_and(|n| n > 0) && target == b"-" {
            let reason: &[u8] =
                b"Invalid command arguments (archive name must end in .zip for splits)";
            return Err(report.fail(&[reason], 16));
        }
        for (option, text) in [
            ("DF", &b"-DF (--diff) requires -O (--out)"[..]),
            ("U", b"-U (--copy) requires -O (--out)"),
        ] {
            if o.has(option) && o.out.is_none() {
                return Err(report.fail(&[b"Invalid command arguments (", text, b")"], 16));
            }
        }
        // Another spelling, or a link, can lead to the same archive.
        let same = name == target || {
            let id = |name: &[u8]| fs::metadata(path(name)).map(|m| (m.dev(), m.ino()));
            id(&name).is_ok_and(|old| id(&target).is_ok_and(|new| new == old))
        };
        if o.out.is_some() && same && name != b"-" && target != b"-" {
            let text: &[u8] =
                b"Invalid command arguments (--out path must be different than in path: ";
            return Err(report.fail(&[text, &name, b")"], 16));
        }
        if o.has("e") && o.password.is_none() && !o.lists() {
            let Ok(password) = crypt::ask(b"Enter password: ") else {
                let reason: &[u8] = b"Invalid command arguments (stderr is not a tty)";
                return Err(report.fail(&[reason], 16));
            };
            let reason: &[u8] = if password.is_empty() {
                b"zero length password not allowed"
            } else if crypt::ask(b"Verify password: ")? != password {
                b"password verification failed"
            } else {
                b""
            };
            if !reason.is_empty() {
                return Err(report.fail(&[b"Invalid command arguments (", reason, b")"], 16));
            }
            o.password = Some(password);
        }
        report.optional = target != b"-" && !o.lists();
        if report.optional {
            // The archive is finished also when the reader of the messages has gone.
            bu_sys::ignore_sigpipe()?;
        }
        if let Err(file) = report.open_log(&o, &arguments) {
            let reason: &[&[u8]] = &[
                b"Invalid command arguments (could not open logfile '",
                &file,
                b"')",
            ];
            return Err(report.fail(reason, 16));
        }
        Ok(Self {
            o,
            report,
            name,
            target,
            archive: Archive::default(),
            existed: false,
            chosen: BTreeMap::new(),
            old: HashMap::new(),
            alike: HashMap::new(),
            replaced: OnceCell::new(),
            directories: Vec::new(),
            here: false,
            missing: Vec::new(),
            unread: Vec::new(),
            implied,
        })
    }

    /// The archive isn't one, or is damaged.
    pub(super) fn invalid(&mut self, cause: &io::Error) -> io::Error {
        let lines: &[&[u8]] = if cause.to_string() == directory::MISSING_END {
            &[
                b"missing end signature--probably not a zip file (did you",
                b"remember to use binary mode when you transferred it?)",
                b"(if you are trying to read a damaged archive try -F)",
            ]
        } else {
            &[]
        };
        let text = bu_diag::file_error(cause);
        let own: &[&[u8]] = &[text.as_bytes()];
        for line in if lines.is_empty() { own } else { lines } {
            if let Err(e) = self.report.warn(&[line]) {
                return e;
            }
        }
        self.report
            .fail(&[b"Zip file structure invalid (", &self.name, b")"], 3)
    }

    fn open(&mut self) -> Result<()> {
        let archive = path(&self.name);
        // An option that works on entries alone needs an archive to read.
        let must = self.o.out.is_some() || self.o.lists() && self.o.paths.len() == 1;
        let mut found = self.name != b"-";
        let tests = self.o.paths.len() == 1
            && self.o.has("T")
            && !self.o.has("z")
            && self.o.mode == Mode::Add;
        if found {
            // The new archive replaces this one, so only its folder has to be writable. An
            // archive without write permission stays as it is all the same.
            let changes = !must && !self.o.lists() && !tests;
            found = match archive.try_exists() {
                Err(e) if self.o.mode == Mode::Delete || tests => {
                    return Err(self.report.fail_file(&e, "Nothing to do!", &self.name, 12));
                }
                Err(e) if !must => {
                    return Err(self.report.fail_file(&e, NO_OUTPUT, &self.name, 15));
                }
                reached => reached.unwrap_or(false),
            };
            if found && archive.is_file() && changes {
                if let Err(e) = File::options().write(true).open(archive) {
                    return Err(self.report.fail_file(&e, NO_OUTPUT, &self.name, 15));
                }
            }
        }
        if !found && !must {
            return Ok(());
        }
        let source = match Source::open(archive) {
            Ok(source) => source,
            // What reading a directory gives depends on its file system.
            Err(_) if archive.is_dir() => {
                return Err(self.invalid(&bad(directory::MISSING_END)));
            }
            Err((_, e)) if tests && e.kind() == io::ErrorKind::PermissionDenied => {
                return Err(self.report.fail_file(&e, "Nothing to do!", &self.name, 12));
            }
            Err((file, e)) => {
                let file = file.into_os_string().into_vec();
                return Err(self.report.fail_file(&e, NOT_FOUND, &file, 18));
            }
        };
        let splitting = self.o.split.is_some_and(|n| n > 0);
        if self.o.out.is_none() && !self.o.lists() && (splitting || source.volume_size().is_some())
        {
            self.report
                .warn(&[b"cannot update a split archive (use --out option)"])?;
            return Err(self
                .report
                .fail(&[b"Invalid command arguments (", &self.name, b")"], 16));
        }
        // A split archive stays split unless -s says otherwise.
        self.o.split = self.o.split.or(source.volume_size());
        self.archive = if self.o.has("A") || self.o.has("J") {
            let (archive, shift, _) = Archive::open_with(source, true).map_err(|e| self.invalid(&e))?;
            if self.o.has("A") {
                self.offsets(shift)?;
            }
            archive
        } else {
            Archive::open(source).map_err(|e| self.invalid(&e))?
        };
        self.existed = true;
        self.unicode()
    }

    /// Compare the Unicode names in the archive with the entries' own names.
    fn unicode(&mut self) -> Result<()> {
        if self.o.unicode == Unicode::No {
            for item in &mut self.archive.items {
                item.entry.flags &= !UTF8;
            }
            return Ok(());
        }
        for item in &mut self.archive.items {
            let e = &mut item.entry;
            match unicode_field(e) {
                Some((name, true)) if self.o.unicode == Unicode::Utf8 => {
                    e.name = name;
                    e.flags |= UTF8;
                }
                Some((_, false)) if matches!(self.o.unicode, Unicode::Warn | Unicode::Escape | Unicode::Utf8) => {
                    self.report
                        .warn(&[b"Unicode does not match path - ignoring Unicode: ", &e.name])?;
                }
                Some((_, false)) if self.o.unicode == Unicode::Quit => {
                    self.report
                        .warn(&[b"Unicode does not match path:  ", &e.name])?;
                    self.report.say(&[
                        b"                     Likely entry name changed but Unicode not updated\n",
                        b"                     Use -UN=i to ignore errors or n for no Unicode paths\n",
                    ])?;
                    let reason: &[u8] = b"Zip file structure invalid (Unicode path error)";
                    return Err(self.report.fail(&[reason], 3));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn run(mut self) -> Result<u8> {
        if !self.implied {
            let name = self.name.clone();
            self.report.step(&[b"Zipfile name '", &name, b"'"])?;
            self.report.step(&[b"Command line read"])?;
        }
        if self.target == b"-" {
            self.report.step(&[b"Zipping to stdout"])?;
        }
        if self.o.has("F") || self.o.has("FF") {
            return self.repair();
        }
        // With files to take in, -A only corrects the offsets on the way, and -J does not take the stub away.
        let alone = self.o.paths.len() == 1 && self.o.mode == Mode::Add;
        if alone && (self.o.has("A") || self.o.has("J")) {
            return self.unstub();
        }
        self.report.step(&[b"Reading archive"])?;
        self.open()?;
        let edits = matches!(self.o.mode, Mode::Update | Mode::Freshen | Mode::Delete);
        if self.o.mode == Mode::Delete && self.o.drop_for_delete() {
            self.report
                .warn(&[b"invalid option(s) used with -d; ignored."])?;
        }
        if (edits || self.o.has("g")) && self.archive.items.is_empty() {
            self.report.warn(&[&self.name, b" not found or empty"])?;
            if self.o.mode == Mode::Delete {
                for name in self.o.paths[1..].to_vec() {
                    if self.metadata(path(&name)).is_ok() {
                        continue;
                    }
                    self.miss(b"name not matched: ", &name)?;
                }
                return Err(self.nothing());
            }
        }
        if self.o.mode == Mode::Copy {
            self.report.step(&[b"Scanning archive entries"])?;
        } else if self.o.paths.len() > 1 {
            self.report.step(&[b"Scanning files"])?;
        }
        // Without a name, -O alone copies the entries, too.
        if self.o.paths.len() == 1 && self.o.out.is_some() && self.o.mode == Mode::Add {
            if self.o.has("DF") {
                let reason: &[u8] =
                    b"Invalid command arguments (can't use --diff (-DF) with -d or -U)";
                return Err(self.report.fail(&[reason], 16));
            }
            self.o.mode = Mode::Copy;
        }
        // These work on the entries when nothing is named.
        let entries = matches!(self.o.mode, Mode::Update | Mode::Freshen | Mode::Copy);
        if self.o.paths.len() == 1 && self.o.filters() && !entries {
            let reason: &[u8] = b"Invalid command arguments (nothing to select from)";
            return Err(self.report.fail(&[reason], 16));
        }
        match self.o.mode {
            Mode::Delete | Mode::Copy => self.select()?,
            _ => {
                for (i, item) in self.archive.items.iter().enumerate() {
                    let name = &item.entry.name;
                    self.old.entry(name.clone()).or_insert(i);
                    self.alike.entry(plain(name)).or_insert(i);
                }
                self.scan()?
            }
        }
        self.finish()
    }

    // ---- Entries of the archive, for -d and -U.

    /// Whether -i, -x, -t, and -tt let an entry through.
    pub(super) fn takes(&self, e: &Member, zone: &Zone) -> bool {
        let time = e.timestamp(zone).map_or(0, Timestamp::seconds);
        self.o.selected(&e.name) && self.o.in_time(time)
    }
    /// Whether a word is the name of an entry and no pattern: a file here has that name too,
    /// or it matches nothing as a pattern.
    fn literal(&self, word: &[u8]) -> bool {
        let name = self.name_of(word);
        let mut names = self.archive.items.iter().map(|i| &i.entry.name);
        names.clone().any(|n| *n == name)
            && (fs::symlink_metadata(path(word)).is_ok()
                || !names.any(|n| self.o.matches(&name, n)))
    }
    /// The name that a file or a pattern of this name gets in the archive.
    fn name_of(&self, word: &[u8]) -> Vec<u8> {
        let mut name = options::stored(word);
        if self.o.has("j") {
            name = name.rsplit(|&b| b == b'/').next().unwrap_or(name);
        }
        if self.o.has("k") {
            return dos_name(name);
        }
        name.to_vec()
    }
    fn select(&mut self) -> Result<()> {
        let verb = if self.o.mode == Mode::Delete {
            Verb::Delete
        } else {
            Verb::Copy
        };
        let zone = zone();
        let words = self.o.paths[1..].to_vec();
        let filters = self.o.filters() || self.o.since.or(self.o.before).is_some();
        // -d without a name deletes nothing, and only a copy is without the others.
        if words.is_empty() && filters && (verb == Verb::Copy || self.o.out.is_some()) {
            let mut items = std::mem::take(&mut self.archive.items);
            items.retain(|i| self.takes(&i.entry, zone));
            if items.is_empty() {
                return Err(self.nothing());
            }
            self.archive.items = items;
        }
        for word in words {
            let pattern = self.name_of(&word);
            let mut found = false;
            let exact = verb == Verb::Delete && self.literal(&word);
            for item in &mut self.archive.items {
                let e = &item.entry;
                if !self.o.picks(&pattern, exact, &e.name) {
                    continue;
                }
                found = true;
                let time = e.timestamp(zone).map_or(0, Timestamp::seconds);
                if self.o.selected(&e.name) && self.o.in_time(time) {
                    item.verb = verb;
                }
            }
            if !found {
                let what: &[u8] = if verb == Verb::Delete {
                    b"name not matched: "
                } else {
                    b"not in archive: "
                };
                self.miss(what, &word)?;
            }
        }
        if verb == Verb::Copy && self.o.paths.len() > 1 {
            self.archive.items.retain(|i| i.verb == Verb::Copy);
        }
        Ok(())
    }
    fn miss(&mut self, what: &[u8], name: &[u8]) -> Result<()> {
        self.report.warn(&[what, name])?;
        if self.report.quiet {
            report::unread(&[what, name]);
        }
        self.missing.push(name.to_vec());
        if self.o.has("MM") {
            let cause = io::Error::from(io::ErrorKind::NotFound);
            return Err(self.report.fail_file(&cause, NOT_FOUND, name, 18));
        }
        Ok(())
    }
    /// What `name` leads to can't be read. The rest still goes into the archive,
    /// and the status is 18.
    fn blocked(&mut self, cause: &io::Error, name: &[u8]) -> Result<()> {
        if self.o.has("MM") {
            return Err(self.report.fail_file(cause, NOT_FOUND, name, 18));
        }
        report::unread(&[name, b": ", bu_diag::file_error(cause).as_bytes()]);
        let mut name = plain(name);
        name.pop_if(|b| *b == b'/');
        self.unread.push(name);
        Ok(())
    }
    /// Whether the entry with this plain name can stand for a file that could not be reached.
    fn unknown(&self, entry: &[u8]) -> bool {
        self.unread.iter().any(|name| {
            name.is_empty()
                || self.o.has("j")
                || self.o.has("k")
                || entry
                    .strip_prefix(&name[..])
                    .is_some_and(|rest| rest.is_empty() || rest[0] == b'/')
        })
    }

    // ---- Files, for the other modes.

    fn scan(&mut self) -> Result<()> {
        let operands = self.o.paths[1..].to_vec();
        if self.o.has("R") {
            self.here = true;
            let patterns = operands.iter().map(|word| options::stored(word).to_vec());
            self.find(Path::new("."), &patterns.collect::<Vec<_>>())?;
        } else if operands.is_empty() && matches!(self.o.mode, Mode::Update | Mode::Freshen) {
            self.named(None)?;
        } else {
            for name in operands {
                self.operand(&name)?;
            }
        }
        for item in &self.archive.items {
            // -FS says what is up to date only when nothing at all has changed.
            let edits = matches!(self.o.mode, Mode::Update | Mode::Freshen);
            if item.lost {
                self.report
                    .diagnostic(b"", &item.entry.name, b" missing or early")?;
            } else if edits && item.picked && item.verb == Verb::Keep {
                self.report.diagnostic(b"", &item.entry.name, CURRENT)?;
            }
        }
        if self.o.mode == Mode::Sync && !self.chosen.is_empty() {
            let files = self.chosen.iter().map(|(name, p)| (plain(name), p));
            let files: HashMap<_, _> = files.collect();
            for i in 0..self.archive.items.len() {
                if self.archive.items[i].picked {
                    continue;
                }
                let name = plain(&self.archive.items[i].entry.name);
                // Another entry can have the file already. This one is then an old copy,
                // unless the file can't be read.
                if files.get(&name).is_none_or(|p| self.opens(p)) && !self.unknown(&name) {
                    self.archive.items[i].verb = Verb::Delete;
                }
            }
        }
        if self.o.has("DF") {
            self.archive.items.retain(Item::is_new);
        }
        Ok(())
    }
    fn operand(&mut self, name: &[u8]) -> Result<()> {
        self.here = name == b".";
        if name == b"-" {
            return self.add(path(name), None, name.to_vec());
        }
        let file = Named::operand(name);
        match file.find(self.o.has("y")) {
            Place::Here(meta) => self.visit(&file.path, meta, &[], self.o.has("r")),
            // The name can still be a pattern for entries.
            _ if self.named(Some(name))? => Ok(()),
            Place::Unknown(e) => self.blocked(&e, name),
            Place::Other(_) | Place::Gone => self.miss(b"name not matched: ", name),
        }
    }
    /// Take the files of the entries that match, or those of every entry, and tell
    /// whether there is such an entry.
    fn named(&mut self, word: Option<&[u8]>) -> Result<bool> {
        let pattern = word.map(|word| self.name_of(word));
        let exact = word.is_some_and(|word| self.literal(word));
        let names = self.archive.items.iter().map(|i| &i.entry.name).enumerate();
        let names: Vec<_> = names
            .filter(|(_, n)| pattern.as_ref().is_none_or(|p| self.o.picks(p, exact, n)))
            .map(|(i, n)| (i, n.clone()))
            .collect();
        for (i, name) in &names {
            if word.is_some() {
                self.report.diagnostic(b"including ", name, b"")?;
            }
            let file = Named::entry(word, name);
            match file.find(self.o.has("y")) {
                Place::Here(meta) => self.renew(*i, &file.path, &meta, false)?,
                Place::Other(meta) => self.renew(*i, &file.path, &meta, true)?,
                Place::Unknown(e) if word.is_some() => self.blocked(&e, name)?,
                Place::Gone if word.is_some() => self.gone(*i, &file.path)?,
                Place::Gone | Place::Unknown(_) => self.archive.items[*i].lost = true,
            }
        }
        Ok(!names.is_empty())
    }
    /// The file of an entry that was asked for is not there.
    fn gone(&mut self, index: usize, p: &Path) -> Result<()> {
        // -FS would delete the entry, and -MM asks for the file.
        if self.o.mode == Mode::Sync && self.o.has("MM") {
            let name = self.report.named(p.as_os_str().as_bytes());
            return self.miss(b"name not matched: ", &name);
        }
        self.archive.items[index].lost = true;
        Ok(())
    }
    /// Add a name that a directory holds, and all below it.
    fn find(&mut self, p: &Path, patterns: &[Vec<u8>]) -> Result<()> {
        let name = p.as_os_str().as_bytes();
        match Named::operand(name).find(self.o.has("y")) {
            Place::Here(meta) => self.visit(p, meta, patterns, true),
            Place::Unknown(e) => self.blocked(&e, name),
            // A dangling link, or a file that has gone since its directory was read.
            Place::Other(_) | Place::Gone => {
                match self.old.get(&self.name_of(name)).copied() {
                    // It was there when the archive was made.
                    Some(index) => self.gone(index, p),
                    None => {
                        let bare = name.strip_prefix(b"./").filter(|_| self.here);
                        self.miss(b"name not matched: ", bare.unwrap_or(name))
                    }
                }
            }
        }
    }
    /// Whether the file at `p` can be read, as far as that can be told without a wait.
    fn opens(&self, p: &Path) -> bool {
        let meta = self.metadata(p);
        // `chosen` has only names that were found.
        meta.is_ok_and(|m| m.is_dir() || m.is_symlink() || m.is_file() && File::open(p).is_ok())
    }
    fn metadata(&self, p: &Path) -> Result<fs::Metadata> {
        if self.o.has("y") {
            fs::symlink_metadata(p)
        } else {
            fs::metadata(p)
        }
    }
    /// Add one file, or with `recurse` all that a directory holds. With -R,
    /// `patterns` select the names, matching any trailing part of a path.
    fn visit(
        &mut self,
        p: &Path,
        meta: fs::Metadata,
        patterns: &[Vec<u8>],
        recurse: bool,
    ) -> Result<()> {
        let id = (meta.dev(), meta.ino());
        let dir = meta.is_dir();
        // With links, a directory can hold itself.
        if dir && self.directories.contains(&id) {
            return Ok(());
        }
        if self.is_archive(p, &meta) {
            return Ok(());
        }
        let mut name = options::stored(p.as_os_str().as_bytes()).to_vec();
        if dir && !name.ends_with(b"/") {
            name.push(b'/');
        }
        let wanted = !self.o.has("R")
            || patterns.iter().any(|pattern| {
                let tails = (0..=name.len()).filter(|&i| i == 0 || name[i - 1] == b'/');
                tails
                    .map(|i| &name[i..])
                    .any(|tail| match self.o.has("nw") {
                        true => pattern == tail,
                        false => options::matches_within(pattern, tail),
                    })
            });
        let top = name == b"./" || name == b"/";
        let excluded = dir && self.o.excluded_below(&name);
        if wanted && !top && self.allowed(&meta, p)? {
            self.add(p, Some(&meta), name)?;
        }
        if dir && recurse {
            let mut names = Vec::new();
            let entries = fs::read_dir(p).and_then(|mut entries| {
                entries.try_for_each(|e| e.map(|e| names.push(e.file_name())))
            });
            if let Err(e) = entries.or_else(|e| if excluded { Ok(()) } else { Err(e) }) {
                self.blocked(&e, p.as_os_str().as_bytes())?;
            }
            names.sort();
            self.directories.push(id);
            for name in names {
                self.find(&p.join(name), patterns)?;
            }
            self.directories.pop();
        }
        Ok(())
    }
    /// The archive can stand in a directory that goes into it. So can a link to it, which -y
    /// sees as a file of its own, and which the new archive replaces.
    fn is_archive(&self, p: &Path, meta: &fs::Metadata) -> bool {
        let replaced = || {
            let target = self.replaced.get_or_init(|| {
                let meta = fs::symlink_metadata(path(&self.target)).ok()?;
                Some((meta.dev(), meta.ino()))
            });
            self.o.out.is_none() && *target == Some((meta.dev(), meta.ino()))
        };
        let source = self.archive.source.as_ref();
        source.is_some_and(|s| s.is(meta) || replaced())
            || !meta.is_dir() && p == path(&self.target)
    }
    /// Whether to take this kind of file: -D leaves out folders, and -FI turns named pipes on.
    fn allowed(&mut self, meta: &fs::Metadata, p: &Path) -> Result<bool> {
        if meta.is_dir() {
            return Ok(!self.o.has("D"));
        }
        // A socket goes the way of a file that can't be opened, as it can't.
        let socket = meta.mode() & TYPE == SOCKET;
        if meta.is_file() || meta.is_symlink() || socket {
            return Ok(true);
        }
        let name = p.as_os_str().as_bytes();
        let name = name
            .strip_prefix(b"./")
            .filter(|_| self.here)
            .unwrap_or(name);
        let pipe = meta.mode() & TYPE == crate::FIFO;
        if pipe && self.o.has("FI") {
            self.report.warn(&[b"Reading FIFO (Named Pipe): ", name])?;
            return Ok(true);
        }
        let text: &[u8] = if pipe {
            b"ignoring FIFO (Named Pipe) - use -FI to read: "
        } else {
            b"ignoring special file: "
        };
        self.report.warn(&[text, name])?;
        Ok(false)
    }

    /// Decide about the file that an entry was made of. The entry keeps its name. `other` says
    /// that something of another sort has its place now.
    fn renew(&mut self, index: usize, p: &Path, meta: &fs::Metadata, other: bool) -> Result<()> {
        if !other && (self.is_archive(p, meta) || !self.allowed(meta, p)?) {
            return Ok(());
        }
        let item = &mut self.archive.items[index];
        let name = item.entry.name.clone();
        if !self.o.in_time(meta.mtime()) {
            item.lost = true;
            return Ok(());
        }
        if item.picked || !self.o.selected(&name) {
            return Ok(());
        }
        self.chosen.insert(name.clone(), p.to_owned());
        self.put(Some(index), name, p, Some(meta), other)
    }
    /// Decide about one file that would be `name` in the archive before -j and -k.
    fn add(&mut self, p: &Path, meta: Option<&fs::Metadata>, mut name: Vec<u8>) -> Result<()> {
        let dir = meta.is_some_and(fs::Metadata::is_dir);
        if meta.is_some_and(|m| !self.o.in_time(m.mtime())) {
            if let Some(&i) = self.old.get(&name) {
                self.archive.items[i].lost = true;
            }
            return Ok(());
        }
        if !self.o.selected(&name) {
            return Ok(());
        }
        if self.o.has("j") && dir {
            return Ok(());
        }
        name = self.name_of(&name);
        // The operand . gives its files names without it.
        let bare = p.strip_prefix(".").unwrap_or(p);
        let file = if self.here { bare } else { p };
        if let Some(other) = self.chosen.get(&name) {
            // What replaces an entry can be given twice, however it is written.
            let again = other.strip_prefix(".").unwrap_or(other) == bare;
            if other == file || again && self.old.contains_key(&name) {
                return Ok(());
            }
            let mut names = [other, file].map(|p| {
                let mut name = p.as_os_str().as_bytes().to_vec();
                if dir && !name.ends_with(b"/") {
                    name.push(b'/');
                }
                name
            });
            names.sort_unstable();
            let mut text = [
                b"\tzip warning:   first full name: ",
                &names[0][..],
                b"\n                      second full name: ",
                &names[1],
                b"\n                     name in zip file repeated: ",
                &name,
                b"\n",
            ]
            .concat();
            if self.o.has("j") {
                text.extend(b"                     this may be a result of using -j\n");
            }
            self.report.say(&[&text])?;
            let reason: &[u8] = b"Invalid command arguments (cannot repeat names in zip file)";
            return Err(self.report.fail(&[reason], 16));
        }
        self.chosen.insert(name.clone(), file.to_owned());
        let mut index = self.old.get(&name).copied();
        if index.is_none() {
            let alike = self.alike.get(&plain(&name)).copied();
            index = alike.filter(|&i| !self.archive.items[i].picked);
            // The entry keeps its name.
            if let Some(i) = index {
                name = self.archive.items[i].entry.name.clone();
            }
        } else if index.is_some_and(|i| self.archive.items[i].picked) {
            // Another spelling of the name has brought the file.
            return Ok(());
        }
        self.put(index, name, p, meta, false)
    }
    /// Put a file in the place of an entry, or behind them all, if the mode asks for it.
    fn put(
        &mut self,
        index: Option<usize>,
        name: Vec<u8>,
        p: &Path,
        meta: Option<&fs::Metadata>,
        other: bool,
    ) -> Result<()> {
        let dir = meta.is_some_and(fs::Metadata::is_dir);
        if self.o.has("MM") && !other && meta.is_some_and(fs::Metadata::is_file) {
            if let Err(e) = File::open(p) {
                let file = p.as_os_str().as_bytes();
                return Err(self.report.fail_file(&e, NOT_FOUND, file, 18));
            }
        }
        let now = || SystemTime::now().duration_since(UNIX_EPOCH);
        // A file that is standard input gives its time and its mode.
        let source = match meta {
            None => standard_input().filter(fs::Metadata::is_file),
            Some(_) => None,
        };
        let time = match meta.or(source.as_ref()) {
            Some(meta) => meta.mtime(),
            // A pipe has the time of now.
            None => now().map_or(0, |d| d.as_secs() as i64),
        };
        // The data of a link are its target.
        let length = meta.filter(|m| m.is_file() || m.is_symlink()).map_or(0, fs::Metadata::len);
        let link = match meta {
            Some(m) if m.is_symlink() && !other => {
                Some(fs::read_link(p)?.into_os_string().into_vec())
            }
            _ => None,
        };
        let verb = match index {
            Some(i) => {
                let item = &mut self.archive.items[i];
                item.picked = true;
                let e = &item.entry;
                // A DOS time counts pairs of seconds, and an odd one goes up.
                let step = if e.modified.is_some() { 1 } else { 2 };
                let age = |t: i64| t.saturating_add(step - 1).div_euclid(step);
                let old = e.timestamp(zone()).map(Timestamp::seconds);
                let newer = old.is_none_or(|t| age(time) > age(t));
                // Two links can be made in one second, and their targets have one length.
                let target = link.as_ref().map(|target| bu_crc::crc32(0, target));
                let changed = old.is_none_or(|t| age(time) != age(t))
                    || length != e.size
                    || target.is_some_and(|crc| crc != e.crc);
                let take = match self.o.mode {
                    Mode::Update | Mode::Freshen => newer,
                    Mode::Sync => changed,
                    _ => !self.o.has("DF") || changed,
                };
                if !take {
                    return Ok(());
                }
                if self.o.mode == Mode::Freshen {
                    Verb::Freshen
                } else {
                    Verb::Update
                }
            }
            None if self.o.mode == Mode::Freshen => return Ok(()),
            None => Verb::Add,
        };
        let input = match meta {
            None => Input::Stdin,
            Some(_) if other => Input::Other,
            Some(_) if link.is_some() => Input::Bytes(link.unwrap_or_default()),
            Some(_) if dir => Input::Bytes(Vec::new()),
            Some(_) => Input::File(p.to_owned()),
        };
        let mode = meta.or(source.as_ref()).map_or(FILE | 0o600, MetadataExt::mode);
        let (method, level) = self.o.compression(&name);
        // Appendix D: bit 11 says that the name is UTF-8.
        // In an archive that was there, -UN=n makes names without it.
        let none = self.existed && self.o.unicode == Unicode::No;
        let names_itself = !none && !name.is_ascii() && std::str::from_utf8(&name).is_ok();
        let mut item = Item::new(name, input, mode, time, level)?;
        if names_itself {
            item.entry.flags |= UTF8;
        }
        item.set_method(method);
        item.verb = verb;
        item.length = length;
        if let Some(m) = meta {
            item.path = Some(p.to_owned());
            item.read = Some(m.clone());
            // For a link that is stored as one, this is from before its target
            // was read. A file gets both again when it is opened.
            item.named = Some(m.clone());
            if m.is_symlink() {
                item.length = m.len();
            } else if !dir {
                item.ends = self.o.ends;
            }
            if !self.o.has("X") {
                item.owner_and_times(m);
            }
        }
        if self.o.has("k") {
            // §4.4.2: version 2.0 of MS-DOS, which knows no Unix modes.
            item.entry.creator = 20;
            item.entry.external = if dir { 0x10 } else { 0 };
        }
        match index {
            Some(i) => {
                item.entry.comment = self.archive.items[i].entry.comment.clone();
                let old = std::mem::replace(&mut self.archive.items[i], item);
                self.archive.items[i].old = Some(Box::new(old));
            }
            None => self.archive.items.push(item),
        }
        Ok(())
    }

    // ---- The result.

    fn list(&mut self) -> Result<u8> {
        let edits = self.archive.items.iter().any(|i| i.verb != Verb::Keep);
        let all = self.o.paths.len() == 1 && !edits;
        let head: &[u8] = match self.o.mode {
            _ if all => b"Archive contains:\n",
            Mode::Delete => b"Would Delete:\n",
            Mode::Copy => b"Would Copy:\n",
            _ => b"Would Add/Update:\n",
        };
        let names = !self.o.has("total") && !self.report.quiet;
        if self.o.has("total") && self.report.quiet {
            return Ok(0);
        }
        let (mut count, mut size) = (0u64, 0);
        if names {
            self.report.show(&[head])?;
        }
        let sync = self.o.mode == Mode::Sync;
        for item in &self.archive.items {
            if !all && (item.verb == Verb::Keep || sync && item.verb == Verb::Delete) {
                continue;
            }
            count += 1;
            size += item.input_size();
            if !names {
                continue;
            }
            let e = &item.entry;
            let unicode = if e.flags & UTF8 != 0 {
                Some(match self.o.unicode {
                    Unicode::Escape => escaped(&e.name),
                    _ => e.name.clone(),
                })
            } else {
                unicode_field(e)
                    .filter(|f| f.1 && self.o.unicode != Unicode::No)
                    .map(|f| escaped(&f.0))
            };
            let plain = match &unicode {
                Some(name) if e.flags & UTF8 != 0 || self.o.has("sU") => name,
                _ => &e.name,
            };
            let plain = self.report.named(plain);
            self.report.show(&[b"  ", &plain, b"\n"])?;
            if let Some(name) = unicode.filter(|_| self.o.has("su") && !item.is_new() && self.o.unicode != Unicode::No) {
                self.report
                    .show(&[b"     Escaped Unicode:  ", &name, b"\n"])?;
            }
        }
        let text = format!("Total {count} entries ({size} bytes)\n");
        self.report.show(&[text.as_bytes()])?;
        Ok(0)
    }

    fn nothing(&mut self) -> io::Error {
        let mut hint = Vec::new();
        let loose = self.o.has("r") && self.o.mode != Mode::Delete && !self.o.filters();
        if loose && !self.report.quiet && self.o.paths.len() > 1 {
            hint.extend(b"try: zip");
            for arg in self.o.typed.iter().chain(&self.o.paths[..1]) {
                hint.extend([b" ", &arg[..]].concat());
            }
            hint.extend(b" . -i");
            for arg in &self.o.paths[1..] {
                hint.extend([b" ", &arg[..]].concat());
            }
        } else {
            hint.extend(&self.name);
        }
        self.report.fail(&[b"Nothing to do! (", &hint, b")"], 12)
    }

    fn finish(self) -> Result<u8> {
        let least = if self.unread.is_empty() { 0 } else { 18 };
        self.result().map(|status| status.max(least))
    }
    /// The steps between the choice of the files and the new archive.
    pub(super) fn counted(&mut self) -> Result<()> {
        self.report.step(&[b"Applying filters"])?;
        self.report.step(&[b"Checking dups"])?;
        self.report.step(&[b"Scanning files to update"])?;
        let new = |item: &&Item| item.verb == Verb::Add;
        let new = self.archive.items.iter().filter(new).count();
        self.report.step(&[format!("fcount = {new}").as_bytes()])
    }
    fn result(mut self) -> Result<u8> {
        self.counted()?;
        if self.o.lists() {
            return self.list();
        }
        let changes = self.archive.items.iter().any(|i| i.verb != Verb::Keep);
        let whole = self.o.paths.len() == 1 && self.existed;
        if !changes {
            if self.existed && self.o.out.is_some() && whole {
                for item in &mut self.archive.items {
                    item.verb = Verb::Copy;
                }
            } else if self.o.has("DF") || self.o.has("z") && whole {
            } else if whole && (self.o.has("T") || self.o.has("o") || self.o.has("c")) {
                return self.keep_as_is();
            } else if self.o.has("o") && self.o.paths.len() == 1 {
                return Err(self.absent());
            } else if self.o.mode == Mode::Sync && !self.chosen.is_empty() {
                for item in self.archive.items.iter().filter(|item| item.picked) {
                    self.report.diagnostic(b"", &item.entry.name, CURRENT)?;
                }
                self.report.say(&[b"Archive is current\n"])?;
                return Ok(0);
            } else if self.o.has("A") && self.existed {
            } else if matches!(self.o.mode, Mode::Update | Mode::Freshen) {
                return Ok(12);
            } else if !self.o.include.is_empty() && self.archive.items.is_empty() {
                // An empty archive is the answer to -i, but not to -x.
            } else {
                return Err(self.nothing());
            }
        }
        self.write(true)
    }

    pub(super) fn absent(&mut self) -> io::Error {
        self.report
            .fail(&[b"Missing or empty zip file (", &self.name, b")"], 13)
    }

    /// -T, -o, and -c without anything to add.
    fn keep_as_is(&mut self) -> Result<u8> {
        if self.o.has("T") {
            let archive = path(&self.name).to_owned();
            self.test(&archive, None)?;
        }
        if self.o.has("o") {
            if let Some(time) = self.newest() {
                File::options()
                    .append(true)
                    .open(path(&self.name))?
                    .set_modified(time)?;
            }
        }
        Ok(0)
    }
    fn newest(&self) -> Option<SystemTime> {
        let zone = zone();
        let entries = self.archive.items.iter();
        let newest = entries
            .filter(|i| i.verb != Verb::Delete)
            .filter_map(|i| i.entry.timestamp(zone))
            .map(Timestamp::seconds)
            .max()?;
        UNIX_EPOCH.checked_add(Duration::from_secs(u64::try_from(newest).ok()?))
    }

    /// Check every entry of the new archive, or hand it to -TT's command.
    fn test(&mut self, archive: &Path, volumes: Option<&Volumes>) -> Result<()> {
        let result = if let Some(command) = self.o.tester.clone() {
            // The file replaces {}, or follows the command.
            let file = archive.as_os_str().as_bytes();
            let mut file = [
                b"'",
                &file
                    .split(|&b| b == b'\'')
                    .collect::<Vec<_>>()
                    .join(&b"'\\''"[..])[..],
                b"'",
            ]
            .concat();
            let line = match command.windows(2).position(|w| w == b"{}") {
                Some(i) => [&command[..i], &file[..], &command[i + 2..]].concat(),
                None => {
                    file.insert(0, b' ');
                    [&command[..], &file[..]].concat()
                }
            };
            let mut shell = Command::new("/bin/sh");
            shell.arg("-c").arg(OsString::from_vec(line));
            if self.target == b"-" {
                shell.stdout(Stdio::null());
            }
            shell.status().is_ok_and(|s| s.success())
        } else {
            let source = match volumes {
                Some(v) => v.source(),
                None => Source::open(archive).map_err(|(_, e)| e),
            };
            match source.and_then(|s| self.verify(s)) {
                Ok(good) => good,
                Err(e) => {
                    self.report
                        .show(&[bu_diag::file_error(&e).as_bytes(), b"\n"])?;
                    false
                }
            }
        };
        let name = self.target.clone();
        if !result {
            self.report.show(&[b"test of ", &name, b" FAILED\n"])?;
            return Err(self.report.fail(&[BAD_TEST.as_bytes()], 8));
        }
        self.report.say(&[b"test of ", &name, b" OK\n"])
    }
    fn verify(&mut self, source: Source) -> Result<bool> {
        let mut archive = Archive::open(source)?;
        let verbose = self.report.verbose && !self.report.quiet;
        if verbose {
            self.report
                .say(&[b"Archive:  ", &self.target.clone(), b"\n"])?;
            if !archive.comment.is_empty() {
                let text: Vec<u8> = archive
                    .comment
                    .iter()
                    .copied()
                    .filter(|&b| b != b'\r')
                    .collect();
                self.report.say(&[&text, b"\n"])?;
            }
        }
        let source = archive
            .source
            .as_mut()
            .ok_or_else(|| bad("missing archive"))?;
        let mut good = true;
        for item in &archive.items {
            let e = &item.entry;
            let mut work = Work {
                limit: u64::MAX,
                steps: 0,
            };
            let result = e.decode(source, io::sink(), &mut work, self.o.password.as_deref());
            let name = self.report.named(&e.name);
            let pad = vec![b' '; 22usize.saturating_sub(name.len())];
            match result {
                Ok(()) if verbose => {
                    self.report
                        .say(&[b"    testing: ", &name, &pad, b"   OK\n"])?;
                }
                Ok(()) => {}
                Err(cause) => {
                    good = false;
                    let cause = format!("  {}\n", bu_diag::file_error(&cause));
                    self.report.show(&[&name, &pad, cause.as_bytes()])?;
                }
            }
        }
        if verbose && good {
            let name = self.target.clone();
            self.report
                .say(&[b"No errors detected in compressed data of ", &name, b".\n"])?;
        }
        Ok(good)
    }

    /// Write the archive to a temporary file, test it, and put it in place.
    /// Then delete the files that -m moved.
    pub(super) fn write(mut self, progress: bool) -> Result<u8> {
        let split = self.o.split.filter(|&n| n > 0);
        let target = path(&self.target).to_owned();
        let quiet = Report::new(&self.o, self.target == b"-");
        let report = std::mem::replace(&mut self.report, quiet);
        let mut p = Progress::new(&self.o, report, &self.archive.items);
        if split.is_some() && self.o.has("sv") {
            p.split = Some(target.clone());
            let text = format!("splitsize = {}\n", split.unwrap_or(0));
            p.report.say(&[text.as_bytes()])?;
        }
        if !progress {
            p.ask_archive = false;
        }
        p.report.step(&[b"Open zip file and create temp file"])?;
        if self.target != b"-" && !self.o.has("g") {
            p.report.step(&[b"Creating new zip file"])?;
        }
        if split.is_some() {
            let text = b"Adding spanning/splitting signature at top of archive";
            p.report.step(&[text])?;
        }
        self.archive.progress = Some(p);
        self.archive.password = self.o.password.clone();
        self.archive.form = self.o.form;

        let all: Vec<usize> = (0..self.archive.items.len()).collect();
        let mut status;
        if self.target == b"-" {
            if self.o.has("T") {
                if let Some(p) = &mut self.archive.progress {
                    p.report.warn(&[b"can't use -T on stdout, -T ignored"])?;
                }
            }
            let mut out = io::BufWriter::new(bu_sys::DataOutput);
            // A closed descriptor would take the archive without a word.
            let written = bu_sys::stdout_ready()
                .and_then(|()| self.archive.write(Output::Stream(&mut out), &all))
                .and_then(|status| out.flush().map(|()| status));
            // What is left after an error is not tried again.
            drop(out.into_parts());
            self.take_report();
            status = written.map_err(|e| self.unwritten(e))?;
        } else {
            let (guard, mut file) = self.temporary(&target)?;
            if let Some(size) = split {
                let mut volumes = Volumes::create(guard.path(), size)?;
                volumes.pause = self.o.has("sp").then(|| Pause {
                    bell: self.o.has("sb"),
                    stderr: self.o.has("q"),
                });
                // The scratch file is read back, so it needs its own handle.
                let mut scratch = File::options().read(true).write(true).open(guard.path())?;
                let written = self
                    .archive
                    .write(Output::Volumes(&mut volumes, &mut scratch), &all);
                self.take_report();
                status = written.map_err(|e| self.unwritten(e))?;
                self.vacant(&volumes.names(&target))?;
                if self.o.has("T") {
                    let staged = match self.o.tester {
                        Some(_) => volumes.stage(&target)?,
                        None => target.clone(),
                    };
                    self.test(&staged, Some(&volumes))?;
                }
                let time = self.newest().filter(|_| self.o.has("o"));
                self.placed()?;
                volumes
                    .keep(&target, time)
                    .map_err(|e| self.report.fail_file(&e, NO_OUTPUT, &self.target, 15))?;
            } else {
                let written = self.archive.write(Output::File(&mut file), &all);
                self.take_report();
                status = written.map_err(|e| self.unwritten(e))?;
                self.vacant(std::slice::from_ref(&target))?;
                file.sync_all()?;
                if self.o.has("T") {
                    self.test(guard.path(), None)?;
                }
                if let (Some(source), None) = (&self.archive.source, &self.o.out) {
                    file.set_permissions(source.metadata()?.permissions())?;
                }
                if let Some(time) = self.newest().filter(|_| self.o.has("o")) {
                    file.set_modified(time)?;
                }
                drop(file);
                self.placed()?;
                install(guard, &target)?;
            }
        }
        if self.o.has("m") && self.o.mode != Mode::Delete {
            status = status.max(self.remove()?);
        }
        let (entries, bytes) = self.added();
        self.report.close_log(entries, bytes)?;
        Ok(status)
    }
    fn placed(&mut self) -> Result<()> {
        if !self.o.has("g") {
            self.report.step(&[b"Replacing old zip file"])?;
        }
        self.report.step(&[b"Setting file type"])
    }
    /// The report of an archive that could not be written.
    fn unwritten(&mut self, e: io::Error) -> io::Error {
        let full = is_full(&e);
        let lost = e.kind() == io::ErrorKind::BrokenPipe || bu_sys::stdout_ready().is_err();
        if full || lost && self.target == b"-" {
            if let Err(e) = self.report.end_line() {
                return e;
            }
            let what = "Output file write failure";
            self.report
                .fail_file(&e, what, b"write error on zip file", 14)
        } else {
            e
        }
    }
    /// Check the names of the new files before the first one is put in place:
    /// none may belong to an input, even one that is left out, to the archive
    /// that -O keeps, or to a directory.
    fn vacant(&mut self, names: &[PathBuf]) -> Result<()> {
        let mut found = BTreeSet::new();
        for name in names {
            let text = name.as_os_str().as_bytes();
            let old = match fs::symlink_metadata(name) {
                Ok(old) if old.is_dir() => Err(io::ErrorKind::IsADirectory.into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                old => old,
            };
            let old = old.map_err(|e| self.report.fail_file(&e, NO_OUTPUT, text, 15))?;
            // A link can hold the place of a volume.
            let read = self.archive.source.as_ref().is_some_and(|s| {
                s.holds(&old) || fs::metadata(name).is_ok_and(|leads_to| s.holds(&leads_to))
            });
            if read && self.o.out.is_none() {
                // The new archive holds what this one did, and `visit` leaves
                // this name out of the inputs.
                continue;
            }
            if read {
                let why: &[&[u8]] = &[NO_OUTPUT.as_bytes(), b" (", text, b" is being read)"];
                return Err(self.report.fail(why, 15));
            }
            found.insert((old.dev(), old.ino()));
        }
        if found.is_empty() {
            return Ok(());
        }
        let new = self.archive.items.iter().filter(|i| i.is_new());
        let named = match self.o.mode {
            // These name entries.
            Mode::Delete | Mode::Copy => &[],
            _ => &self.o.paths[1..],
        };
        let named = named.iter().map(|name| path(name));
        for input in new.filter_map(|i| i.path.as_deref()).chain(named) {
            let mut ids = [fs::symlink_metadata(input), fs::metadata(input)]
                .into_iter()
                .flatten();
            if ids.any(|m| found.contains(&(m.dev(), m.ino()))) {
                let text = input.as_os_str().as_bytes();
                let why: &[&[u8]] = &[NO_OUTPUT.as_bytes(), b" (", text, b" is also an input)"];
                return Err(self.report.fail(why, 15));
            }
        }
        Ok(())
    }
    /// The report goes with the archive while it is written.
    fn take_report(&mut self) {
        if let Some(p) = &mut self.archive.progress {
            std::mem::swap(&mut self.report, &mut p.report);
        }
    }
    fn added(&self) -> (u64, u64) {
        self.archive.progress.as_ref().map_or((0, 0), |p| p.added)
    }
    fn temporary(&mut self, target: &Path) -> Result<(bu_sys::ScratchFile, File)> {
        let name = format!(".zip-{}", std::process::id());
        // The cleanup would remove an archive with a temporary name, and some
        // file systems take .ZIP for .zip.
        let last = target.file_name().unwrap_or_default().as_bytes();
        if last.to_ascii_lowercase().starts_with(name.as_bytes()) {
            self.take_report();
            let text = target.as_os_str().as_bytes();
            let why: &[&[u8]] = &[
                NO_OUTPUT.as_bytes(),
                b" (",
                text,
                b" is a reserved temporary path)",
            ];
            return Err(self.report.fail(why, 15));
        }
        let temp = match &self.o.temp {
            Some(dir) => dir.join(&name),
            None => target.with_file_name(&name),
        };
        let private = self.archive.source.is_some() && self.o.out.is_none();
        let mode = if private { 0o600 } else { 0o666 };
        bu_sys::ScratchFile::create_with_mode(temp.clone(), mode).map_err(|e| {
            let report = self
                .archive
                .progress
                .as_mut()
                .map_or(&mut self.report, |p| &mut p.report);
            if self.o.temp.is_some() {
                let temp = temp.as_os_str().as_bytes();
                report.fail_file(&e, "Temporary file failure", temp, 10)
            } else {
                let target = target.as_os_str().as_bytes();
                report.fail_file(&e, NO_OUTPUT, target, 15)
            }
        })
    }
    /// Delete the files behind the new entries, and the directories that
    /// this leaves empty.
    fn remove(&mut self) -> Result<u8> {
        let mut status = 0;
        let mut changes = Changes::default();
        for item in self.archive.items.iter().rev() {
            let Some(p) = item.path.as_deref().filter(|_| item.is_new()) else {
                continue;
            };
            let result = if item.entry.kind == DIR {
                use io::ErrorKind::{DirectoryNotEmpty, NotADirectory, NotFound};
                match fs::remove_dir(p) {
                    // Through a link, a directory has two names. It is gone with the
                    // first, and the link stays, as with the original.
                    Err(e) if matches!(e.kind(), DirectoryNotEmpty | NotADirectory | NotFound) => {
                        Ok(())
                    }
                    other => other,
                }
            } else {
                changes.remove(item, p, self.o.has("y"))
            };
            if let Err(e) = result {
                let cause = bu_diag::file_error(&e);
                let name = p.as_os_str().as_bytes();
                self.report
                    .warn(&[b"could not delete ", name, b": ", cause.as_bytes()])?;
                status = 18;
            }
        }
        Ok(status)
    }
}

/// The change times that -m itself gave to files, by device and inode: to
/// delete one name of a file changes the file for its other names.
#[derive(Default)]
struct Changes {
    times: BTreeMap<(u64, u64), (i64, i64)>,
    /// The files that lost a name. A directory that is reached through a link gives
    /// one name two paths.
    gone: BTreeSet<(u64, u64)>,
}

impl Changes {
    /// Whether the object read is no longer the one found, or was written to.
    /// A writer can set the modification time back, but not the change time.
    fn since(&self, read: &fs::Metadata, now: &fs::Metadata) -> bool {
        let id = |m: &fs::Metadata| (m.dev(), m.ino());
        let data = |m: &fs::Metadata| (m.len(), m.mtime(), m.mtime_nsec());
        let time = |m: &fs::Metadata| (m.ctime(), m.ctime_nsec());
        let ours = self.times.get(&id(read)).copied();
        id(read) != id(now)
            || read.file_type() != now.file_type()
            || (read.is_file() || read.is_symlink()) && data(read) != data(now)
            || read.is_file() && ours.unwrap_or(time(read)) != time(now)
    }

    /// Delete the name of an entry's file, if it still leads to what was read.
    fn remove(&mut self, item: &Item, p: &Path, links: bool) -> Result<()> {
        // A log can have been rotated or extended since it was read.
        let changed = || Err(io::Error::other("changed after it was read"));
        let (Some(read), Some(named)) = (&item.read, &item.named) else {
            return changed();
        };
        let now = match fs::symlink_metadata(p) {
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && self.gone.contains(&(named.dev(), named.ino())) =>
            {
                return Ok(())
            }
            other => other?,
        };
        if self.since(named, &now) {
            return changed();
        }
        // With -y a link stands for itself, so what was read must have the name.
        let file = if now.is_symlink() && !links {
            fs::metadata(p)
        } else {
            Ok(now.clone())
        };
        match file {
            Ok(file) if self.since(read, &file) => return changed(),
            // The file behind the link was an entry too, and is gone by now.
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let shared = now.is_file() && now.nlink() > 1;
        let file = if shared { File::open(p).ok() } else { None };
        fs::remove_file(p)?;
        self.gone.insert((now.dev(), now.ino()));
        if let Some(left) = file.and_then(|f| f.metadata().ok()) {
            let time = (left.ctime(), left.ctime_nsec());
            self.times.insert((left.dev(), left.ino()), time);
        }
        Ok(())
    }
}

/// Put a finished file in place, also from another file system.
pub(super) fn install(guard: bu_sys::ScratchFile, target: &Path) -> Result<()> {
    let Err(e) = fs::rename(guard.path(), target) else {
        return Ok(());
    };
    if e.kind() != io::ErrorKind::CrossesDevices {
        return Err(e);
    }
    let near = target.with_file_name(format!(".zip-{}", std::process::id()));
    let mut from = File::open(guard.path())?;
    let meta = from.metadata()?;
    let (copy, mut to) = bu_sys::ScratchFile::create(near)?;
    io::copy(&mut from, &mut to)?;
    to.set_permissions(meta.permissions())?;
    to.set_modified(meta.modified()?)?;
    to.sync_all()?;
    fs::rename(copy.path(), target)
}
