//! unzip(1). The words and the exit statuses are those of the reference, from
//! captures. It works on one archive after another and goes on past a damaged
//! member, but looks at all of an archive's members before it uses the first.
use super::*;
use std::os::unix::fs::MetadataExt;

mod extraction;
mod fields;
mod info;
mod listing;
mod members;
mod options;
mod pager;
mod survey;

use ahead::Ahead;
use extraction::Extraction;
use options::{Existing, Mode, Options, Text};
use survey::{Found, Survey, NO_END};
use tools::volumes::{volume, Source};

/// Standard output, messages, and the status that they lead to.
struct Talk {
    out: pager::Output,
    /// The messages go to standard output too.
    together: bool,
    status: u8,
}

impl Talk {
    fn say(&mut self, parts: &[&[u8]]) -> Result<()> {
        parts.iter().try_for_each(|p| self.out.write_all(p))
    }
    fn warn(&mut self, parts: &[&[u8]]) -> Result<()> {
        if self.together {
            return self.say(parts);
        }
        self.out.flush()?;
        bu_sys::messages().write_all(&parts.concat())
    }
    /// Give a note, and keep the highest status.
    fn note(&mut self, note: &Note) -> Result<()> {
        self.status = self.status.max(note.1);
        self.warn(&[&note.0])
    }
    /// Is a terminal at the other end of a message?
    fn terminal(&self) -> bool {
        if self.together {
            io::stdout().is_terminal()
        } else {
            io::stderr().is_terminal()
        }
    }
    fn shown(&self, name: &[u8]) -> Vec<u8> {
        shown(name, self.terminal())
    }
}

/// What became of the archives, for the last lines.
#[derive(Default)]
struct Archives {
    good: usize,
    warned: usize,
    failed: usize,
    none: usize,
}

/// To open a named pipe would wait for a writer, and it has no positions.
fn is_file(name: &[u8]) -> bool {
    std::fs::metadata(path(name)).is_ok_and(|m| m.is_file())
}

#[test]
fn a_named_pipe_is_no_archive() {
    let pipe = std::env::temp_dir().join(format!("unzip-pipe-{}.zip", std::process::id()));
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let found = is_file(pipe.as_os_str().as_encoded_bytes());
    std::fs::remove_file(pipe).unwrap();
    assert!(!found);
}

/// The archives that a pattern names, in order. A star matches no dot in front.
fn matching(pattern: &[u8]) -> Vec<Vec<u8>> {
    if !pattern.iter().any(|b| b"*?[".contains(b)) {
        return Vec::new();
    }
    let start = pattern.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
    let (dir, leaf) = pattern.split_at(start);
    let entries = std::fs::read_dir(path(if dir.is_empty() { b"." } else { dir }));
    let mut names: Vec<_> = entries
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.file_name().into_vec()))
        .filter(|n| leaf.starts_with(b".") || !n.starts_with(b"."))
        .filter(|n| bu_walk::matches_bytes(leaf, n, false))
        .map(|n| [dir, &n].concat())
        .filter(|n| is_file(n))
        .collect();
    names.sort_unstable();
    names
}

/// The name, or it with .zip or .ZIP behind it.
fn spellings(name: &[u8]) -> [Vec<u8>; 3] {
    [&b""[..], b".zip", b".ZIP"].map(|end| [name, end].concat())
}

/// Do two names mean one file? They do where case does not count.
fn same_file(a: &[u8], b: &[u8]) -> bool {
    let [a, b] = [a, b].map(|n| std::fs::metadata(path(n)).ok().map(|m| (m.dev(), m.ino())));
    a.is_some() && a == b
}

fn run(o: &mut Options, work: &mut Work) -> Result<u8> {
    let out: Box<dyn Write> = match o.mode {
        // Members that are cut short are no success, unlike messages that nobody reads.
        Mode::Pipe | Mode::Show => Box::new(bu_sys::DataOutput),
        _ => Box::new(bu_sys::Stdout),
    };
    let mut talk = Talk {
        out: pager::Output::new(o.pages, out),
        together: o.mode == Mode::Test || o.info.totals,
        status: 0,
    };
    let result = archives(o, &mut talk, work);
    // What was found before the failure still counts for the reader.
    talk.out.flush().and(result)
}

fn archives(o: &mut Options, talk: &mut Talk, work: &mut Work) -> Result<u8> {
    let given = o.archive.clone();
    if given == b"-" {
        // Standard input has no positions, so it has to be kept.
        const SPOOL: u64 = 256 << 20;
        let mut data = Vec::new();
        io::stdin().lock().take(SPOOL + 1).read_to_end(&mut data)?;
        if data.len() as u64 > SPOOL {
            return Err(bad("the archive on standard input is over 256 MiB"));
        }
        work.charge(data.len() as u64)?;
        let status = archive(o, talk, &mut io::Cursor::new(data), vec![0], &given, work)?;
        return Ok(status.unwrap_or(9));
    }
    let names = spellings(&given);
    let mut exact: Vec<_> = names.iter().filter(|n| is_file(n)).collect();
    exact.dedup_by(|b, a| same_file(a, b));
    let several = if exact.is_empty() { matching(&given) } else { Vec::new() };
    let program: &[u8] = if o.mode == Mode::Info { b"zipinfo" } else { b"unzip" };
    let mut opened = false;
    // The first of these that is an archive is the one.
    for name in exact {
        let file = match open(o, talk, name)? {
            Ok(file) => file,
            Err(err) => {
                let name = talk.shown(name);
                let reason = bu_diag::file_error(&err);
                let start = b"error:  cannot open zipfile [ ";
                talk.warn(&[start, &name, b" ]\n        ", reason.as_bytes(), b"\n"])?;
                continue;
            }
        };
        opened = true;
        let starts = file.starts();
        if let Some(status) = archive(o, talk, &mut Ahead::new(file), starts, name, work)? {
            return Ok(status);
        }
    }
    if several.is_empty() {
        let [name, lower, upper] = names.map(|n| talk.shown(&n));
        if !opened && o.mode == Mode::Pipe {
            // -p says nothing of its own here, as in the original.
        } else if !opened {
            let [comma, or]: [&[u8]; 2] = [b", ", b" or "];
            let start = b":  cannot find or open ";
            talk.warn(&[program, start, &name, comma, &lower, or, &upper, b".\n"])?;
            if given.iter().any(|b| b"*?[".contains(b)) {
                talk.warn(&[gap(o), b"No zipfiles found.\n"])?;
            }
        } else if o.mode != Mode::Pipe {
            no_directory(talk, program, [&name, &lower, &upper])?;
        }
        return Ok(9);
    }
    let one = several.len() == 1;
    let mut count = Archives::default();
    let mut worst = 0;
    let mut apart = false;
    for name in &several {
        if apart && o.quiet == 0 && !matches!(o.mode, Mode::Pipe | Mode::Stamp) {
            talk.say(&[b"\n"])?;
        }
        let status = match open(o, talk, name)? {
            Ok(file) => {
                let starts = file.starts();
                archive(o, talk, &mut Ahead::new(file), starts, name, work)?
            }
            Err(err) => {
                let text = bu_diag::file_error(&err);
                let name = talk.shown(name);
                talk.warn(&[b"error:  cannot open zipfile [ ", &name, b" ]\n        "])?;
                talk.warn(&[text.as_bytes(), b"\n"])?;
                None
            }
        };
        apart = status.is_some();
        match status {
            None => count.none += 1,
            Some(0) => count.good += 1,
            Some(1) => count.warned += 1,
            Some(_) => count.failed += 1,
        }
        worst = worst.max(status.unwrap_or(9));
    }
    if o.mode == Mode::Pipe {
        return Ok(worst);
    }
    let silent = o.mode == Mode::Stamp && o.quiet > 1;
    if !one && !silent {
        talk.warn(&[gap(o)])?;
        summary(talk, &count)?;
    }
    if count.none == several.len() {
        if one {
            let [name, lower, _] = names.map(|n| talk.shown(&n));
            let last = [&talk.shown(&several[0]), &b".ZIP"[..]].concat();
            no_directory(talk, program, [&name, &lower, &last])?;
            if !silent {
                talk.warn(&[gap(o)])?;
            }
        }
        if !silent {
            talk.warn(&[b"No zipfiles found.\n"])?;
        }
    }
    Ok(worst)
}

/// The empty line before the last ones.
fn gap(o: &Options) -> &'static [u8] {
    match o.mode {
        Mode::Test if o.quiet > 1 => b"",
        Mode::Stamp if o.quiet > 0 => b"",
        _ => b"\n",
    }
}

fn no_directory(talk: &mut Talk, program: &[u8], [name, lower, upper]: [&[u8]; 3]) -> Result<()> {
    let start = b":  cannot find zipfile directory in one of ";
    let middle = b", and cannot find ";
    let next = [b" or\n   ", &b" ".repeat(program.len())[..]].concat();
    talk.warn(&[program, start, name, &next, lower, middle, upper, b", period.\n"])
}

fn summary(talk: &mut Talk, count: &Archives) -> Result<()> {
    let lines = [
        (count.good, "archive was", "archives were", "successfully processed"),
        (count.warned, "archive", "archives", "had warnings but no fatal errors"),
        (count.failed, "archive", "archives", "had fatal errors"),
        (count.none, "file", "files", "had no zipfile directory"),
    ];
    for (n, one, many, what) in lines.into_iter().filter(|line| line.0 != 0) {
        let noun = if n == 1 { one } else { many };
        talk.warn(&[format!("{n} {noun} {what}.\n").as_bytes()])?;
    }
    Ok(())
}

/// Open an archive, with the other volumes if it is split. zipinfo looks at the
/// last one only.
fn open(o: &Options, talk: &mut Talk, name: &[u8]) -> Result<Result<Source>> {
    let name = path(name);
    let alone = || File::open(name).and_then(Source::new);
    if o.mode == Mode::Info {
        return Ok(alone());
    }
    let missing = match Source::open(name) {
        Err((missing, _)) if missing != name => missing,
        result => return Ok(result.map_err(|(_, err)| err)),
    };
    // Without the first one it is just the last volume of an archive.
    if missing != volume(name, 1) {
        let missing = talk.shown(missing.as_os_str().as_encoded_bytes());
        let end = b"\n          Only the last part of the archive can be used.\n";
        talk.warn(&[b"warning:  cannot open ", &missing, end])?;
    }
    Ok(alone())
}

/// Work on one archive. None: it is none. `starts` has the volumes in `r`.
fn archive(
    o: &mut Options,
    talk: &mut Talk,
    r: &mut (impl Read + Seek),
    starts: Vec<u64>,
    name: &[u8],
    work: &mut Work,
) -> Result<Option<u8>> {
    talk.status = 0;
    if o.mode == Mode::Info {
        return info::archive(o, talk, r, name, work);
    }
    let named = talk.shown(name);
    let titled = o.quiet == 0 && !matches!(o.mode, Mode::Pipe | Mode::Stamp);
    if titled {
        let name = shown(name, io::stdout().is_terminal());
        talk.say(&[b"Archive:  ", &name, b"\n"])?;
    }
    let Some(mut survey) = Survey::read(r, work, &named, starts, o)? else {
        if o.quiet > 0 || o.mode == Mode::Pipe {
            talk.warn(&[b"[", &named, b"]\n"])?;
        }
        talk.warn(&[NO_END])?;
        return Ok(None);
    };
    if (titled || o.mode == Mode::Comment) && !survey.comment.is_empty() {
        let text = remark(&survey.comment, io::stdout().is_terminal());
        let end: &[u8] = if text.ends_with(b"\n") { b"" } else { b"\n" };
        talk.say(&[&text, end])?;
    }
    if o.mode == Mode::Comment {
        return Ok(Some(0));
    }
    if survey.volumes.0 != 0 && survey.starts.len() < 2 {
        let text = b"]:  zipfile claims to be last disk of a multi-part archive;
  attempting to process anyway, assuming all parts have been concatenated
  together in order.  Expect \"errors\" and warnings...true multi-part support
  doesn't exist yet (coming soon).\n";
        talk.note(&Note([b"warning [", &named[..], text].concat(), 1))?;
    }
    let misnamed = survey.entries.iter().filter_map(|f| f.misnamed.as_ref());
    for note in survey.notes.iter().chain(misnamed).chain(&survey.broken) {
        talk.note(note)?;
    }
    if o.mode == Mode::Stamp && !survey.empty {
        return stamp(o, talk, &survey, name, &named).map(Some);
    }
    if survey.empty {
        return Ok(Some(talk.status));
    }
    let chosen = members::choose(o, &survey.entries);
    if matches!(o.mode, Mode::List | Mode::Verbose) {
        listing::list(o, talk, &survey, &chosen.places)?;
        if let Some(note) = &survey.unfinished {
            talk.note(note)?;
        }
        let nothing = chosen.places.is_empty() && talk.status <= 1;
        return Ok(Some(if nothing { 11 } else { talk.status }));
    }
    members::process(o, talk, &mut survey, &chosen, r, name, work).map(Some)
}

impl Member {
    /// The time to give the file.
    fn time(&self, zone: &Zone) -> Option<i64> {
        self.timestamp(zone).map(Timestamp::seconds)
    }
}

/// Give the archive the time of its newest member.
fn stamp(o: &Options, talk: &mut Talk, survey: &Survey, name: &[u8], named: &[u8]) -> Result<u8> {
    let zone = zone();
    let places = members::choose(o, &survey.entries).places;
    let members = places.iter().map(|&i| &survey.entries[i].entry);
    let times = members.filter(|e| e.kind != DIR).filter_map(|e| e.time(zone));
    let Some(time) = times.max() else {
        return Ok(11);
    };
    let time = std::time::UNIX_EPOCH
        .checked_add(std::time::Duration::from_secs(time.max(0) as u64))
        .ok_or_else(|| bad("the time of a member is out of range"))?;
    let times = std::fs::FileTimes::new().set_modified(time).set_accessed(time);
    let result = File::options()
        .append(true)
        .open(path(name))
        .and_then(|f| f.set_times(times));
    if let Err(err) = result {
        let note = extract::zip::trouble("cannot set the time of", name, &err);
        talk.note(&note)?;
        return Ok(talk.status);
    }
    if o.quiet == 0 {
        talk.say(&[b"Updated time stamp for ", named, b".\n"])?;
    }
    Ok(0)
}

/// unzip, or zipinfo if -Z comes first; `version` is the command's own.
pub fn run_with_args(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).map(OsString::into_vec).collect();
    if let Some(rest) = args.first().and_then(|a| a.strip_prefix(b"-Z")) {
        let first = (!rest.is_empty()).then(|| [b"-", rest].concat());
        let words = [b"zipinfo".to_vec()].into_iter().chain(first);
        let words = words.chain(args[1..].iter().cloned());
        return zipinfo(version, words.map(OsString::from_vec));
    }
    finish("unzip", Options::parse(version, args))
}

/// zipinfo, with its name in front of the arguments.
pub fn zipinfo(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args = argv.skip(1).map(OsString::into_vec).collect();
    finish("zipinfo", info::parse(version, args))
}

fn finish(program: &str, options: Result<Option<Options>>) -> ExitCode {
    let mut work = Work {
        limit: u64::MAX,
        steps: 0,
    };
    let result = options.and_then(|opts| opts.map_or(Ok(0), |mut o| run(&mut o, &mut work)));
    let status = match result {
        Ok(status) => status,
        Err(err) => match err.get_ref().and_then(|e| e.downcast_ref::<Exit>()) {
            Some(exit) => exit.0,
            None => {
                bu_sys::eprintln!("{program}: {}", bu_diag::file_error(&err));
                if is_full(&err) {
                    50
                } else {
                    bu_diag::TROUBLE
                }
            }
        },
    };
    status.into()
}

/// Run unzip on a damaged archive, and return the steps that it took.
#[cfg(test)]
pub fn steps(argv: impl Iterator<Item = OsString>, limit: u64) -> u64 {
    let args = argv.skip(1).map(OsString::into_vec).collect();
    let mut options = Options::parse("", args).unwrap().unwrap();
    let mut work = Work { limit, steps: 0 };
    assert_ne!(run(&mut options, &mut work).unwrap(), 0);
    work.steps
}
