#![forbid(unsafe_code)]
mod asked;
mod damaged;
mod progress;
mod usage;
use asked::{Asked, Source};
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Error, ErrorKind, Result, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::FileTypeExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
};
const HELP: &str = "Usage: e2fsck [-cDfFktvV] [-n|-p|-y] [-b BLOCK] [-B SIZE] [-C FD] [-E WORDS]
              [-j DEVICE] [-l|-L FILE] [-z FILE] DEVICE
Check ext2, ext3, or ext4 on a device or in an image. Without a repair mode, ask
before changes. LABEL=NAME and UUID=ID name a device as well.
  -b BLOCK Go by the copy of the superblock in this block
  -B SIZE  Look for a superblock with blocks of this size alone
  -c       List the blocks that badblocks finds, with -cc by writing as well
  -C FD    Write how far the check is to a descriptor, or for 0 show a bar
  -D       Make directories as short as they can be
  -E WORDS Take extended options, separated by commas
  -f       Inspect even a clean filesystem
  -F       Empty the cache of the device first, to read all from the disk
  -j DEVICE Find the journal on this device
  -k       With -c, keep the damaged blocks that are listed already
  -l FILE  Add the numbers in a file to the list of damaged blocks
  -L FILE  Have the list hold these alone
  -n       Read only and decline repairs
  -p       Apply safe repairs without questions
  -t       Show the time and the memory that it took, with -tt for each pass
  -y       Accept proposed repairs
  -v       Count the files by their types at the end
  -z FILE  Keep what is written over in a new file, for e2undo
  -V       Show the version of the original that this check follows
  --help   Show this guide
  --version Show the package version
";
const PASSES: [&str; 5] = [
    "inodes, blocks, and sizes",
    "directory structure",
    "directory connectivity",
    "reference counts",
    "group summary information",
];
const OPTIONS: &[Spec] = &[
    Spec::new("b", Some('b'), Arg::Required),
    Spec::new("B", Some('B'), Arg::Required),
    Spec::new("c", Some('c'), Arg::Flag),
    Spec::new("C", Some('C'), Arg::Required),
    Spec::new("D", Some('D'), Arg::Flag),
    Spec::new("E", Some('E'), Arg::Required),
    Spec::new("j", Some('j'), Arg::Required),
    Spec::new("k", Some('k'), Arg::Flag),
    Spec::new("l", Some('l'), Arg::Required),
    Spec::new("L", Some('L'), Arg::Required),
    Spec::new("t", Some('t'), Arg::Flag),
    Spec::new("f", Some('f'), Arg::Flag),
    Spec::new("F", Some('F'), Arg::Flag),
    Spec::new("n", Some('n'), Arg::Flag),
    Spec::new("p", Some('p'), Arg::Flag),
    Spec::new("y", Some('y'), Arg::Flag),
    Spec::new("a", Some('a'), Arg::Flag),
    Spec::new("v", Some('v'), Arg::Flag),
    Spec::new("V", Some('V'), Arg::Flag),
    Spec::new("z", Some('z'), Arg::Required),
    // It did something in the original once.
    Spec::new("r", Some('r'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args(env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(version: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("e2fsck");
    let diag = Diagnostics(name);
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 16),
    };
    if parsed.options.iter().any(|o| o.name == "version") {
        return diag.version(version, 0);
    }
    if parsed.options.iter().any(|o| o.name == "help") {
        return diag.help(&HELP.replacen("e2fsck", name, 1), 0);
    }
    if parsed.options.iter().any(|o| o.name == "V") {
        let text = "e2fsck 1.47.2 (1-Jan-2025)\n\tUsing EXT2FS Library version 1.47.2, 1-Jan-2025";
        return match writeln!(bu_sys::messages(), "{text}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => diag.error(e, 8),
        };
    }
    if parsed.operands.len() != 1 {
        return diag.usage("expected one image", 16);
    }
    let mut out = bu_sys::stdout();
    match run(&parsed, &mut out, &prog, name).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 8),
    }
}

use bu_ext2::{Busy, Damaged, Event, Halt, Mode, Problem, Request, Undo};
use progress::{Answer, Progress};
use std::io::IsTerminal;
use usage::Since;
/// What the original says of a superblock that cannot be used.
const NO_SUPERBLOCK: &str = "
The superblock could not be read or does not describe a valid ext2/ext3/ext4
filesystem.  If the device is valid and it really contains an ext2/ext3/ext4
filesystem (and not swap or ufs or something else), then the superblock
is corrupt, and you might try running e2fsck with an alternate superblock:
    e2fsck -b 8193 <device>
 or
    e2fsck -b 32768 <device>
";
/// The device that a word such as LABEL=home or UUID=... names, or the path that
/// it is.
fn located(word: &OsStr) -> Option<PathBuf> {
    match bu_probe::tags::split(word) {
        Some(("LABEL" | "UUID", _)) => bu_probe::tags::device(word),
        _ => Some(word.into()),
    }
}
fn run(p: &Parsed<'_>, out: &mut impl Write, prog: &OsStr, name: &str) -> Result<u8> {
    let asked = match Asked::read(p)? {
        Ok(asked) => asked,
        Err(status) => return Ok(status),
    };
    let mode = asked.mode;
    let mut progress = match Progress::new(asked.progress) {
        Ok(progress) => progress,
        Err(e) => {
            let mut err = bu_sys::messages().lock();
            let (fd, e) = (asked.progress.unwrap_or(0).abs(), bu_diag::file_error(&e));
            writeln!(err, "Error validating file descriptor {fd}: {e}")?;
            writeln!(
                err,
                "{name}: Invalid completion information file descriptor"
            )?;
            return Ok(8);
        }
    };
    let word = p.operands[0];
    let Some(path) = located(word) else {
        let mut err = bu_sys::messages().lock();
        write!(err, "{name}: Unable to resolve '")?;
        err.write_all(word.as_bytes())?;
        writeln!(err, "'")?;
        return Ok(8);
    };
    let path = path.as_os_str();
    // The version line comes before a file's failures only when it is in use.
    let used = bu_probe::in_use(Path::new(path)).ok().flatten();
    let banner = || -> Result<()> {
        if mode != Mode::Preen {
            writeln!(bu_sys::messages(), "e2fsck 1.47.2 (1-Jan-2025)")?
        }
        Ok(())
    };
    if let Some(how) = used {
        let how = match how {
            bu_probe::Use::Mounted => "is mounted",
            bu_probe::Use::Busy => "is in use",
        };
        banner()?;
        if mode == Mode::Read {
            out.write_all(b"Warning!  ")?;
        }
        out.write_all(path.as_bytes())?;
        writeln!(out, " {how}.")?;
        out.flush()?;
        if mode != Mode::Read {
            writeln!(bu_sys::messages(), "e2fsck: Cannot continue, aborting.\n\n")?;
            return Ok(8);
        }
    }
    if used.is_none() {
        banner()?
    }
    if mode == Mode::Ask && !io::stdin().is_terminal() {
        return Err(Error::other("need terminal for interactive repairs"));
    }
    let unopened = |reason: &str| -> Result<u8> {
        let mut err = bu_sys::messages().lock();
        write!(err, "{name}: {reason} while trying to open ")?;
        err.write_all(path.as_bytes())?;
        writeln!(err)?;
        Ok(8)
    };
    let opened = bu_probe::image(Path::new(path), mode != Mode::Read);
    if let (true, Ok(f)) = (p.options.iter().any(|o| o.name == "F"), &opened) {
        // An image in a file has no cache of its own.
        let flushed = f.sync_all().and_then(|()| {
            if f.metadata()?.file_type().is_block_device() {
                bu_sys::disk::Block::Flush.apply(f.as_fd())?;
            }
            Ok(())
        });
        if let Err(e) = flushed {
            let reason = bu_diag::file_error(&e);
            let path = path.to_string_lossy();
            writeln!(
                bu_sys::messages(),
                "{name}: {reason} while trying to flush {path}"
            )?;
            return Ok(8);
        }
    }
    let mut f = match opened.and_then(|f| {
        if mode == Mode::Read {
            Ok(f)
        } else {
            bu_ext2::writable(f)
        }
    }) {
        Ok(f) => f,
        Err(e) => {
            match e.kind() {
                ErrorKind::NotFound => writeln!(out, "Possibly non-existent device?")?,
                ErrorKind::PermissionDenied => {
                    let how = if mode == Mode::Read { "r/o" } else { "r/w" };
                    writeln!(
                        out,
                        "You must have {how} access to the filesystem or be root"
                    )?
                }
                _ => {}
            }
            out.flush()?;
            return unopened(&bu_diag::file_error(&e));
        }
    };
    let mut log = match &asked.log {
        Some(log) => Some(Undo::begin("e2fsck", log, path, out)?),
        None => None,
    };
    let now = std::env::var("E2FSCK_TIME")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as usize
        });
    // A label comes from the volume, and must not control the terminal.
    let shown = io::stdout().is_terminal() || io::stderr().is_terminal();
    let named = |out: &mut dyn Write, label: &[u8], then: &str| -> Result<()> {
        if label.is_empty() {
            out.write_all(path.as_bytes())?;
        } else if shown {
            out.write_all(bu_ext2::visible(label).as_bytes())?;
        } else {
            out.write_all(label)?;
        }
        out.write_all(then.as_bytes())
    };
    let mut all = mode == Mode::Yes;
    let start = Since::now();
    // The pass that runs, and when it began.
    let mut running: Option<(u8, Since)> = None;
    let each = asked.times > 1;
    let tell = |label: &[u8], event: Event| -> Result<bool> {
        let preen = mode == Mode::Preen;
        if let Event::Progress(pass, done, all) = event {
            progress::wanted()?;
            let name = if label.is_empty() {
                path.as_bytes()
            } else {
                label
            };
            if shown && name == label {
                let name = bu_ext2::visible(label);
                progress.at(out, name.as_bytes(), pass, done, all)?;
            } else {
                progress.at(out, name, pass, done, all)?;
            }
            return Ok(true);
        }
        progress.clear(out)?;
        let problem = match event {
            Event::Problem(problem) => problem,
            Event::Progress(..) => return Ok(true),
            Event::Search => {
                out.flush()?;
                return Ok(true);
            }
            Event::Pass(n) => {
                if each {
                    if let Some((last, since)) = running.replace((n, Since::now())) {
                        since.tell(out, &format!("Pass {last}: "))?;
                    }
                }
                if !preen {
                    writeln!(out, "Pass {n}: Checking {}", PASSES[usize::from(n) - 1])?;
                }
                return Ok(true);
            }
            Event::Forced(why) => {
                named(out, label, " ")?;
                writeln!(out, "{why}, check forced.")?;
                return Ok(true);
            }
            Event::Note(_) if mode == Mode::Read => return Ok(false),
            Event::Note(text) | Event::Told(text) => {
                if preen {
                    named(out, label, ": ")?;
                }
                writeln!(out, "{text}")?;
                return Ok(true);
            }
            Event::About(text) => {
                write!(out, "{text} ")?;
                named(out, label, "\n")?;
                return Ok(true);
            }
            Event::Named(text) => {
                named(out, label, ": ")?;
                writeln!(out, "{text}")?;
                return Ok(true);
            }
            Event::Line(text) => {
                // What is said about copies begins with the name as it was called.
                let text = match text.strip_prefix("e2fsck") {
                    Some(rest) => {
                        out.write_all(prog.as_bytes())?;
                        rest
                    }
                    None => text,
                };
                writeln!(out, "{text}")?;
                return Ok(true);
            }
            Event::Warning(text) => {
                out.flush()?;
                writeln!(bu_sys::messages(), "{text}")?;
                return Ok(true);
            }
            Event::Settled(text, done) => {
                if preen {
                    named(out, label, ": ")?;
                }
                writeln!(out, "{text}  {done}.")?;
                return Ok(true);
            }
        };
        let Problem {
            text,
            gap,
            verb: (question, done),
            ..
        } = problem;
        if preen {
            if problem.silent {
                return Ok(true);
            }
            named(out, label, ": ")?;
            write!(out, "{text}{gap}")?;
            if problem.stops {
                out.flush()?;
                let mut err = bu_sys::messages().lock();
                err.write_all(b"\n\n")?;
                named(&mut err, label, ": ")?;
                writeln!(
                    err,
                    "UNEXPECTED INCONSISTENCY; RUN fsck MANUALLY.\n\t(i.e., without -a or -p options)"
                )?;
                return Ok(false);
            }
            writeln!(out, "{}.", if problem.ignored { "IGNORED" } else { done })?;
            return Ok(!problem.ignored);
        }
        if let Some(first) = problem.latched.as_ref().filter(|_| mode != Mode::Ask) {
            let yes = mode == Mode::Yes;
            let done = if yes { done } else { "IGNORED" };
            writeln!(out, "{first}{text}{gap}{done}.")?;
            return Ok(yes);
        }
        write!(out, "{text}{gap}")?;
        if mode == Mode::Read {
            writeln!(out, "{question}? no\n")?;
            return Ok(false);
        }
        if problem.left {
            writeln!(out, "LEFT AS IT IS.\n")?;
            return Ok(false);
        }
        if all {
            writeln!(out, "{question}? yes\n")?;
            return Ok(true);
        }
        write!(out, "{question}<y>? ")?;
        out.flush()?;
        let answer = progress::answer().inspect_err(|_| {
            let _ = writeln!(out);
        })?;
        writeln!(
            out,
            "{}",
            match answer {
                Answer::Yes => "yes",
                Answer::No => "no",
                Answer::All => "yes to all",
            }
        )?;
        all = answer == Answer::All;
        Ok(answer != Answer::No)
    };
    let held = f.try_clone()?;
    let find = |source: Source| {
        let held = &held;
        move |size, blocks| {
            let (found, what) = match &source {
                Source::Test { write } => {
                    let quiet = mode == Mode::Preen;
                    let found = damaged::sought(path, held, size, blocks, *write, quiet);
                    (found, format!("{name}: "))
                }
                Source::File(list) => {
                    let found = damaged::listed(list).map_err(|e| {
                        let (e, list) = (bu_diag::file_error(&e), list.to_string_lossy());
                        Error::other(format!("{e} while trying to open {list}"))
                    });
                    (found, "read_bad_blocks_file: ".into())
                }
            };
            found.map_err(|e| {
                if e.get_ref().is_some_and(|e| e.is::<Halt>()) {
                    return e;
                }
                let _ = writeln!(bu_sys::messages(), "{what}{e}");
                Error::other(Halt::Refused)
            })
        }
    };
    let request = Request {
        force: asked.force,
        superblock: asked.superblock,
        size: asked.size,
        damaged: asked.damaged.clone().map(|source| Damaged {
            more: asked.more,
            find: Box::new(find(source)),
        }),
        replay: asked.extended.replay,
        pack: asked.pack,
        convert: asked.extended.convert,
        discard: asked.extended.discard,
        unshare: asked.extended.unshare,
        journal: asked.journal.clone(),
        log: log.as_mut(),
        name: path.to_owned(),
        ..Request::new(mode, now)
    };
    let checked = bu_ext2::check(&mut f, request, tell);
    let kept = log.map_or(Ok(()), |log| log.finish(&mut f));
    let checked = checked.and_then(|report| kept.map(|()| report));
    progress.clear(out)?;
    if let Some((last, since)) = running {
        since.tell(out, &format!("Pass {last}: "))?;
    }
    let halted = match &checked {
        Ok(r) => r.halted,
        Err(e) => e.get_ref().and_then(|e| e.downcast_ref().copied()),
    };
    if halted == Some(Halt::Canceled) {
        let label = checked.as_ref().map_or(&[][..], |r| &r.label);
        named(out, label, ": e2fsck canceled.\n")?;
        return Ok(32);
    }
    let r = match checked {
        Ok(r) => r,
        Err(e) if e.kind() == ErrorKind::Unsupported => {
            out.flush()?;
            writeln!(bu_sys::messages(), "{name}: {e}")?;
            return Ok(8);
        }
        Err(e) if Busy::of(&e).is_some() => {
            out.flush()?;
            return busy(out, name, path, &e);
        }
        Err(e) if e.kind() == ErrorKind::Other => {
            out.flush()?;
            writeln!(bu_sys::messages(), "{}", bu_diag::file_error(&e))?;
            return Ok(4);
        }
        Err(e) if matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::UnexpectedEof) => {
            out.flush()?;
            let reason = match e.kind() {
                ErrorKind::InvalidData => {
                    if mode == Mode::Preen {
                        named(out, &[], ": ")?;
                    }
                    writeln!(out, "{NO_SUPERBLOCK}")?;
                    // It can be something else that is no wreck at all.
                    if bu_ext2::history(&mut f).is_err() {
                        let _ = bu_ext2::contents(out, &mut f, 0, path);
                    }
                    e.to_string()
                }
                _ => {
                    writeln!(out, "Could this be a zero-length partition?")?;
                    "Attempt to read block from filesystem resulted in short read".to_owned()
                }
            };
            out.flush()?;
            return unopened(&reason);
        }
        Err(e) => return Err(e),
    };
    let status = match r.halted {
        None | Some(Halt::Restart) => None,
        Some(Halt::Stopped) => return Ok(4),
        Some(Halt::Refused) => return Ok(8),
        Some(Halt::Superblock) => {
            if mode == Mode::Preen {
                named(out, &r.label, ": ")?;
            }
            writeln!(out, "{NO_SUPERBLOCK}")?;
            return Ok(8);
        }
        Some(halt) => {
            out.flush()?;
            let mut err = bu_sys::messages().lock();
            if halt == Halt::Journal {
                write!(
                    err,
                    "{name}: The journal superblock is corrupt while checking journal for "
                )?;
                err.write_all(path.as_bytes())?;
                writeln!(err, "\n{name}: Cannot proceed with file system check")?;
            } else if halt != Halt::Elsewhere {
                writeln!(err, "e2fsck: aborted")?;
            }
            Some(12)
        }
    };
    if r.skipped && asked.extended.replay && !asked.force {
        return Ok(0);
    }
    let stats = &r.stats;
    let loud = mode != Mode::Preen;
    if loud && r.modified && !r.skipped {
        writeln!(out)?;
        named(out, &r.label, ": ")?;
        writeln!(out, "***** FILE SYSTEM WAS MODIFIED *****")?
    }
    if (loud || status.is_some()) && r.errors {
        writeln!(out)?;
        named(out, &r.label, ": ")?;
        writeln!(
            out,
            "********** WARNING: Filesystem still has errors **********\n"
        )?
    }
    if let Some(status) = status {
        return Ok(status);
    }
    let exit = if r.errors { 4 } else { u8::from(r.repaired) };
    let files = stats.inodes.saturating_sub(stats.unused);
    let times = |out: &mut _| match asked.times {
        0 => Ok(()),
        _ => start.tell(out, ""),
    };
    if asked.verbose && !r.skipped {
        census(out, &r)?;
        times(out)?;
        return Ok(exit);
    }
    named(out, &r.label, ": ")?;
    if r.skipped {
        write!(out, "clean, ")?
    }
    write!(out, "{files}/{} files", stats.inodes)?;
    if !r.skipped {
        write!(
            out,
            " ({:.1}% non-contiguous)",
            100. * r.fragmented as f64 / files.max(1) as f64
        )?
    }
    write!(
        out,
        ", {}/{} blocks",
        stats.blocks.saturating_sub(stats.free),
        stats.blocks
    )?;
    match r.due {
        Some(1) => writeln!(out, " (check after next mount)")?,
        Some(n) => writeln!(out, " (check in {n} mounts)")?,
        None => writeln!(out)?,
    }
    if !r.skipped {
        times(out)?;
    }
    Ok(exit)
}
/// Say how many of a thing there are, in the words for one or for more.
fn many(out: &mut impl Write, count: usize, one: &str, more: &str) -> Result<()> {
    let name = if count == 1 { one } else { more };
    write!(out, "{count:12} {name}")
}
/// How many files of each type there are, and how they lie.
/// Say who has the volume, and how to have it when that is known to be wrong.
fn busy(out: &mut impl Write, name: &str, path: &OsStr, e: &Error) -> Result<u8> {
    let mut err = bu_sys::messages().lock();
    writeln!(err, "{name}: {e} while checking MMP block")?;
    if let Some([host, device, time]) = Busy::of(e).map(Busy::last).transpose()?.flatten() {
        writeln!(
            out,
            "MMP check failed: If you are sure the filesystem is not in use on any node, run:"
        )?;
        out.write_all(b"'tune2fs -f -E clear_mmp ")?;
        out.write_all(path.as_bytes())?;
        writeln!(
            out,
            "'\nLast update by node {host}, device {device}, at {time}"
        )?;
    }
    out.write_all(b"\n")?;
    out.write_all(path.as_bytes())?;
    writeln!(
        out,
        ": ********** WARNING: Filesystem still has errors **********\n"
    )?;
    Ok(12)
}
fn census(out: &mut impl Write, r: &bu_ext2::Report) -> Result<()> {
    let (stats, c) = (&r.stats, &r.census);
    let used = stats.inodes.saturating_sub(stats.unused);
    let blocks = stats.blocks.saturating_sub(stats.free);
    let part = |of: usize, whole: usize| 100. * of as f64 / whole.max(1) as f64;
    writeln!(out)?;
    many(out, used, "inode used", "inodes used")?;
    let share = part(used, stats.inodes);
    writeln!(out, " ({share:.2}%, out of {})", stats.inodes)?;
    // The directories are told apart here only.
    let whole = r.fragmented.saturating_sub(c.scattered);
    for (count, one, more) in [
        (whole, "non-contiguous file", "non-contiguous files"),
        (
            c.scattered,
            "non-contiguous directory",
            "non-contiguous directories",
        ),
    ] {
        many(out, count, one, more)?;
        writeln!(out, " ({:.1}%)", part(count, used))?;
    }
    let [one, two, three] = c.pointers;
    writeln!(
        out,
        "{:13}# of inodes with ind/dind/tind blocks: {one}/{two}/{three}",
        ""
    )?;
    if !c.depths.is_empty() {
        let depths: Vec<_> = c.depths.iter().map(usize::to_string).collect();
        writeln!(out, "{:13}Extent depth histogram: {}", "", depths.join("/"))?;
    }
    many(out, blocks, "block used", "blocks used")?;
    let share = part(blocks, stats.blocks);
    writeln!(out, " ({share:.2}%, out of {})", stats.blocks)?;
    let [_, files, folders, characters, devices, pipes, sockets, symbolic] = c.kinds;
    let lines = [
        (c.bad, "bad block", "bad blocks"),
        (c.large, "large file", "large files"),
        (files, "regular file", "regular files"),
        (folders, "directory", "directories"),
        (
            characters,
            "character device file",
            "character device files",
        ),
        (devices, "block device file", "block device files"),
        (pipes, "fifo", "fifos"),
        (c.links, "link", "links"),
        (symbolic, "symbolic link", "symbolic links"),
        (sockets, "socket", "sockets"),
    ];
    for (i, (count, one, more)) in lines.into_iter().enumerate() {
        if i == 2 {
            writeln!(out)?;
        }
        many(out, count, one, more)?;
        if one == "symbolic link" {
            let name = if c.fast == 1 { "link" } else { "links" };
            write!(out, " ({} fast symbolic {name})", c.fast)?;
        }
        writeln!(out)?;
    }
    writeln!(out, "------------")?;
    let all = c.kinds[1..].iter().sum::<usize>() + c.links;
    many(out, all, "file", "files")?;
    writeln!(out)
}
