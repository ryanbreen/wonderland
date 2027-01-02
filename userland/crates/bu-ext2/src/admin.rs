//! The tools that show and change ext2 settings. Classic ext2 superblock,
//! descriptor, and bitmap fields come from The Second Extended File System,
//! chapters 3 and 4. `layout` reads ext3 and ext4 as well, whose superblock is
//! all that `tune` changes.
use super::*;
use bu_opt::{Arg, Parsed, Spec};
use bu_time::{Timestamp, Zone};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const VERSION: &str = "1.47.2 (1-Jan-2025)";
mod apart;
mod check;
mod dump;
mod files;
mod header;
mod htree;
mod layout;
mod repair;
mod report;
mod sign;
mod tune;
mod undo;
pub use apart::Apart;
pub use check::{check, visible, Damaged, Event, Halt, Mode, Problem, Report, Request};
pub use header::{feature, history, unwritten};
use layout::{Fault, How, JOURNAL_DEVICE, SPARSE, SPARSE_2};
pub use sign::Busy;
pub use tune::{location, mount_options};
pub use undo::Undo;
pub fn admin(name: &str, version: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut out = bu_sys::stdout();
    // The version line names the command as invoked (mklost-found);
    // `name` selects the tool.
    let invoked = argv.next();
    let shown = invoked
        .as_deref()
        .and_then(|arg0| Path::new(arg0).file_name())
        .and_then(OsStr::to_str)
        .unwrap_or(name);
    let line = bu_diag::version_line(shown, version);
    let mut args = argv.collect::<Vec<_>>();
    if args.len() == 1 && args[0] == "--version" {
        // These commands report their version with -V, on standard error.
        if matches!(name, "dumpe2fs" | "debugfs") {
            args[0] = "-V".into();
        } else {
            return if writeln!(out, "{line}").and_then(|_| out.flush()).is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
    }
    let result = run(name, &line, &args, &mut out);
    let flushed = out.flush();
    match result.and(flushed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let mut err = bu_sys::messages().lock();
            if let Some(r) = e.get_ref().and_then(|r| r.downcast_ref::<Reported>()) {
                let _ = err.write_all(&r.text);
                return ExitCode::from(r.status);
            }
            let _ = writeln!(err, "{name}: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}

/// A failure already worded as the reference words it. `admin` writes the
/// bytes unchanged, so an image name that is not UTF-8 survives.
#[derive(Debug)]
struct Reported {
    text: Vec<u8>,
    status: u8,
}
impl std::fmt::Display for Reported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.text))
    }
}
impl std::error::Error for Reported {}
fn reported(text: Vec<u8>, status: u8) -> Error {
    Error::other(Reported { text, status })
}

/// What went wrong, without the place.
fn reason(e: &Error) -> String {
    Fault::of(e).map_or_else(|| bu_diag::file_error(e), |fault| fault.to_string())
}
fn during(e: &Error, what: &str) -> Error {
    Error::other(format!("{} while {what}", reason(e)))
}

/// Report a failure to open an image as the reference does: the reason,
/// then the image name. dumpe2fs exits with the low byte of the error code
/// (2 for a missing file, 19 for a bad signature, 36 for a short read), and
/// says on standard output that it found no superblock. Errors that are
/// neither from the system nor a known fault keep the plain form.
fn open_failure(
    name: &str,
    (path, f): (&OsStr, Option<&mut File>),
    e: Error,
    out: &mut impl Write,
) -> Error {
    let fault = Fault::of(&e);
    let magic = fault.is_some_and(|fault| fault.1 == 19);
    let code = match (fault, e.raw_os_error()) {
        (Some(fault), _) => fault.1,
        (_, Some(errno)) => u8::try_from(errno).ok().filter(|&n| n != 0).unwrap_or(1),
        _ => return e,
    };
    let reason = reason(&e);
    let mut text = Vec::new();
    if name == "e2freefrag" {
        text.extend_from_slice(path.as_bytes());
        text.extend_from_slice(format!(": {reason} while opening filesystem\n").as_bytes());
        return reported(text, 1);
    }
    text.extend_from_slice(format!("{name}: {reason} while trying to open ").as_bytes());
    text.extend_from_slice(path.as_bytes());
    text.push(b'\n');
    let mut said = Ok(());
    if matches!(name, "dumpe2fs" | "resize2fs" | "e2image") {
        said = bu_sys::messages()
            .write_all(&std::mem::take(&mut text))
            .and_then(|()| writeln!(out, "Couldn't find valid filesystem superblock."));
    } else if !magic && name != "debugfs" {
        text.extend_from_slice(b"Couldn't find valid filesystem superblock.\n");
    }
    if let Some(f) = f.filter(|_| magic && name != "resize2fs") {
        // Before that goes to standard error, this can say more there.
        said = said.and_then(|()| {
            out.flush()?;
            bu_sys::messages().write_all(&std::mem::take(&mut text))?;
            crate::contents(out, f, 0, path).map(|_| ())
        });
    }
    if let Err(e) = said {
        return e;
    }
    reported(text, if name == "dumpe2fs" { code } else { 1 })
}

fn run(name: &str, version_line: &str, args: &[OsString], out: &mut impl Write) -> Result<()> {
    if matches!(name, "debugfs" | "resize2fs" | "e2image" | "e2undo") {
        return repair::run(name, version_line, args, out);
    }
    let (usage, flags, values) = match name {
        "tune2fs" => (
            "[-fjl] [-c MAX] [-C COUNT] [-e POLICY] [-E OPTIONS] [-g GID] [-i INTERVAL] [-I BYTES] [-J OPTIONS] [-L NAME] [-m PERCENT] [-M PATH] [-o OPTIONS] [-O FEATURES] [-Q QUOTAS] [-r BLOCKS] [-s 0|1] [-T TIME] [-u UID] [-U UUID] [-z LOG] IMAGE\nList the settings of ext2, ext3, or ext4, or change them, its features, and its journal.",
            "fjl", "cCeEgiIJLmMoOQrsTuUz",
        ),
        "dumpe2fs" => (
            "[-b | -h | -g | -m] [-fix] [-o superblock=BLOCK] [-o blocksize=BYTES] IMAGE\nShow the header (-h), group table (-g), or both with free ranges, or the blocks known as bad (-b), or tell whether another host uses it (-m). Use -x for hexadecimal addresses, and -i for an image that e2image wrote.",
            "bhgxfVim", "o",
        ),
        "e2label" => (
            "IMAGE [LABEL]\nRead or replace the 16-byte volume name.",
            "", "",
        ),
        "e2freefrag" => (
            "[-c KIB] IMAGE\nMeasure contiguous free space and aligned chunks.",
            "h", "c",
        ),
        "mklost+found" => (
            "\nCreate and preallocate lost+found here.",
            "", "",
        ),
        _=>return Err(bad())
    };
    if args
        .first()
        .is_some_and(|a| a == "--help" || (name == "e2freefrag" && a == "-h"))
    {
        return writeln!(out, "Usage: {name} {usage}");
    }
    if name == "mklost+found" {
        if !args.is_empty() {
            return Err(Error::other("unexpected operand"));
        }
        writeln!(bu_sys::messages(), "{name} {VERSION}")?;
        return lost_found();
    }
    let short = |keys: &'static str, arg: Arg| {
        keys.char_indices()
            .map(move |(i, c)| Spec::new(&keys[i..i + 1], Some(c), arg))
    };
    let specs: Vec<_> = short(flags, Arg::Flag)
        .chain(short(values, Arg::Required))
        .collect();
    if name == "tune2fs" {
        writeln!(out, "{name} {VERSION}")?;
    }
    let p = if name == "e2label" {
        // It takes every word as it is, so that a name may start with a dash.
        Parsed {
            operands: args.iter().map(OsString::as_os_str).collect(),
            ..Parsed::default()
        }
    } else {
        bu_opt::getopt_native(&specs, args).map_err(|e| match name {
            "tune2fs" => tune::usage(&spelled(e.as_bytes())),
            "dumpe2fs" => {
                let text = format!("{name} {VERSION}\n{name}: {}\n", spelled(e.as_bytes()));
                reported((text + dump::USAGE).into_bytes(), 1)
            }
            _ => Error::other("invalid or unsupported option"),
        })?
    };
    let has = |s| p.options.iter().any(|o| o.name == s);
    let mut choice = dump::Choice::default();
    if name == "dumpe2fs" {
        if has("V") {
            return writeln!(
                bu_sys::messages(),
                "{version_line}\nUsing EXT2FS Library version 1.47.2"
            );
        }
        writeln!(bu_sys::messages(), "{name} {VERSION}")?;
        choice = dump::Choice::parse(&p)?;
    }
    let mut changes = tune::Changes::default();
    if name == "tune2fs" {
        changes = tune::Changes::parse(&p)?;
        if p.options.iter().all(|o| o.name == "f") || p.operands.len() != 1 {
            return Err(reported(tune::USAGE.into(), 1));
        }
    }
    let (path, label) = match p.operands.as_slice() {
        [path] => (*path, None),
        [path, value] if name == "e2label" => (*path, Some(*value)),
        _ if name == "e2label" => {
            return Err(reported(b"Usage: e2label device [newlabel]\n".into(), 1));
        }
        _ if name == "dumpe2fs" => return Err(reported(dump::USAGE.into(), 1)),
        _ => return Err(Error::other("expected an image")),
    };
    let device = located(name, path)?;
    let modify = label.is_some() || name == "tune2fs" && p.options.iter().any(|o| o.name != "l");
    let mut mounted = false;
    let opened = if modify {
        bu_probe::image(&device, true)
            .and_then(crate::writable)
            .or_else(|e| {
                // The kernel has the superblock of a mounted device in the same memory, and
                // finds what is changed there. It does not look at an image file again.
                mounted = e.kind() == io::ErrorKind::ResourceBusy
                    && !fs::metadata(&device)?.is_file()
                    && bu_probe::in_use(&device)? == Some(bu_probe::Use::Mounted);
                if mounted {
                    bu_probe::image_shared(&device)
                } else {
                    Err(e)
                }
            })
    } else {
        File::open(&device)
    };
    let path = device.as_os_str();
    let mut f = opened.map_err(|e| open_failure(name, (path, None), e, out))?;
    let mut how = How {
        any: name == "e2freefrag" || name == "dumpe2fs" && has("f"),
        journal: true,
        ..How::default()
    };
    let open = |f: &mut File, how| {
        let disk = if name == "dumpe2fs" && has("i") && !has("m") {
            return Disk::saved(f, how);
        } else {
            choice.open(f, how)?
        };
        // The volume name is all that e2label wants.
        if name == "tune2fs" && !modify || name == "e2freefrag" || name == "dumpe2fs" && !has("h") {
            disk.complete(f)?;
        }
        Ok(disk)
    };
    let mut opened = open(&mut f, how);
    let shape = dump::Shape {
        blocks: has("b"),
        short: has("h"),
        compact: has("g"),
        hex: has("x"),
    };
    if name == "dumpe2fs" {
        if let Err(e) = &opened {
            if let Some(fault) = Fault::of(e).filter(|fault| fault.is_checksum()) {
                let mut line = format!("{name}: {fault} while trying to open ").into_bytes();
                line.extend_from_slice(path.as_bytes());
                line.push(b'\n');
                bu_sys::messages().write_all(&line)?;
                how.unchecked = true;
                opened = open(&mut f, how);
                if let Ok(disk) = &opened {
                    dump::describe(disk, &mut f, out, path, &shape)?;
                    writeln!(out, "*** Run e2fsck now!\n")?;
                    return Err(reported(Vec::new(), fault.1));
                }
            }
        }
    }
    let mut disk = opened.map_err(|e| open_failure(name, (path, Some(&mut f)), e, out))?;
    match name {
        "tune2fs" | "e2label" => {
            if disk.incompat() & JOURNAL_DEVICE != 0 {
                return Err(reported(b"Cannot modify a journal device.\n".to_vec(), 1));
            }
            if modify {
                disk.changeable()
                    .map_err(|e| open_failure(name, (path, None), e, out))?;
                if let Some(label) = label {
                    changes = tune::Changes::label(label);
                }
                if changes.frees() {
                    if !has("f") {
                        let text = "Error in using clear_mmp. It must be used with -f\n";
                        return Err(reported(text.into(), 1));
                    }
                    sign::clear(&mut f, &disk, path)?;
                }
                let held = !changes.frees()
                    && sign::take(&mut f, &disk, path).map_err(|e| in_use(name, path, e, out))?;
                let mut act = |f: &mut File| {
                    if held {
                        // Another host can have changed it until now.
                        disk = open(f, how)?;
                    }
                    apply(
                        f,
                        &mut disk,
                        (name, path, mounted),
                        (&p, &changes),
                        &open,
                        out,
                    )
                };
                let done = act(&mut f);
                if held {
                    let released = sign::release(&mut f, path);
                    done.and(released)?;
                } else {
                    done?;
                }
            } else if name == "e2label" {
                out.write_all(&displayed(field(&disk.sb[120..136])))?;
                writeln!(out)?;
            } else {
                disk.header(out)?;
            }
            Ok(())
        }
        "dumpe2fs" if has("m") && has("i") => match disk.protected() {
            Some(at) => {
                disk.protection(&mut f, out, path)?;
                writeln!(out, "    mmp_block_number: {at}")
            }
            None => Err(reported(dump::UNPROTECTED.into(), 2)),
        },
        "dumpe2fs" if has("m") => disk.in_use(&mut f, out, path),
        "dumpe2fs" => dump::describe(&disk, &mut f, out, path, &shape),
        _ => disk.fragmentation(&mut f, out, path, value(&p, "c").map(number).transpose()?),
    }
}

/// Say that another host has a volume, and since when.
fn in_use(name: &str, path: &OsStr, e: Error, out: &mut impl Write) -> Error {
    let last = Busy::of(&e).map(Busy::last);
    let wrong = Busy::of(&e).is_some_and(|busy| busy.why.contains("magic"));
    let mut text = named_path(
        &format!("{name}: {} while trying to open ", reason(&e)),
        path,
    );
    match last {
        Some(Ok(Some([host, device, time]))) => {
            text.extend_from_slice(b"MMP check failed: If you are sure the filesystem is not in use on any node, run:\n");
            text.extend(named_path("tune2fs -f -E clear_mmp ", path));
            let last =
                format!("\nMMP error info: node: {host}, device: {device}, updated: {time}\n");
            text.extend_from_slice(last.as_bytes());
        }
        _ if wrong => {
            text.extend_from_slice(b"MMP block magic is bad. Try to fix it by running:\n");
            text.extend(named_path("e2fsck -f ", path));
        }
        None => return open_failure(name, (path, None), e, out),
        _ => text.extend_from_slice(b"Couldn't find valid filesystem superblock.\n"),
    }
    reported(text, 1)
}
fn named_path(before: &str, path: &OsStr) -> Vec<u8> {
    [before.as_bytes(), path.as_bytes(), b"\n"].concat()
}
/// Make the changes that were asked for.
fn apply(
    f: &mut File,
    disk: &mut Disk,
    (name, path, mounted): (&str, &OsStr, bool),
    (p, changes): (&Parsed<'_>, &tune::Changes),
    open: &dyn Fn(&mut File, How) -> Result<Disk>,
    out: &mut impl Write,
) -> Result<()> {
    let has = |s| p.options.iter().any(|o| o.name == s);
    let how = How {
        journal: true,
        ..How::default()
    };
    let mut log = None;
    if let Some(to) = value(p, "z") {
        log = Some(Undo::begin(name, to, path, out)?);
    }
    if !mounted && disk.replay(f, log.as_mut(), changes, out)? {
        *disk = open(f, how)?;
    }
    if changes.widen(f, disk, (mounted, log.as_mut()), out)? {
        *disk = open(f, how)?;
    }
    let before = disk.clone();
    let mut work = changes.apply(disk, (path, mounted), out)?;
    let mut apart = None;
    if let Some((place, user)) = work.apart.take() {
        let mut journal = Apart::open(&place, disk.size)?;
        // This volume has nothing in it any more, unless that is given up.
        if !journal.is_empty() && !work.given_up {
            return Err(tune::refused(format!(
                "the journal on another device belongs {}, and holds changes that this filesystem \
                 does not know of",
                apart::owners(&journal.users_for(&before.sb[104..120]))
            )));
        }
        let own = disk.sb[104..120].try_into().unwrap();
        let mut users = journal.users_for(&before.sb[104..120]);
        users.retain(|other| other[..] != user[..] && *other != own);
        if disk.compat() & layout::JOURNAL != 0 {
            users.push(own);
            // The volume comes first, and the list of the journal after it.
            journal.announce(&before.sb[104..120], &own)?;
        }
        apart = Some((journal, users));
    }
    if work != check::Work::default() {
        before.copies_of(f, &before.sb)?;
        let done = check::rework(f, before.clone(), (&disk.sb, &work), log.as_mut());
        if work.journal.is_some() {
            writeln!(out, "{}", if done.is_ok() { "done" } else { "" })?;
        }
        done?;
        *disk = open(f, how)?;
    }
    let before = before.sb;
    // These change nothing, and the time of writing stays: a group
    // that is there already, and no extended option.
    let idle = |o: &bu_opt::OptionValue<'_>| {
        matches!(o.name, "f" | "g" | "l" | "O" | "Q" | "z")
            || o.name == "E" && o.value == Some(OsStr::new(""))
    };
    if has("l") {
        disk.header(out)?;
    }
    if disk.sb != before || name == "e2label" || !p.options.iter().all(idle) {
        let time = now()?;
        put32(&mut disk.sb, 48, time & 0xffff_ffff);
        disk.sb[0x274] = (time >> 32) as u8;
        disk.commit(f, &before, log.as_mut())?;
    }
    if let Some(log) = log {
        log.finish(f)?;
    }
    // Whoever comes too early for this finds a journal that is not the one of the volume.
    if let Some((mut journal, users)) = apart {
        journal.set_users(&users)?;
    }
    Ok(())
}

fn lost_found() -> Result<()> {
    let dir = Path::new("lost+found");
    fs::DirBuilder::new().mode(0o700).create(dir).map_err(|e| {
        reported(
            format!("mkdir: {}\n", bu_diag::file_error(&e)).into_bytes(),
            1,
        )
    })?;
    // Force directory growth before unlinking the placeholders. ext2
    // keeps the allocated directory blocks available for recovered files.
    let mut files = Vec::new();
    let mut result = Ok(());
    for i in 0..80 {
        let path = dir.join(format!("{i:0200}"));
        if let Err(e) = File::create_new(&path) {
            result = Err(e);
            break;
        }
        files.push(path);
    }
    for path in files {
        result = result.and(fs::remove_file(path))
    }
    result
}
/// The device that a word such as LABEL=home or UUID=... names, or the path that
/// it is.
fn located(name: &str, word: &OsStr) -> Result<PathBuf> {
    let tagged = matches!(bu_probe::tags::split(word), Some(("LABEL" | "UUID", _)));
    if !tagged || !matches!(name, "dumpe2fs" | "tune2fs" | "e2label") {
        return Ok(word.into());
    }
    bu_probe::tags::device(word).ok_or_else(|| {
        let text = format!("{name}: Unable to resolve '");
        reported([text.as_bytes(), word.as_bytes(), b"'\n"].concat(), 1)
    })
}
fn field(data: &[u8]) -> &[u8] {
    data.split(|&v| v == 0).next().unwrap_or_default()
}
/// Text from the image with its control characters spelled out, so that whoever
/// made the image does not control the terminal that shows it.
pub fn spelled(text: &[u8]) -> String {
    let mut shown = String::new();
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c.is_control() {
                shown += &crate::visible(c.encode_utf8(&mut [0; 4]).as_bytes());
            } else {
                shown.push(c);
            }
        }
        shown += &crate::visible(chunk.invalid());
    }
    shown
}
/// The same for standard output, and the bytes as they are where that is not a
/// terminal.
fn displayed(text: &[u8]) -> Cow<'_, [u8]> {
    if io::stdout().is_terminal() {
        spelled(text).into_bytes().into()
    } else {
        text.into()
    }
}
fn store(dest: &mut [u8], data: &[u8]) {
    dest.fill(0);
    let n = dest.len().min(data.len());
    dest[..n].copy_from_slice(&data[..n]);
}
fn value<'a>(p: &Parsed<'a>, s: &str) -> Option<&'a OsStr> {
    p.options.iter().rev().find(|o| o.name == s)?.value
}
fn number(arg: &OsStr) -> Result<usize> {
    arg.to_str()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Error::other("invalid number"))
}
/// The time that a request of debugfs set, if one did.
static GIVEN_TIME: AtomicUsize = AtomicUsize::new(usize::MAX);
fn set_now(time: usize) {
    GIVEN_TIME.store(time, Ordering::Relaxed);
}
/// The time, or the one that E2FSPROGS_FAKE_TIME sets.
pub fn now() -> Result<usize> {
    let given = GIVEN_TIME.load(Ordering::Relaxed);
    if given != usize::MAX {
        return Ok(given);
    }
    if let Some(t) = env::var_os("E2FSPROGS_FAKE_TIME") {
        return number(&t);
    }
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Error::other)?
        .as_secs() as usize)
}
fn zone() -> Zone {
    Zone::load(env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc())
}
#[derive(Clone)]
struct Disk {
    sb: Vec<u8>,
    size: usize,
    blocks: usize,
    /// How many blocks the image has room for, whatever `blocks` claims.
    held: usize,
    first: usize,
    per: usize,
    ipg: usize,
    table: usize,
    count: usize,
    /// How long a descriptor is.
    desc: usize,
    /// Blocks in a cluster, which is what a bit of the bitmap stands for.
    ratio: usize,
    /// The state that metadata checksums start from.
    seed: u32,
    /// Whether to read on when a checksum is wrong.
    unchecked: bool,
    /// Blocks an edit changed and has not written yet, by number. `block` and
    /// `inode` read them in place of the image.
    staged: BTreeMap<usize, Vec<u8>>,
    /// Runs of blocks that will hold what others hold: where each begins, the first
    /// of the others, and how many there are.
    copied: BTreeMap<usize, (usize, usize)>,
    /// The descriptors of all groups, where those of the image do not count.
    given: Option<Vec<u8>>,
    /// This is an image of the metadata alone.
    saved: Option<dump::Saved>,
    kept: layout::Kept,
    /// The inodes that show a checksum which was asked for.
    odd: std::collections::BTreeSet<usize>,
}
impl Disk {
    fn base(&self, g: usize) -> usize {
        self.first + g * self.per
    }
    fn backup(&self, g: usize) -> bool {
        // sparse_super2 names the two groups with copies.
        if self.compat() & SPARSE_2 != 0 {
            return g == 0 || [0x24c, 0x250].iter().any(|&at| long(&self.sb, at) == g);
        }
        g < 2
            || self.restrict() & SPARSE == 0
            || [3, 5, 7].iter().any(|p| {
                let mut v = g;
                while v % p == 0 {
                    v /= p
                }
                v == 1
            })
    }
}
