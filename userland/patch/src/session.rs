//! One run of patch(1): settle the options, then change one file at a time.
use crate::headers::{Git, Kind, Move, Unusable, epoch, git, header, hunks, named, sections};
use crate::later::{Change, Keeper, Later, What};
use crate::write::{Look, contents, is_unread, same_file, text_of, writable, write_output};
use crate::{GARBAGE, NO_PATCH, indent, invalid};
use bu_diff::{Outcome, PatchError, PatchOptions, Style, apply_defined};
use bu_opt::Parsed;
use bu_time::{Timestamp, Zone};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    io::{self, BufRead, Read, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

fn has(p: &Parsed, key: &str) -> bool {
    p.options.iter().any(|o| o.name == key)
}
pub(crate) fn value<'a>(p: &Parsed<'a>, key: &str) -> Option<&'a OsStr> {
    p.options
        .iter()
        .rev()
        .find(|o| o.name == key)
        .and_then(|o| o.value)
}
fn number(p: &Parsed, key: &str, what: &str) -> io::Result<Option<usize>> {
    let read = |v: &OsStr| {
        v.to_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| invalid(format!("{what} {} is not a number", v.display())))
    };
    value(p, key).map(read).transpose()
}
pub(crate) fn os_reason(what: &str, name: &OsStr, e: &io::Error) -> io::Error {
    let reason = bu_diag::file_error(e);
    if e.kind() == io::ErrorKind::StorageFull {
        return invalid(format!("write error : {reason}"));
    }
    invalid(format!("Can't {what} {} : {reason}", name.display()))
}
fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// What to do with a file that the caller may not write.
#[derive(Clone, Copy, PartialEq)]
enum ReadOnly {
    Ignore,
    Warn,
    Fail,
}

/// A name as messages show it. As in the original, no locale changes that.
pub(crate) fn quoted(style: bu_quote::Style, name: &[u8]) -> Vec<u8> {
    let mut out = style.quote_in(name, bu_bytes::Charset::Bytes);
    if style == bu_quote::Style::Escape && name.contains(&b' ') {
        let parts: Vec<_> = name.split(|&c| c == b' ').collect();
        let parts = parts.iter().map(|part| quoted(style, part));
        out = parts.collect::<Vec<_>>().join(&b' ');
    }
    out
}
struct Session<'a> {
    options: &'a Parsed<'a>,
    output: Option<&'a OsStr>,
    quiet: bool,
    verbose: bool,
    dry: bool,
    quoting: bu_quote::Style,
}
impl Session<'_> {
    fn has(&self, key: &str) -> bool {
        has(self.options, key)
    }
    fn stream(&self) -> Box<dyn Write> {
        if self.output.is_some_and(|o| o == "-") {
            Box::new(io::stderr())
        } else {
            Box::new(bu_sys::Stdout)
        }
    }
    fn say(&self, parts: &[&[u8]]) -> io::Result<()> {
        let mut line = parts.concat();
        line.push(b'\n');
        self.stream()
            .write_all(&line)
            .map_err(|e| write_failed(bu_diag::file_error(&e)))
    }
    fn progress(&self, parts: &[&[u8]]) -> io::Result<()> {
        if self.quiet {
            return Ok(());
        }
        self.say(parts)
    }
    fn detail(&self, parts: &[&[u8]]) -> io::Result<()> {
        if self.verbose {
            self.say(parts)?;
        }
        Ok(())
    }
    /// Say that `target` stays as it is, being no file of the kind that the patch is for.
    fn unlike(&self, target: &Path, kind: Kind) -> io::Result<bool> {
        let kind: &[u8] = match kind {
            Kind::File => b" is not a regular file",
            Kind::Link => b" is not a symbolic link",
        };
        let shown = self.quoted(target);
        self.say(&[b"File ", &shown, kind, b" -- refusing to patch"])?;
        Ok(true)
    }
    /// Whether `target` has to stay as it is, being read-only.
    fn refuses(&self, target: &Path, read_only: ReadOnly) -> io::Result<bool> {
        let shown = self.quoted(target);
        let open = fs::OpenOptions::new().write(true).open(target);
        if read_only == ReadOnly::Ignore
            || !open.is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
        {
            return Ok(false);
        }
        let refused = read_only == ReadOnly::Fail;
        let action: &[u8] = if refused {
            b"refusing to patch"
        } else {
            b"trying to patch anyway"
        };
        self.say(&[b"File ", &shown, b" is read-only; ", action])?;
        Ok(refused)
    }
    fn quoted(&self, name: impl AsRef<OsStr>) -> Vec<u8> {
        quoted(self.quoting, name.as_ref().as_bytes())
    }
    /// The answer to a question, without its newline. It is empty when no
    /// terminal is there to answer.
    fn answer(&self, prompt: &str) -> io::Result<Vec<u8>> {
        let mut dest = self.stream();
        dest.write_all(prompt.as_bytes())?;
        dest.flush()?;
        let mut answer = Vec::new();
        if let Ok(tty) = fs::File::open("/dev/tty") {
            io::BufReader::new(tty).read_until(b'\n', &mut answer)?;
        }
        if answer.is_empty() {
            dest.write_all(b"\n")?;
        }
        Ok(answer.trim_ascii_end().to_vec())
    }
    fn agrees(&self, prompt: &str) -> io::Result<bool> {
        let answer = self.answer(prompt)?;
        Ok(matches!(answer.first(), Some(b'y' | b'Y')))
    }

    /// Settle a patch that looks as if it was made the other way around.
    /// `lead` states the finding, and `end` ends each line about it.
    fn direction(&self, lead: &[u8], reversed: bool) -> io::Result<Direction> {
        let (assume, assuming) = if reversed {
            ("Ignore -R? [n] ", "Ignoring -R.")
        } else {
            ("Assume -R? [n] ", "Assuming -R.")
        };
        if self.has("forward") {
            self.say(&[lead, b"Skipping patch."])?;
            return Ok(Direction::Skip);
        }
        if self.has("batch") {
            self.say(&[lead, assuming.as_bytes()])?;
            return Ok(Direction::Turn);
        }
        self.stream().write_all(lead)?;
        if self.agrees(assume)? {
            Ok(Direction::Turn)
        } else if self.agrees("Apply anyway? [n] ")? {
            Ok(Direction::Keep)
        } else {
            self.progress(&[b"Skipping patch."])?;
            Ok(Direction::Skip)
        }
    }

    /// A patch can name the version of the file that it needs, in a line above it. That
    /// has to be a word of the file.
    fn version(&self, leading: &[u8], source: &[u8]) -> io::Result<()> {
        let rows = leading.split(|&c| c == b'\n');
        let mut found = rows.filter_map(|row| row.trim_ascii_start().strip_prefix(b"Prereq:"));
        let Some(words) = found.next_back().map(<[u8]>::trim_ascii) else {
            return Ok(());
        };
        let version = words.split(u8::is_ascii_whitespace).next();
        let version = version.unwrap_or_default();
        let mut words = source.split(u8::is_ascii_whitespace);
        if version.is_empty() {
            return Ok(());
        }
        let shown = self.quoted(OsStr::from_bytes(version));
        if words.any(|word| word == version) {
            let end = b" version.";
            return self.detail(&[b"Good.  This file appears to be the ", &shown, end]);
        }
        let lacks = [b"his file doesn't appear to be the ", &shown[..], b" version -- "].concat();
        if self.has("force") {
            return self.progress(&[b"Warning: t", &lacks, b"patching anyway."]);
        }
        if self.has("batch") {
            let text = [b"T", &lacks[..], b"aborting."].concat();
            return Err(invalid(String::from_utf8_lossy(&text)));
        }
        self.stream().write_all(&[b"T", &lacks[..]].concat())?;
        if self.agrees("patch anyway? [n] ")? {
            Ok(())
        } else {
            Err(invalid("aborted"))
        }
    }

    /// The lines before a patch's first hunk, which may say what it changes.
    fn leading(&self, text: &[u8]) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let rule = b"--------------------------";
        self.say(&[b"The text leading up to this was:"])?;
        self.say(&[rule])?;
        for line in text.split_inclusive(|&c| c == b'\n') {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            self.say(&[b"|", line])?;
        }
        self.say(&[rule])
    }
}
#[derive(PartialEq)]
enum Direction {
    Keep,
    Turn,
    Skip,
}

fn write_failed(reason: String) -> io::Error {
    io::Error::other(format!("write error : {reason}"))
}
/// Remove the carriage return before each newline.
fn strip_returns(delta: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(delta.len());
    for line in delta.split_inclusive(|&c| c == b'\n') {
        match line.strip_suffix(b"\r\n") {
            Some(text) => {
                bytes.extend(text);
                bytes.push(b'\n');
            }
            None => bytes.extend(line),
        }
    }
    bytes
}

/// Counts the lines of the input up to one place after another.
struct Lines<'a> {
    data: &'a [u8],
    at: usize,
    seen: usize,
}
impl Lines<'_> {
    /// The number of the line that `place` is on.
    fn number(&mut self, place: usize) -> usize {
        if place < self.at {
            (self.at, self.seen) = (0, 0);
        }
        let more = &self.data[self.at..place];
        self.seen += more.iter().filter(|&&c| c == b'\n').count();
        self.at = place;
        1 + self.seen
    }
}
/// Finds the lines of `data` in the input as it was sent, which has the same number of them.
struct Twin<'a> {
    data: &'a [u8],
    sent: &'a [u8],
    at: usize,
    there: usize,
}
impl Twin<'_> {
    /// Where the line that starts at `place` in `data` starts in `sent`.
    fn place(&mut self, place: usize) -> usize {
        if place < self.at {
            (self.at, self.there) = (0, 0);
        }
        let more = &self.data[self.at..place];
        let rows = more.iter().filter(|&&c| c == b'\n').count();
        let rest = self.sent[self.there..].split_inclusive(|&c| c == b'\n');
        self.there += rest.take(rows).map(<[u8]>::len).sum::<usize>();
        self.at = place;
        self.there
    }
}
fn instant(stamp: &[u8], zone: &Zone) -> Option<Timestamp> {
    let text = std::str::from_utf8(stamp).ok()?.trim();
    let epoch = Timestamp::new(0, 0).ok()?;
    if text.is_empty() {
        return None;
    }
    zone.parse(text, epoch).ok()
}

pub(crate) fn run(p: &Parsed) -> io::Result<u8> {
    let mut later = Later::default();
    let result = patch(p, &mut later);
    if result.is_err() {
        // The files before the one with the error keep their changes and their rejects.
        let _ = later.flush();
        later.tidy();
        if let Some(keeper) = &mut later.keeper {
            let _ = keeper.files.write_rejects(|_, _| Ok(()));
        }
    }
    result
}
fn patch<'a>(p: &'a Parsed<'a>, later: &mut Later<'a>) -> io::Result<u8> {
    let raw = |key: &str| value(p, key);
    let has = |key: &str| has(p, key);
    let usage = |reason: &str| -> io::Result<u8> {
        let mut err = io::stderr().lock();
        if !reason.is_empty() {
            writeln!(err, "patch: {reason}")?;
        }
        writeln!(err, "patch: Try 'patch --help' for more information.")?;
        Ok(2)
    };
    let diff3 = match raw("merge").map(OsStrExt::as_bytes) {
        None | Some(b"merge") => false,
        Some(b"diff3") => true,
        _ => return usage(""),
    };
    let quoting = match raw("quoting-style") {
        None => std::env::var("QUOTING_STYLE")
            .ok()
            .and_then(|s| bu_quote::Style::parse(&s))
            .unwrap_or(bu_quote::Style::Shell),
        Some(v) => match v.to_str().and_then(bu_quote::Style::parse) {
            Some(style) => style,
            None => {
                let v = v.display();
                return usage(&format!("invalid argument '{v}' for 'quoting style'"));
            }
        },
    };
    let read_only = match raw("read-only").map(OsStrExt::as_bytes) {
        Some(b"ignore") => ReadOnly::Ignore,
        None | Some(b"warn") => ReadOnly::Warn,
        Some(b"fail") => ReadOnly::Fail,
        _ => return usage(""),
    };
    let format = match raw("reject-format").map(OsStrExt::as_bytes) {
        None => None,
        Some(b"context") => Some(Style::Context),
        Some(b"unified") => Some(Style::Unified),
        _ => return usage(""),
    };
    let zone = match p
        .options
        .iter()
        .rev()
        .find(|o| matches!(o.name, "set-time" | "set-utc"))
    {
        None => None,
        Some(o) if o.name == "set-utc" => Some(Zone::utc()),
        Some(_) => {
            let tz = std::env::var("TZ").ok();
            Some(Zone::load(tz.as_deref()).unwrap_or_else(|_| Zone::utc()))
        }
    };
    let strip = number(p, "strip", "strip count")?;
    let fuzz = number(p, "fuzz", "fuzz factor")?.unwrap_or(2);
    // Files never come out of version control, whatever these say.
    number(p, "get", "get option value")?;
    number(p, "debug", "debugging option")?;
    let control = std::env::var_os("VERSION_CONTROL");
    for (option, what) in [
        ("prefix", "prefix"),
        ("basename-prefix", "basename prefix"),
        ("suffix", "suffix"),
    ] {
        if raw(option).is_some_and(OsStr::is_empty) {
            return Err(invalid(format!("backup {what} is empty")));
        }
    }
    let suffix = std::env::var_os("SIMPLE_BACKUP_SUFFIX").filter(|s| !s.is_empty());
    let backup = match bu_copy::Backup::from_env(
        raw("version-control"),
        Some(
            raw("suffix")
                .or(suffix.as_deref())
                .unwrap_or_else(|| OsStr::new(".orig")),
        ),
    ) {
        Ok(value) => value,
        Err(_) => {
            let (v, option) = if let Some(v) = raw("version-control") {
                (v, "--version-control or -V option")
            } else {
                (control.as_deref().unwrap_or_default(), "$VERSION_CONTROL")
            };
            let mut err = io::stderr().lock();
            write!(err, "patch: invalid argument '")?;
            for &c in v.as_bytes() {
                if c.is_ascii_graphic() && !matches!(c, b'\\' | b'\'') {
                    err.write_all(&[c])?;
                } else {
                    write!(err, "\\{c:03o}")?;
                }
            }
            writeln!(
                err,
                "' for '{option}'\nValid arguments are:\n  - 'none', 'off'\n  - 'simple', 'never'\n  - 'existing', 'nil'\n  - 'numbered', 't'"
            )?;
            return Ok(2);
        }
    };
    let extra = if has("input") { 1 } else { 2 };
    if let Some(name) = p.operands.get(extra) {
        return usage(&format!("{}: extra operand", name.display()));
    }
    if let Some(dir) = raw("directory") {
        std::env::set_current_dir(dir).map_err(|e| os_reason("change to directory", dir, &e))?;
    }
    let file = p.operands.first().map(PathBuf::from);
    let output = raw("output");
    // An output that cannot be written stops the run before anything changes.
    let created = |name: &OsStr| {
        let name = name.to_owned();
        move |e: io::Error| os_reason("create file", &name, &e)
    };
    if let Some(path) = output.filter(|o| *o != "-") {
        let path_ = Path::new(path);
        let parent = path_.parent().filter(|dir| !dir.as_os_str().is_empty());
        parent
            .map_or(Ok(()), |dir| fs::metadata(dir).map(drop))
            .and_then(|()| writable(path_))
            .map_err(created(path))?;
    }
    let input = raw("input")
        .or_else(|| p.operands.get(1).copied())
        .unwrap_or_else(|| "-".as_ref());
    let mut data = vec![];
    bu_io::input(input)
        .map_err(|e| os_reason("open patch file", input, &e))?
        .read_to_end(&mut data)?;
    let sent = data;
    // An ed script can add text that has such a patch in it.
    let plain = if has("ed") { None } else { indent::plain(&sent) };
    let other = ["unified", "context", "normal"].iter().any(|name| has(name));
    let plain = plain.or_else(|| if other { None } else { indent::script(&sent, !has("ed")) });
    let (data, indents) = match &plain {
        Some(plain) => (&plain.data[..], &plain.moved[..]),
        None => (&sent[..], &[][..]),
    };
    // The last of these options wins.
    let loud = p
        .options
        .iter()
        .rev()
        .find(|o| matches!(o.name, "quiet" | "silent" | "verbose"))
        .map(|o| o.name == "verbose");
    let s = Session {
        options: p,
        output,
        quiet: loud == Some(false),
        verbose: loud == Some(true),
        dry: has("dry-run"),
        quoting,
    };
    if data.is_empty() {
        let found = file.as_ref().and_then(|file| match has("follow-symlinks") {
            true => fs::metadata(file).ok(),
            false => fs::symlink_metadata(file).ok(),
        });
        let regular = found.as_ref().is_some_and(fs::Metadata::is_file);
        let mut status = 0;
        // Nothing to change in FILE, and -o still gets its text.
        if let (Some(out), Some(file), true) = (output, &file, regular) {
            let text = fs::read(file).map_err(|e| os_reason("open file", file.as_ref(), &e))?;
            let verb: &[u8] = if s.dry { b"checking" } else { b"patching" };
            let name = s.quoted(file);
            let from = [b" (read from ", &name[..], b")"].concat();
            s.progress(&[verb, b" file ", &s.quoted(out), &from])?;
            if out == "-" {
                bu_diag::stdout(|out| out.write_all(&text))
                    .map_err(|e| bu_diag::write_reason(&e).map_or(e, write_failed))?;
            } else if !s.dry && !same_file(file, out.as_ref()) {
                write_output(out.as_ref(), &text, true).map_err(created(out))?;
            }
        } else if let (Some(out), Some(file), Some(_)) = (output, &file, found) {
            s.unlike(file, Kind::File)?;
            status = 1;
            // An older output stays, as after a patch that is refused.
            if out != "-" && !s.dry && !Path::new(out).is_file() {
                match write_output(out.as_ref(), b"", true) {
                    Err(e) if is_unread(&e) => {}
                    written => written.map_err(created(out))?,
                }
            }
        }
        s.detail(&[NO_PATCH])?;
        return Ok(status);
    }
    let dry = s.dry;
    // POSIX patch deletes no file, and with -o the input stays.
    let posix = has("posix") || std::env::var_os("POSIXLY_CORRECT").is_some();
    let removes = output.is_none() && (!posix || has("remove-empty-files"));
    // Whether a file whose patch fits imperfectly gets a backup.
    let backs_up =
        has("backup") || has("backup-if-mismatch") || !has("no-backup-if-mismatch") && !posix;
    let mut lines_read = Lines {
        data,
        at: 0,
        seen: 0,
    };
    let mut twin = Twin {
        data,
        sent: &sent,
        at: 0,
        there: 0,
    };
    let mut status = 0;
    // The text for -o, once a file has been read for it.
    let mut combined: Option<Vec<u8>> = None;
    // The files that were left alone. If -o names one of them, it stays.
    let mut refused_files: Vec<PathBuf> = vec![];
    let chunks = sections(data)?;
    // Bytes of the input that earlier hunks and their headers have used.
    let mut used = 0;
    let garbage = |s: &Session| {
        s.detail(&[NO_PATCH])
            .err()
            .unwrap_or_else(|| invalid(GARBAGE))
    };
    let gits = chunks.iter().map(|chunk| git(chunk));
    let gits = gits.collect::<io::Result<Vec<Option<Git>>>>()?;
    let waits = gits.iter().flatten().any(|g| g.moves.is_some());
    let starts = if waits && !has("reverse") {
        starts(&gits)
    } else {
        HashSet::new()
    };
    let mut names = vec![];
    if file.is_none() {
        for (chunk, git) in chunks.iter().zip(&gits) {
            named(chunk, git.as_ref(), strip, &mut names);
        }
    }
    let mut keeper = Keeper::new(p, backup, quoting);
    let read = if input == "-" {
        let stdin = io::stdin().as_fd().try_clone_to_owned();
        stdin.and_then(|fd| fs::File::from(fd).metadata())
    } else {
        fs::metadata(input)
    };
    keeper.files.take_file(read);
    let written = output.filter(|o| *o != "-").map(PathBuf::from);
    for name in names.iter().chain(&written) {
        keeper.files.take(name);
    }
    later.keeper = Some(keeper);
    later.dry = dry;
    // A line that ends the input early does not count, except for the one about a missing
    // newline.
    let last = data.split_inclusive(|&c| c == b'\n').next_back();
    let mut cut = last.is_some_and(|l| !l.ends_with(b"\n") && !l.starts_with(b"\\ "));
    let count = chunks.len();
    // Whether no part had anything to do.
    let mut idle = true;
    for (number, (chunk, git)) in chunks.into_iter().zip(gits).enumerate() {
        // Sections are slices of the input, in order.
        let begin = chunk.as_ptr() as usize - data.as_ptr() as usize;
        // Text between two parts starts the patch of another commit.
        let apart = !data[used.min(begin)..begin].trim_ascii().is_empty();
        if apart || git.is_none() || starts.contains(&number) {
            later.flush()?;
        }
        // A Git change of the name or the mode alone, or an empty creation or deletion,
        // has no file headers or hunks. Use the ordinary target checks, backup and
        // publication path.
        let bare = git.as_ref().is_some_and(|g| g.header == chunk.len());
        let git = git.unwrap_or_default();
        let first_row = 1 + chunk.iter().take_while(|&&c| c != b'\n').count();
        let (modes, file_change) = (git.modes, git.change);
        let mut delta = Cow::Borrowed(&chunk[git.header..]);
        // What a patch without hunks has above it is all that it has.
        let prefix = if bare { git.known } else { git.header };
        let mut cut_here = || {
            let cut = number + 1 == count && std::mem::take(&mut cut);
            if cut {
                s.say(&[b"patch unexpectedly ends in middle of line"])
            } else {
                Ok(())
            }
        };
        // Headers that end in a carriage return came through a transport
        // that added one to every line. Other returns belong to the text.
        let returns = {
            let named = delta.starts_with(b"--- ")
                || delta.starts_with(b"*** ")
                || delta.starts_with(b"Index: ");
            let mut rows = delta.split_inclusive(|&c| c == b'\n');
            let count = if named { 2 } else { 1 };
            !has("binary")
                && !delta.is_empty()
                && rows.by_ref().take(count).all(|l| l.ends_with(b"\r\n"))
        };
        if returns {
            delta = Cow::Owned(strip_returns(&delta));
        }
        let delta = delta.as_ref();
        let mut lines = delta.split_inclusive(|&c| c == b'\n');
        let first = lines.next().unwrap_or_default();
        let second = lines.next().unwrap_or_default();
        let context = first.starts_with(b"*** ") && second.starts_with(b"--- ");
        let unified = first.starts_with(b"--- ") && second.starts_with(b"+++ ");
        let mut opt = PatchOptions {
            reverse: has("reverse"),
            fuzz,
        };
        let index = first.strip_prefix(b"Index: ");
        let offsets = hunks(delta);
        let mut names = git.names;
        // Undoing a copy changes the file that was copied, or makes it from the copy.
        let undone = git.moves == Some(Move::Copy)
            && opt.reverse
            && names.as_ref().is_none_or(|[old, _]| {
                let old = later.relative(old, strip);
                old.map_or(true, |old| old.symlink_metadata().is_ok())
            });
        let moves = git.moves.filter(|_| !undone);
        let mut heads = if let Some(names) = names.as_ref().filter(|_| bare) {
            names.clone().map(|name| Some((name, b"".as_slice())))
        } else if context || unified {
            [Some(header(first)?), Some(header(second)?)]
        } else if first.starts_with(b"--- ") && second.starts_with(b"@@ -") {
            [Some(header(first)?), None]
        } else if first.starts_with(b"+++ ") && second.starts_with(b"@@ -") {
            [None, Some(header(first)?)]
        } else if let (Some(names), true) = (&names, offsets.first() == Some(&0)) {
            names.clone().map(|name| Some((name, b"".as_slice())))
        } else if let Some(path) = index {
            let name = OsStr::from_bytes(path.trim_ascii_end());
            [Some((PathBuf::from(name), b"".as_slice())), None]
        } else {
            [None, None]
        };
        // diff -N dates the missing side at the Unix epoch. Require
        // an empty range too, since real files may have that mtime.
        let mut absent = [false; 2];
        // A side named /dev/null must be empty as well.
        let mut whole = [true; 2];
        if unified || context {
            let range = lines.find(|l| l.starts_with(b"@@ ") || l.starts_with(b"*** "));
            if let Some(row) = range {
                let mut fields = row.split(|&b| b == b' ').skip(1);
                let empty = if unified {
                    [
                        fields.next() == Some(b"-0,0"),
                        fields.next() == Some(b"+0,0"),
                    ]
                } else {
                    [
                        row.starts_with(b"*** 0 "),
                        lines.any(|l| l.starts_with(b"--- 0 ")),
                    ]
                };
                for (i, head) in heads.iter().enumerate() {
                    absent[i] = empty[i] && head.as_ref().is_some_and(|h| epoch(h.1));
                    whole[i] = empty[i];
                }
            }
        }
        if opt.reverse {
            absent.swap(0, 1);
            whole.swap(0, 1);
            heads.swap(0, 1);
            if let Some(names) = &mut names {
                names.swap(0, 1);
            }
        }
        if bare && file_change.is_some() {
            let deleting = file_change == Some(!opt.reverse);
            absent = [!deleting, deleting];
        } else if offsets.first() == Some(&0) && file_change == Some(opt.reverse) {
            absent[0] = true;
        }
        let null = |head: &Option<(PathBuf, &[u8])>| {
            head.as_ref().is_some_and(|h| h.0 == Path::new("/dev/null"))
        };
        let mut dest_null = absent[1] || whole[1] && null(&heads[1]);
        let mut creating = absent[0] || whole[0] && null(&heads[0]);
        // Only an ed script has a command with nothing after its letter, or a pattern.
        let ed = has("ed")
            || offsets.first().is_some_and(|&at| {
                let line = delta[at..].split(|&c| c == b'\n').next();
                let line = line.unwrap_or_default().trim_ascii_end();
                let last = line.last().is_some_and(|c| b"acdi/".contains(c));
                line.first().is_some_and(u8::is_ascii_digit) && last
            });
        // What is left of the file is nothing, whatever name the patch gives that.
        let clears = !ed && (unified || context) && whole[1] && !offsets.is_empty();
        if !ed && !bare && offsets.is_empty() {
            cut_here()?;
            let mut below = delta.split_inclusive(|&c| c == b'\n').skip(2);
            let ends = number + 1 == count && below.all(|l| l.trim_ascii().is_empty());
            if !idle && ends && (unified || context) {
                return Err(invalid("unexpected end of file in patch"));
            }
            // What Subversion says of a file's properties has the names and no hunk. The
            // next patch has it as text above it.
            continue;
        }
        // A heading of Git's alone says nothing.
        if bare && git.known == first_row.min(chunk.len()) {
            continue;
        }
        idle = false;
        // The text since the last hunk, up to this one.
        let skip = offsets.first().map_or(0, |&at| {
            let rows = delta[..at].iter().filter(|&&c| c == b'\n').count();
            let mut rest = chunk[prefix..].split_inclusive(|&c| c == b'\n');
            rest.by_ref().take(rows).map(<[u8]>::len).sum::<usize>()
        });
        let start = begin + prefix + skip;
        let mut leading = &data[used.min(start)..start];
        // It is shown as it was sent.
        if plain.is_some() {
            let from = twin.place(used.min(start));
            leading = &sent[from..twin.place(start)];
        }
        let first_line = lines_read.number(begin + prefix);
        let malformed = |e: PatchError| match e.explain(delta, first_line) {
            Some(text) => invalid(String::from_utf8_lossy(&text)),
            None => invalid(GARBAGE),
        };
        let extent = bu_diff::extent(delta);
        // A malformed hunk ends the run below, once the file has been named. But the first
        // one of a context diff ends it here.
        if let (true, Err(e)) = (context && !ed, &extent) {
            let rows = |end: &usize| delta[..*end].split_inclusive(|&c| c == b'\n').count();
            let second = offsets.get(1).map(rows);
            if !matches!((e, second), (PatchError::Malformed(at, _), Some(row)) if *at >= row) {
                cut_here()?;
                return Err(malformed(*e));
            }
        }
        used = match extent {
            Ok(extent) if !ed && !bare => {
                let rows = delta[..extent].iter().filter(|&&c| c == b'\n').count();
                let rest = chunk[prefix..].split_inclusive(|&c| c == b'\n');
                begin + prefix + rest.take(rows).map(<[u8]>::len).sum::<usize>()
            }
            _ if bare => begin + git.known,
            _ => begin + chunk.len(),
        };
        if !ed && !bare {
            let start = &delta[offsets.first().copied().unwrap_or(0)..];
            if has("unified") && !start.starts_with(b"@@ ")
                || has("context") && !start.starts_with(b"***************")
                || has("normal") && !start.first().is_some_and(u8::is_ascii_digit)
            {
                return Err(invalid(GARBAGE));
            }
        }
        let kind = if ed {
            "an ed script"
        } else if bare || unified || delta[skip.min(delta.len())..].starts_with(b"@@") {
            "a unified diff"
        } else if context {
            "a new-style context diff"
        } else {
            "a normal diff"
        };
        s.detail(&[
            b"Hmm...  ",
            if number == 0 {
                b"Looks"
            } else {
                b"The next patch looks"
            },
            b" like ",
            kind.as_bytes(),
            b" to me...",
        ])?;
        let next = indents.partition_point(|(at, _)| *at < begin);
        let within = |&&(at, _): &&(usize, usize)| at < begin + chunk.len();
        if let Some((_, width)) = indents.get(next).filter(within) {
            let text = format!("(Patch is indented {width} space{}.)", plural(*width));
            s.progress(&[text.as_bytes()])?;
        }
        if returns {
            s.progress(&[b"(Stripping trailing CRs from patch; use --binary to disable.)"])?;
        }
        let follow = has("follow-symlinks");
        // Pass over a patch that has no file, and count its hunks.
        let ignore = |s: &Session| {
            if bare || ed {
                return Ok(());
            }
            let total = offsets.len();
            let empty = bu_diff::apply_partial(b"", delta, opt, false).map_err(malformed)?;
            for (n, range) in (1..).zip(empty.ranges) {
                s.detail(&[format!("Hunk #{n} ignored at {}.", range.start + 1).as_bytes()])?;
            }
            let text = format!("{total} out of {total} hunk{} ignored", plural(total));
            s.say(&[text.as_bytes()])
        };
        // The name that comes first when several would do.
        let rank = |f: &Path| {
            (
                f.components().count(),
                f.file_name().unwrap_or_default().len(),
                f.as_os_str().len(),
            )
        };
        let mut found = true;
        // The file to read, when the result has another name.
        let mut from = None;
        let mut moved = None;
        let mut target = if let (Some(moves), Some([old, new])) = (moves, &names) {
            let mut link = false;
            let mut take = |name: &Path| match later.relative(name, strip) {
                Ok(path) => Ok(Some(path)),
                Err(Unusable::Link(path)) => {
                    link = true;
                    s.say(&[
                        b"Invalid file name ",
                        &s.quoted(path),
                        b" -- skipping patch",
                    ])
                    .map(|()| None)
                }
                Err(Unusable::Dangerous(path)) => {
                    let reason = b"Ignoring potentially dangerous file name ";
                    s.say(&[reason, &s.quoted(path)]).map(|()| None)
                }
                Err(_) => Ok(None),
            };
            let new = take(new)?;
            let old = match &file {
                Some(f) => Some(f.clone()),
                None => take(old)?,
            };
            let again = |old: &PathBuf| {
                (!old.exists() || later.strays(old)) && later.touches(old)
                    || moves == Move::Rename && later.edits(old)
            };
            if new.as_ref().is_some_and(|new| later.makes(new)) || old.as_ref().is_some_and(again) {
                later.flush()?;
            }
            if let Some(new) = &new {
                later.vacate(new);
            }
            let there = |path: &PathBuf| {
                path.symlink_metadata().is_ok() && !made(later, path) && !later.frees(path)
            };
            match (old, new) {
                (Some(old), Some(new)) if there(&old) || there(&new) => {
                    if there(&old) && old != new {
                        from = Some(old.clone());
                    }
                    let how: &[u8] = match (&from, moves) {
                        (Some(_), Move::Rename) => b"renamed",
                        (Some(_), Move::Copy) => b"copied",
                        (None, Move::Rename) => b"already renamed",
                        (None, Move::Copy) => b"",
                    };
                    if !how.is_empty() {
                        moved = Some([b" (", how, b" from ", &s.quoted(&old), b")"].concat());
                    }
                    new
                }
                _ => {
                    let verb: &[u8] = match moves {
                        Move::Rename => b"rename",
                        Move::Copy => b"copy",
                    };
                    if !link {
                        s.say(&[b"Cannot ", verb, b" file without two valid file names"])?;
                    }
                    ignore(&s)?;
                    status = 1;
                    continue;
                }
            }
        } else if let Some(f) = &file {
            f.clone()
        } else {
            let mut candidates = vec![];
            let mut unusable = vec![];
            for (n, head) in heads.iter().enumerate() {
                let Some((name, _)) = head.as_ref().filter(|_| !(undone && n == 0)) else {
                    continue;
                };
                if name == Path::new("/dev/null") {
                    continue;
                }
                match later.relative(name, strip) {
                    Ok(path) => candidates.push(path),
                    Err(reason) => unusable.push(reason),
                }
            }
            if opt.reverse {
                // As the patch has them.
                candidates.reverse();
            }
            if posix && (unified || context) {
                let rows = leading.split(|&c| c == b'\n').rev();
                let index = rows.filter_map(|row| row.strip_prefix(b"Index: ")).next();
                let index = index.map(|name| Path::new(OsStr::from_bytes(name.trim_ascii_end())));
                candidates.extend(index.and_then(|name| later.relative(name, strip).ok()));
            }
            if candidates.iter().any(|path| later.touches(path)) {
                later.flush()?;
            }
            for path in &candidates {
                later.vacate(path);
            }
            // No name belongs to such a script, so without one, or a word above it, it is no patch.
            if ed && candidates.is_empty() && unusable.is_empty() && leading.is_empty() {
                return Err(garbage(&s));
            }
            if candidates.is_empty() {
                let named = heads.iter().flatten();
                refused_files.extend(named.filter_map(|h| later.relative(&h.0, strip).ok()));
                // Through a link, the patch could reach a file outside.
                let link = unusable.iter().find_map(|u| match u {
                    Unusable::Link(path) => Some(path),
                    _ => None,
                });
                if let Some(path) = link {
                    s.say(&[
                        b"Invalid file name ",
                        &s.quoted(path),
                        b" -- skipping patch",
                    ])?;
                    ignore(&s)?;
                    status = 1;
                    continue;
                }
                let dangerous = unusable.iter().filter_map(|u| match u {
                    Unusable::Dangerous(path) => Some(path),
                    _ => None,
                });
                if let Some(path) = dangerous.min_by_key(|path| rank(path)) {
                    let reason = b"Ignoring potentially dangerous file name ";
                    s.say(&[reason, &s.quoted(path)])?;
                }
            }
            let there = |f: &&PathBuf| {
                (f.exists() || !follow && f.is_symlink()) && !made(later, f) && !later.frees(f)
            };
            let mut old = candidates.iter().filter(there);
            // POSIX takes the first name that is there, and asks when there is none.
            let best = if posix { old.next() } else { old.min_by_key(|f| rank(f)) };
            // A patch that adds lines to nothing makes the file.
            let adds = (unified || context) && !ed && whole[0] && !candidates.is_empty();
            // Git's header can say what to do with a file and not tell its name.
            let named = !candidates.is_empty();
            let makes = creating || dest_null || adds || clears;
            found = best.is_some() || named && !posix && makes;
            creating |= adds && best.is_none();
            // A new file goes where the fewest directories have to be made for it.
            let unmade = |f: &Path| {
                let above = f.ancestors().skip(1);
                above.take_while(|dir| !dir.as_os_str().is_empty() && !dir.exists()).count()
            };
            let best = best.or_else(|| {
                if creating {
                    candidates.iter().min_by_key(|f| (unmade(f), rank(f)))
                } else {
                    candidates.last()
                }
            });
            best.cloned().unwrap_or_default()
        };
        if !found {
            // What follows the last newline counts as the line before it.
            let line = lines_read.number(start) - usize::from(!data[start..].contains(&b'\n'));
            let line = line.max(1);
            s.progress(&[
                b"can't find file to patch at input line ",
                line.to_string().as_bytes(),
            ])?;
            if !ed {
                s.progress(&[if strip.is_some() {
                    b"Perhaps you used the wrong -p or --strip option?".as_slice()
                } else {
                    b"Perhaps you should have used the -p or --strip option?"
                }])?;
            }
            s.leading(leading)?;
            let mut chosen = None;
            if has("batch") || has("force") {
                s.say(&[b"No file to patch.  Skipping patch."])?;
            } else {
                while chosen.is_none() {
                    let name = s.answer("File to patch: ")?;
                    let path = PathBuf::from(OsStr::from_bytes(&name));
                    let there = path.exists() && !made(later, &path) && !later.frees(&path);
                    if !name.is_empty() && there {
                        chosen = Some(path);
                        break;
                    }
                    if !name.is_empty() {
                        let reason = b": No such file or directory";
                        s.say(&[&s.quoted(&path), reason])?;
                    }
                    let answer = s.answer("Skip this patch? [y] ")?;
                    if !matches!(answer.first(), Some(b'n' | b'N')) {
                        s.progress(&[b"Skipping patch."])?;
                        break;
                    }
                }
            }
            match chosen {
                Some(path) => target = path,
                None => {
                    status = 1;
                    ignore(&s)?;
                    continue;
                }
            }
        } else if s.verbose {
            s.leading(leading)?;
        }
        let name = target.as_os_str().as_bytes();
        let shown = s.quoted(&target);
        if git.binary {
            s.say(&[b"File ", &shown, b": git binary diffs are not supported."])?;
            status = 1;
            continue;
        }
        let kind = if git.kinds.contains(&Some(Kind::Link)) {
            Kind::Link
        } else {
            Kind::File
        };
        if let [Some(new), Some(old)] = git.kinds {
            if old != new {
                let of = |kind| match kind {
                    Kind::File => b"0100000",
                    Kind::Link => b"0120000",
                };
                let (from, to) = if opt.reverse { (new, old) } else { (old, new) };
                let reason = b": can't change file type from ";
                s.say(&[b"File ", &shown, reason, of(from), b" to ", of(to), b"."])?;
                ignore(&s)?;
                refused_files.push(target);
                status = 1;
                continue;
            }
        }
        // Without this, making the file could fail after others have changed.
        if !later.has_room(&target) {
            s.say(&[b"Invalid file name ", &shown, b" -- skipping patch"])?;
            ignore(&s)?;
            status = 1;
            continue;
        }
        let input = from.as_ref().unwrap_or(&target);
        // What waits takes away the file that has the name now, or a directory above it.
        let free = later.frees(&target);
        let hidden = target.parent().is_some_and(|dir| later.frees(dir));
        let files = &mut later.keeper.as_mut().expect("made above").files;
        if !free {
            files.clear(&target)?;
            files.take(&target);
        }
        if from.is_some() {
            files.take(input);
        }
        let meta = if free && from.is_none() {
            Err(io::ErrorKind::NotFound.into())
        } else if follow {
            fs::metadata(input)
        } else {
            fs::symlink_metadata(input)
        };
        let mut skipped = false;
        let mut source = vec![];
        let mut exists = false;
        let mut lost = false;
        let right = |m: &fs::Metadata| match kind {
            Kind::File => m.is_file(),
            Kind::Link => m.is_symlink(),
        };
        if meta.as_ref().is_ok_and(|m| !right(m)) {
            skipped = s.unlike(input, kind)?;
        } else if from.is_some() && output.is_none() && !free && !replaceable(&target, follow, kind)
        {
            skipped = s.unlike(&target, kind)?;
        } else if kind == Kind::Link {
            exists = meta.is_ok();
            if exists {
                source = contents(input)?.0;
            } else {
                lost = !creating && !dest_null && !clears;
            }
        } else {
            match meta.and_then(|_| fs::read(input)) {
                Ok(bytes) => {
                    exists = true;
                    source = bytes;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    lost = !creating && !dest_null && !clears
                }
                Err(e) => {
                    skipped = output.is_none() && s.refuses(input, read_only)?;
                    if !skipped {
                        return Err(os_reason("open file", input.as_os_str(), &e));
                    }
                }
            }
        }
        // With -o the file is only read.
        if exists && output.is_none() && kind == Kind::File {
            skipped = s.refuses(input, read_only)?;
        }
        // A creation has an empty old range, which matches an existing
        // target too. Do not insert another copy there.
        let refused = skipped;
        if refused {
            refused_files.push(target.clone());
        }
        let occupied = creating && exists && (bare || !source.is_empty());
        let mut settled = skipped;
        let mut clash = false;
        let mut unsaved = false;
        let gone = !exists && !creating && (dest_null || clears);
        let emptied = exists && source.is_empty() && clears;
        if !skipped && !ed && (occupied || gone || emptied) {
            let (action, state) = if exists && source.is_empty() {
                ("empty out", "is already empty")
            } else if occupied {
                ("create", "already exists")
            } else {
                dest_null = true;
                ("delete", "does not exist")
            };
            let turned = if opt.reverse { ", when reversed," } else { "" };
            let lead = [
                format!("The next patch{turned} would {action} the file ").as_bytes(),
                &shown,
                format!(",\nwhich {state}!  ").as_bytes(),
            ]
            .concat();
            let choice = if has("force") && !has("forward") {
                s.progress(&[&lead, b"Applying it anyway."])?;
                Direction::Keep
            } else {
                s.direction(&lead, opt.reverse)?
            };
            settled = true;
            match choice {
                Direction::Skip => (skipped, unsaved) = (true, true),
                Direction::Keep => clash = true,
                Direction::Turn => {
                    opt.reverse = !opt.reverse;
                    heads.swap(0, 1);
                    (creating, dest_null) = (dest_null, creating);
                }
            }
        }
        if !skipped {
            s.version(leading, &source)?;
        }
        if (!ed || bare) && !skipped {
            let verb: &[u8] = if dry { b"checking" } else { b"patching" };
            let what: &[u8] = match kind {
                Kind::File => b" file ",
                Kind::Link => b" symbolic link ",
            };
            if let Some(o) = output {
                let how = moved.unwrap_or_else(|| [b" (read from ", name, b")"].concat());
                s.progress(&[verb, what, &s.quoted(o), &how])?;
            } else {
                s.progress(&[verb, what, &shown, &moved.unwrap_or_default()])?;
            }
        }
        cut_here()?;
        // The branch for ordinary hunks counts and saves the ones it refuses.
        if skipped && (ed || bare) {
            status = 1;
            continue;
        }
        let mut mismatch = false;
        let mut failed = false;
        // Whether the file took any of the patch.
        let mut taken = true;
        let bytes = if bare {
            source.clone()
        } else if ed {
            if lost {
                return Err(os_reason(
                    "open file",
                    target.as_os_str(),
                    &io::ErrorKind::NotFound.into(),
                ));
            }
            if opt.reverse {
                return Err(invalid("cannot reverse an ed script"));
            }
            bu_diff::apply_ed(&source, delta).map_err(malformed)?
        } else if has("merge") && !skipped && !clash {
            let merged =
                bu_diff::merge(&source, delta, opt.reverse, has("ignore-whitespace"), diff3)
                    .map_err(malformed)?;
            mismatch = merged.moved;
            let conflict = |o: &Outcome| matches!(o, Outcome::Conflict(..));
            taken = merged
                .hunks
                .iter()
                .any(|outcomes| outcomes.is_empty() || !outcomes.iter().all(conflict));
            for (n, outcomes) in (1..).zip(&merged.hunks) {
                let mut report = format!("Hunk #{n}");
                let mut last = "";
                for outcome in outcomes {
                    let (verb, lines) = match outcome {
                        Outcome::AlreadyApplied(at) => ("already applied", at.to_string()),
                        Outcome::Merged(at) => ("merged", at.to_string()),
                        Outcome::Conflict(from, to) => {
                            status = 1;
                            ("NOT MERGED", format!("{from}-{to}"))
                        }
                    };
                    match last {
                        "" => report.push_str(&format!(" {verb} at {lines}")),
                        same if same == verb => report.push_str(&format!(",{lines}")),
                        _ => report.push_str(&format!(", {verb} at {lines}")),
                    }
                    last = verb;
                }
                if !outcomes.is_empty() {
                    mismatch = true;
                    s.say(&[report.as_bytes(), b"."])?;
                }
            }
            merged.bytes
        } else {
            let define = raw("ifdef").map(OsStrExt::as_bytes);
            let apply = |opts| {
                apply_defined(&source, delta, opts, has("ignore-whitespace"), define)
                    .map_err(malformed)
            };
            let mut result = apply(opt)?;
            let every: Vec<_> = (1..=result.ranges.len()).collect();
            // Both directions are tried with the least fuzz first, so a hunk that needs less
            // of it in reverse was applied before.
            let need = |found: &bu_diff::Partial| match found.rejected.first() {
                Some(1) => usize::MAX,
                _ => found.applied.hunks.first().map_or(0, |hunk| hunk.fuzz),
            };
            if !settled && need(&result) > 0 && !has("force") {
                let reverse = PatchOptions {
                    reverse: !opt.reverse,
                    ..opt
                };
                let other = apply(reverse)?;
                if need(&other) < need(&result) {
                    let lead: &[u8] = if opt.reverse {
                        b"Unreversed patch detected!  "
                    } else {
                        b"Reversed (or previously applied) patch detected!  "
                    };
                    match s.direction(lead, opt.reverse)? {
                        Direction::Skip => skipped = true,
                        Direction::Keep => {}
                        Direction::Turn => {
                            result = other;
                            opt = reverse;
                            heads.swap(0, 1);
                            (creating, dest_null) = (dest_null, creating);
                            mismatch = true;
                            // The deletion of a file is its creation now, and there is one.
                            clash = creating && !source.is_empty();
                        }
                    }
                }
            }
            if skipped || clash {
                result.rejected = every;
                result.applied.bytes = source.clone();
                result.shifts.fill(0);
                result.endings.clear();
            }
            let total = result.ranges.len();
            taken = result.rejected.len() < total;
            let mut placements = result.applied.hunks.iter();
            for (i, range) in result.ranges.iter().enumerate() {
                let n = i + 1;
                let shift = result.shifts[i];
                let line = |at: usize| at.saturating_add_signed(shift) + 1;
                if result.rejected.binary_search(&n).is_ok() {
                    failed = true;
                    let at = line(range.start);
                    if skipped {
                        s.detail(&[format!("Hunk #{n} ignored at {at}.").as_bytes()])?;
                    } else {
                        let why = if result.endings.contains(&n) {
                            " (different line endings)"
                        } else {
                            ""
                        };
                        s.progress(&[format!("Hunk #{n} FAILED at {at}{why}.").as_bytes()])?;
                    }
                    continue;
                }
                let placement = placements.next().ok_or_else(|| invalid(GARBAGE))?;
                // Where the hunk says that it goes, also if the file ends before that.
                let start = range.start.saturating_add_signed(placement.offset);
                let mut info = format!("Hunk #{n} succeeded at {}", line(start));
                if placement.fuzz > 0 {
                    info.push_str(&format!(" with fuzz {}", placement.fuzz))
                }
                if placement.offset != 0 {
                    let count = placement.offset.unsigned_abs();
                    info.push_str(&format!(
                        " (offset {} line{})",
                        placement.offset,
                        if placement.offset < 0 {
                            "s"
                        } else {
                            plural(count)
                        }
                    ))
                }
                info.push('.');
                if placement.fuzz > 0 || placement.offset != 0 {
                    mismatch = true;
                    s.progress(&[info.as_bytes()])?;
                } else {
                    s.detail(&[info.as_bytes()])?;
                }
            }
            if failed {
                status = 1;
                if lost && !skipped && !dry && output.is_none() && backs_up {
                    s.say(&[b"Cannot stat file ", &shown, b", skipping backup"])?;
                }
                if dest_null && removes && !source.is_empty() && !skipped {
                    s.progress(&[
                        b"Not deleting file ",
                        &shown,
                        b" as content differs from patch",
                    ])?;
                }
                let path = raw("reject-file").map(PathBuf::from).unwrap_or_else(|| {
                    let mut path = OsString::from(output.unwrap_or(target.as_os_str()));
                    path.push(".rej");
                    path.into()
                });
                let text = format!(
                    "{} out of {total} hunk{} {}",
                    result.rejected.len(),
                    plural(total),
                    if skipped { "ignored" } else { "FAILED" }
                );
                if !dry && !unsaved && path != Path::new("-") {
                    let say = |path: &Path| {
                        let what = b" -- saving rejects to file ";
                        s.say(&[text.as_bytes(), what, &s.quoted(path)])
                    };
                    let plain = delta[offsets[0]].is_ascii_digit();
                    let style = match format {
                        Some(Style::Unified) => Style::Unified,
                        _ if plain => Style::Plain,
                        Some(style) => style,
                        None if context => Style::Context,
                        None => Style::Unified,
                    };
                    let marks = if style == Style::Unified {
                        [b"--- ", b"+++ "]
                    } else {
                        [b"*** ", b"--- "]
                    };
                    let mut content = vec![];
                    let stated = leading.split_inclusive(|&c| c == b'\n');
                    let mut stated = stated.filter(|row| row.starts_with(b"Index: "));
                    if index.is_some() {
                        content.extend([b"Index: ", name, b"\n"].concat());
                    } else if let Some(row) = stated.next_back().filter(|_| file.is_some()) {
                        content.extend(row);
                    }
                    for (mark, head) in marks.into_iter().zip(&heads) {
                        content.extend(mark);
                        match head {
                            Some((path, rest))
                                if index.is_none() && path != Path::new("/dev/null") =>
                            {
                                let kept = later.relative(path, strip);
                                let path = kept.as_ref().unwrap_or(path);
                                content.extend(path.as_os_str().as_bytes());
                                content.extend(*rest);
                            }
                            _ => content.extend(b"/dev/null"),
                        }
                        content.push(b'\n');
                    }
                    let rows = bu_diff::rewrite(
                        delta,
                        &result.rejected,
                        &result.shifts,
                        opt.reverse,
                        style,
                    );
                    content.extend(rows.map_err(|_| invalid(GARBAGE))?);
                    let chosen = has("reject-file");
                    if chosen || hidden {
                        say(&path)?;
                    }
                    if hidden && !chosen {
                        later.reject(path, &target, content);
                    } else {
                        let files = &mut later.keeper.as_mut().expect("made above").files;
                        let place = files.hold(path.clone(), chosen, &target).map_err(|e| {
                            if e.raw_os_error().is_none() {
                                return e;
                            }
                            created(path.as_os_str())(e)
                        })?;
                        let (path, rejects) = files.reject(place);
                        if !chosen {
                            say(path)?;
                        }
                        rejects.extend(content);
                    }
                } else {
                    s.say(&[text.as_bytes()])?;
                }
            }
            result.applied.bytes
        };
        // With -D the old lines stay, so the file stays too, and the deletion has failed.
        // The ifdef-delete capture shows the reference doing the same.
        if dest_null && removes && !bytes.is_empty() && !failed {
            s.progress(&[
                b"Not deleting file ",
                &shown,
                b" as content differs from patch",
            ])?;
            status = 1;
        }
        let link = kind == Kind::Link;
        // No link leads to nothing.
        let goes = link || has("remove-empty-files") || dest_null && removes;
        let vanishes = bytes.is_empty() && goes && !failed;
        if output.is_some() {
            // A file that is not there gives no text, unless the patch makes it.
            if !refused && (exists || creating || !bytes.is_empty()) {
                combined.get_or_insert_default().extend(bytes);
            }
            continue;
        }
        if skipped {
            continue;
        }
        let imperfect = has("backup") || (mismatch || failed) && backs_up;
        // Whether the new name can have another file.
        let mut over = None;
        let was = exists.then_some(kind);
        let keeper = later.keeper.as_mut().expect("made above");
        if let Some(old) = &from {
            let apart = !bu_copy::same_entry(old, &target)?;
            let there = if target.is_symlink() && !follow {
                Some(Kind::Link)
            } else {
                target.is_file().then_some(Kind::File)
            };
            let there = there.filter(|_| apart && !hidden);
            // The file that is there gives way. The reference loses it, unless the whole patch
            // has another place for it.
            over = there.filter(|_| backs_up);
            if imperfect && moves == Some(Move::Rename) {
                keeper.keep(old, &source, was, false)?;
            }
            if imperfect && apart {
                let before = there.map(|kind| text_of(&target, kind)).transpose()?;
                let kept = keeper.keep(&target, &before.unwrap_or_default(), there, false)?;
                over = over.filter(|_| !kept);
            }
        } else if (exists || creating && !failed) && imperfect {
            keeper.keep(&target, &source, was, false)?;
        }
        if dry {
            // The parts that follow find what this one would do.
            let edits = from.is_none();
            let renews = !edits || !exists && !failed;
            let old = from.filter(|_| moves == Some(Move::Rename));
            let mut push = |target, what, old| {
                let over = None;
                let change = Change {
                    target,
                    what,
                    old,
                    over,
                };
                later.push(change, edits);
            };
            if vanishes {
                for name in [Some(target), old].into_iter().flatten() {
                    push(name, What::Remove, None);
                }
            } else if renews {
                let look = Look {
                    link,
                    ..Look::default()
                };
                let bytes = vec![];
                push(target, What::Write { bytes, look }, old);
            }
            continue;
        }
        // The mode comes with the direction that was applied, which may not be the one
        // asked for. One hunk is enough for it, but unlike the reference, a file that
        // took none keeps its mode, so a refused patch cannot open a private file.
        let mode =
            modes[usize::from(opt.reverse)].filter(|_| taken && !dest_null && (exists || !failed));
        let edits = from.is_none();
        if vanishes {
            // A file that would be empty under a new name goes, with the one it would replace.
            if let Some(kind) = over {
                let before = text_of(&target, kind)?;
                let keeper = later.keeper.as_mut().expect("made above");
                keeper.keep(&target, &before, over, true)?;
            }
            let old = from.filter(|_| moves == Some(Move::Rename));
            for target in [Some(target).filter(|_| !free), old].into_iter().flatten() {
                if fs::symlink_metadata(&target).is_ok() {
                    let change = Change {
                        target,
                        what: What::Remove,
                        old: None,
                        over: None,
                    };
                    later.push(change, edits);
                }
            }
        } else if from.is_some()
            || bytes != source
            || !exists && !failed
            || mode.is_some() && target.is_symlink()
        {
            let mut time = None;
            if let Some(zone) = &zone {
                let stamp = |n: usize| {
                    let head: Option<&(PathBuf, &[u8])> = heads[n].as_ref();
                    head.and_then(|h| Some((h.1, instant(h.1, zone)?)))
                };
                let held = meta_time(input, link).filter(|_| exists || !free);
                let differs = stamp(0).zip(held).is_some_and(|((text, old), held)| {
                    // Only some headers carry fractions of a second.
                    let exact = text.contains(&b'.');
                    (old.seconds(), if exact { old.nanoseconds() } else { 0 })
                        != (held.0, if exact { held.1 } else { 0 })
                });
                time = stamp(1).map(|t| t.1);
                let why = if differs {
                    "time"
                } else if mismatch || failed {
                    "contents"
                } else {
                    ""
                };
                if time.is_some() && !why.is_empty() && !has("force") {
                    let tail = format!(" ({why} mismatch)");
                    s.say(&[b"Not setting time of file ", &shown, tail.as_bytes()])?;
                    time = None;
                }
            }
            let time = time.and_then(|t| {
                let whole = Duration::from_secs(t.seconds().unsigned_abs());
                let base = if t.seconds() < 0 {
                    SystemTime::UNIX_EPOCH.checked_sub(whole)
                } else {
                    SystemTime::UNIX_EPOCH.checked_add(whole)
                };
                base?.checked_add(Duration::from_nanos(t.nanoseconds().into()))
            });
            // A file that is there gives its owner and its mode.
            let like = if link {
                None
            } else if exists {
                Some(fs::metadata(input)?)
            } else {
                let there = fs::metadata(&target).ok().filter(|_| !free);
                there.filter(fs::Metadata::is_file)
            };
            let look = Look {
                like,
                // The time of a link stays that of its making.
                time: time.filter(|_| !link),
                read: None,
                mode,
                link,
            };
            let change = Change {
                target,
                what: What::Write { bytes, look },
                old: from.filter(|_| moves == Some(Move::Rename)),
                over,
            };
            later.push(change, edits);
        } else if let Some(bits) = mode {
            let change = Change {
                target,
                what: What::Mode(bits),
                old: None,
                over: None,
            };
            later.push(change, edits);
        }
        if !waits {
            later.flush()?;
        }
    }
    if idle {
        return Err(garbage(&s));
    }
    later.flush()?;
    later.tidy();
    if used < data.len() {
        s.detail(&[b"Hmm...  Ignoring the trailing garbage."])?;
    }
    s.detail(&[b"done"])?;
    // What goes to standard output changes no file.
    if let (Some("-"), Some(text)) = (output.and_then(OsStr::to_str), &combined) {
        bu_diag::stdout(|out| out.write_all(text))
            .map_err(|e| bu_diag::write_reason(&e).map_or(e, write_failed))?;
    }
    if !dry {
        for line in &later.removed {
            s.detail(&[line])?;
        }
        match output.filter(|o| *o != "-") {
            Some(name) => {
                let path = Path::new(name);
                let regular = fs::metadata(path).is_ok_and(|m| m.is_file());
                // Nothing replaces a file whose own patch was refused, and an older
                // output stays when there is no text for a new one.
                if regular && refused_files.iter().any(|f| same_file(f, path)) {
                    if combined.is_some() {
                        let why = b", whose own patch was refused";
                        s.say(&[b"Not writing file ", &s.quoted(name), why])?;
                    }
                } else if !regular || combined.is_some() {
                    let place = path.canonicalize().unwrap_or(path.to_owned());
                    let keeper = later.keeper.as_mut().expect("made above");
                    keeper.files.clear(&place)?;
                    match write_output(path, &combined.unwrap_or_default(), true) {
                        // The run has failed already, and the reason has been given.
                        Err(e) if status != 0 && is_unread(&e) => {}
                        written => written.map_err(created(name))?,
                    }
                } else if status == 0 {
                    // Every other reason has been given.
                    let why = b", as no file was read for it";
                    s.say(&[b"Not writing file ", &s.quoted(name), why])?;
                    status = 1;
                }
            }
            None => {}
        }
        let files = &mut later.keeper.as_mut().expect("made above").files;
        files.write_rejects(|said, path| {
            let why = b", which the patch makes, are in ";
            s.say(&[b"The rejects for ", &s.quoted(said), why, &s.quoted(path)])
        })?;
    }
    Ok(status)
}
/// The parts where the diff of another commit starts, when no text says so, as in the output
/// of `git show --format=` for several. Git sorts the parts of each diff by name. A diff can
/// neither copy nor rename a file that it makes, nor rename one that it changes under its own
/// name. So when a part does, one starts between the two: where the names go back.
fn starts(gits: &[Option<Git>]) -> HashSet<usize> {
    let names = |at: usize| gits[at].as_ref()?.names.as_ref();
    let mut back = vec![usize::MAX; gits.len() + 1];
    for at in (1..gits.len()).rev() {
        let falls = matches!((names(at - 1), names(at)), (Some([_, before]), Some([_, now]))
            if now.as_os_str() < before.as_os_str());
        back[at] = if falls { at } else { back[at + 1] };
    }
    let (mut new, mut changed) = (HashMap::new(), HashMap::new());
    let mut found = HashSet::new();
    for (at, git) in gits.iter().enumerate() {
        let (Some(git), Some([old, _])) = (git, names(at)) else {
            continue;
        };
        let source = match git.moves {
            Some(Move::Rename) => new.get(old).max(changed.get(old)),
            Some(Move::Copy) => new.get(old),
            None => {
                match git.change {
                    Some(false) => new.insert(old, at),
                    Some(true) => None,
                    None => changed.insert(old, at),
                };
                None
            }
        };
        found.extend(source.map(|from| back[from + 1]).filter(|start| *start <= at));
    }
    found
}

/// Whether this run made the file for a backup or for rejects.
fn made(later: &Later, path: &Path) -> bool {
    let keeper = later.keeper.as_ref();
    keeper.is_some_and(|keeper| keeper.files.made(path))
}
/// Whether a file that is renamed or copied can take the name: it is free, or it has a
/// regular file, or a link if the new one is a link.
fn replaceable(target: &Path, follow: bool, kind: Kind) -> bool {
    let meta = if follow {
        fs::metadata(target)
    } else {
        fs::symlink_metadata(target)
    };
    meta.map_or(true, |m| {
        m.is_file() || kind == Kind::Link && m.is_symlink()
    })
}
/// When the file last changed, in seconds and nanoseconds.
fn meta_time(path: &Path, link: bool) -> Option<(i64, u32)> {
    use std::os::unix::fs::MetadataExt;
    let meta = if link {
        fs::symlink_metadata(path)
    } else {
        fs::metadata(path)
    };
    let meta = meta.ok()?;
    Some((meta.mtime(), u32::try_from(meta.mtime_nsec()).ok()?))
}
