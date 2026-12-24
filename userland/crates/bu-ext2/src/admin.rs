//! The tools that show and change ext2 settings. Classic ext2 superblock,
//! descriptor, and bitmap fields come from The Second Extended File System,
//! chapters 3 and 4. `layout` reads ext3 and ext4 as well, which nothing here
//! changes.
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
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const VERSION: &str = "1.47.2 (1-Jan-2025)";
mod files;
mod header;
mod layout;
mod repair;
mod report;
use layout::{Fault, How, JOURNAL_DEVICE, SPARSE, SPARSE_2};
pub fn admin(name: &str, version: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let mut out = io::stdout().lock();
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
    let result = bu_sys::default_sigpipe().and_then(|_| run(name, &line, &args, &mut out));
    let flushed = out.flush();
    match result.and(flushed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let mut err = io::stderr().lock();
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
fn open_failure(name: &str, path: &OsStr, e: Error, out: &mut impl Write) -> Error {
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
    if name == "dumpe2fs" {
        if let Err(w) = writeln!(out, "Couldn't find valid filesystem superblock.") {
            return w;
        }
        return reported(text, code);
    }
    if !magic && name != "debugfs" {
        text.extend_from_slice(b"Couldn't find valid filesystem superblock.\n");
    }
    reported(text, 1)
}

fn run(name: &str, version_line: &str, args: &[OsString], out: &mut impl Write) -> Result<()> {
    if matches!(name, "debugfs" | "resize2fs" | "e2image" | "e2undo") {
        return repair::run(name, version_line, args, out);
    }
    let (usage, flags, values) = match name {
        "tune2fs" => (
            "[-l] [-L NAME] [-c MAX] [-C COUNT] [-m PERCENT | -r BLOCKS] [-i INTERVAL] [-e POLICY] [-u UID] [-g GID] [-M PATH] [-U UUID] [-T TIME] IMAGE\nList the settings of ext2, ext3, or ext4, or change those of classic ext2.",
            "l", "LcCmrieugMUT",
        ),
        "dumpe2fs" => (
            "[-b | -h | -g] [-fx] IMAGE\nShow the header (-h), group table (-g), or both with free ranges, or the blocks known as bad (-b). Use -x for hexadecimal addresses.",
            "bhgxfV", "",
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
        writeln!(io::stderr(), "{name} {VERSION}")?;
        return lost_found();
    }
    let short = |keys: &'static str, arg: Arg| {
        keys.char_indices()
            .map(move |(i, c)| Spec::new(&keys[i..i + 1], Some(c), arg))
    };
    let specs: Vec<_> = short(flags, Arg::Flag)
        .chain(short(values, Arg::Required))
        .collect();
    let p = bu_opt::getopt_native(&specs, args)
        .map_err(|_| Error::other("invalid or unsupported option"))?;
    let has = |s| p.options.iter().any(|o| o.name == s);
    if name == "dumpe2fs" {
        if has("V") {
            return writeln!(
                io::stderr(),
                "{version_line}\nUsing EXT2FS Library version 1.47.2"
            );
        }
        writeln!(io::stderr(), "{name} {VERSION}")?;
    }
    if name == "tune2fs" {
        writeln!(out, "{name} {VERSION}")?;
        if p.options.is_empty() {
            return Err(Error::other("missing operation"));
        }
    }
    let (path, label) = match p.operands.as_slice() {
        [path] => (*path, None),
        [path, value] if name == "e2label" => (*path, Some(value.as_bytes())),
        _ => return Err(Error::other("expected an image")),
    };
    let modify = label.is_some() || name == "tune2fs" && p.options.iter().any(|o| o.name != "l");
    let opened = if modify {
        bu_probe::image(Path::new(path), true)
    } else {
        File::open(path)
    };
    let mut f = opened.map_err(|e| open_failure(name, path, e, out))?;
    let mut how = How {
        any: name == "e2freefrag" || name == "dumpe2fs" && has("f"),
        journal: true,
        ..How::default()
    };
    let open = |f: &mut File, how| {
        let disk = Disk::open(f, how)?;
        // The volume name is all that e2label wants.
        if name == "tune2fs" && !modify || name == "e2freefrag" || name == "dumpe2fs" && !has("h") {
            disk.complete(f)?;
        }
        Ok(disk)
    };
    let mut opened = open(&mut f, how);
    let shape = [&"b", &"h", &"g", &"x"].map(|s| has(s));
    if name == "dumpe2fs" {
        if let Err(e) = &opened {
            if let Some(fault) = Fault::of(e).filter(|fault| fault.is_checksum()) {
                let mut line = format!("{name}: {fault} while trying to open ").into_bytes();
                line.extend_from_slice(path.as_bytes());
                line.push(b'\n');
                io::stderr().write_all(&line)?;
                how.unchecked = true;
                opened = open(&mut f, how);
                if let Ok(disk) = &opened {
                    describe(disk, &mut f, out, path, shape)?;
                    writeln!(out, "*** Run e2fsck now!\n")?;
                    return Err(reported(Vec::new(), fault.1));
                }
            }
        }
    }
    let mut disk = opened.map_err(|e| open_failure(name, path, e, out))?;
    match name {
        "tune2fs" | "e2label" => {
            if disk.incompat() & JOURNAL_DEVICE != 0 {
                return Err(reported(b"Cannot modify a journal device.\n".to_vec(), 1));
            }
            if modify {
                disk = Disk::classic(&mut f)?;
                let before = disk.sb.clone();
                if let Some(bytes) = label {
                    if bytes.len() > 16 {
                        writeln!(io::stderr(), "Warning: label too long, truncating.")?
                    }
                    store(&mut disk.sb[120..136], bytes);
                } else {
                    tune(&p, &mut disk.sb, out)?
                }
                put32(&mut disk.sb, 48, now()?);
                disk.commit(&mut f, &before)?;
            } else if name == "e2label" {
                out.write_all(&displayed(field(&disk.sb[120..136])))?;
                writeln!(out)?;
            }
            if has("l") {
                disk.header(out)?
            }
            Ok(())
        }
        "dumpe2fs" => describe(&disk, &mut f, out, path, shape),
        _ => disk.fragmentation(&mut f, out, path, value(&p, "c").map(number).transpose()?),
    }
}

/// What dumpe2fs shows: the header without -g, and the groups without -h, or
/// the bad blocks alone.
fn describe(
    disk: &Disk,
    f: &mut File,
    out: &mut impl Write,
    path: &OsStr,
    [blocks, short, compact, hex]: [bool; 4],
) -> Result<()> {
    let listed = |out: &mut dyn Write, runs: &[files::Run], between: &str| {
        let blocks = runs.iter().flat_map(|run| run.block..run.block + run.count);
        for (i, block) in blocks.enumerate() {
            write!(out, "{}{block}", if i == 0 { "" } else { between })?;
        }
        writeln!(out)
    };
    let failed = |out: &mut dyn Write, e| {
        out.flush()?;
        writeln!(io::stderr(), "ext2fs_read_bb_inode: {} ", reason(&e))
    };
    if blocks {
        return match disk.bad_blocks(f) {
            Ok(runs) if runs.is_empty() => Ok(()),
            Ok(runs) => listed(out, &runs, "\n"),
            Err(e) => {
                failed(out, e)?;
                // That a journal has no bad blocks to show is no damage.
                if disk.incompat() & JOURNAL_DEVICE != 0 {
                    return Ok(());
                }
                Err(reported(Vec::new(), 1))
            }
        };
    }
    if compact {
        writeln!(out)?;
    } else {
        disk.header(out)?;
        disk.journal(f, out)?;
        disk.protection(f, out, path)?;
        if disk.incompat() & JOURNAL_DEVICE != 0 {
            return Ok(());
        }
        match disk.bad_blocks(f) {
            Ok(runs) if runs.is_empty() => writeln!(out)?,
            Ok(runs) => {
                write!(out, "Bad blocks: ")?;
                listed(out, &runs, ", ")?;
            }
            Err(e) => failed(out, e)?,
        }
        if short {
            return Ok(());
        }
    }
    let Some(e) = disk.groups(f, out, compact, hex)? else {
        return Ok(());
    };
    writeln!(out, "*** Run e2fsck now!\n")?;
    let mut text = format!("dumpe2fs: {} while trying to read '", reason(&e)).into_bytes();
    text.extend_from_slice(path.as_bytes());
    text.extend_from_slice(b"' bitmaps\n\n");
    Err(reported(text, Fault::of(&e).map_or(1, |fault| fault.1)))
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
fn field(data: &[u8]) -> &[u8] {
    data.split(|&v| v == 0).next().unwrap_or_default()
}
/// Text from the image with its control characters spelled out, so that whoever
/// made the image does not control the terminal that shows it.
fn spelled(text: &[u8]) -> String {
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
fn now() -> Result<usize> {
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
fn tune(p: &Parsed<'_>, sb: &mut [u8], out: &mut impl Write) -> Result<()> {
    let get = |s| value(p, s);
    let blocks = long(sb, 4);
    if let Some(label) = get("L") {
        if label.len() > 16 {
            writeln!(io::stderr(), "Warning: label too long, truncating.")?
        }
        store(&mut sb[120..136], label.as_bytes());
    }
    if let Some(dir) = get("M") {
        store(&mut sb[136..200], dir.as_bytes())
    }
    if let Some(arg) = get("U") {
        let uuid = match arg.as_bytes() {
            b"clear" => Uuid([0; 16]),
            b"random" | b"time" => {
                let mut seed = [0; 16];
                if bu_sys::random_bytes(&mut seed)? != 16 {
                    return Err(Error::other("short random read"));
                }
                if arg == "time" {
                    Uuid::v1(std::time::Duration::from_secs(now()? as u64), seed)
                } else {
                    Uuid::v4(seed)
                }
            }
            // The reference follows this message with an empty line.
            bytes => Uuid::parse(bytes).ok_or_else(|| Error::other("Invalid UUID format\n"))?,
        };
        sb[104..120].copy_from_slice(&uuid.0)
    }
    for (key, off, what) in [
        ("c", 54, "maximal mount count"),
        ("C", 52, "current mount count"),
        ("e", 60, "error behavior"),
        ("g", 82, "reserved blocks gid"),
        ("i", 68, "interval between checks"),
        ("m", 8, "reserved blocks percentage"),
        ("r", 8, "reserved blocks count"),
        ("u", 80, "reserved blocks uid"),
    ] {
        let Some(arg) = get(key) else { continue };
        let invalid = || Error::other(format!("invalid {what}"));
        let n = match key {
            "e" => match arg.as_bytes() {
                b"continue" => 1,
                b"remount-ro" => 2,
                b"panic" => 3,
                _ => return Err(invalid()),
            },
            "i" => {
                let s = arg.to_str().ok_or_else(invalid)?;
                let (v, mul) = match s.as_bytes().last() {
                    Some(b's') => (&s[..s.len() - 1], 1),
                    Some(b'd') => (&s[..s.len() - 1], 86400),
                    Some(b'w') => (&s[..s.len() - 1], 604800),
                    Some(b'm') => (&s[..s.len() - 1], 2592000),
                    _ => (s, 86400),
                };
                let n = v
                    .parse::<u32>()
                    .ok()
                    .and_then(|n| n.checked_mul(mul))
                    .ok_or_else(invalid)?;
                put32(sb, off, n as usize);
                writeln!(out, "Setting {what} to {n} seconds")?;
                continue;
            }
            "m" => {
                let percent = arg
                    .to_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|v| (0.0..=50.0).contains(v))
                    .ok_or_else(invalid)?;
                let n = (blocks as f64 * percent / 100.) as usize;
                put32(sb, off, n);
                writeln!(out, "Setting {what} to {percent}% ({n} blocks)")?;
                continue;
            }
            "c" if arg == "-1" || arg == "0" => 65535,
            "c" => number(arg).ok().filter(|&n| n <= 16000).ok_or_else(|| {
                Error::other(format!("bad mounts count - {}", arg.to_string_lossy()))
            })?,
            _ => number(arg)?,
        };
        if key == "r" {
            if n > blocks / 2 {
                return Err(Error::other(format!(
                    "reserved blocks count is too big ({n})"
                )));
            }
            put32(sb, off, n)
        } else {
            if n > 65535 {
                return Err(invalid());
            }
            put(sb, off, n)
        }
        let shown = if key == "c" {
            n as i16 as i64
        } else {
            n as i64
        };
        writeln!(out, "Setting {what} to {shown}")?;
    }
    if let Some(t) = get("T") {
        let current = Timestamp::new(now()? as i64, 0).map_err(|_| bad())?;
        let n = if t == "now" {
            current
        } else {
            let invalid = || Error::other("invalid time");
            let digits = t.to_str().ok_or_else(invalid)?;
            if !matches!(digits.len(), 8 | 10 | 12 | 14)
                || !digits.bytes().all(|c| c.is_ascii_digit())
            {
                return Err(invalid());
            }
            let mut numeric = format!("{digits:0<14}");
            numeric.insert(12, '.');
            zone()
                .parse_numeric(&numeric, current, true)
                .map_err(|_| invalid())?
        };
        put32(
            sb,
            64,
            u32::try_from(n.seconds()).map_err(|_| bad())? as usize,
        );
        let date = zone().format(n, "%a %b %e %T %Y").map_err(|_| bad())?;
        writeln!(out, "Setting time filesystem last checked to {date}\n")?;
    }
    Ok(())
}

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
}
impl Disk {
    /// Load an image to change it, which only a classic one can be.
    fn classic(f: &mut File) -> Result<Self> {
        Self::load(f).map_err(|_| {
            Error::other("cannot change this file system: only classic ext2 is supported")
        })
    }
    fn load(f: &mut File) -> Result<Self> {
        let sb = read(f, 1024, 1024)?;
        let log = long(&sb, 24);
        if word(&sb, 56) != 0xef53
            || log > 2
            || long(&sb, 28) != log
            || long(&sb, 76) > 1
            || long(&sb, 96) & !2 != 0
            || long(&sb, 100) & !7 != 0
            || long(&sb, 92) & !0x3b != 0
        {
            return Err(bad());
        }
        let size = 1024 << log;
        let first = long(&sb, 20);
        let blocks = long(&sb, 4);
        let per = long(&sb, 32);
        let ipg = long(&sb, 40);
        let inode = if long(&sb, 76) == 0 {
            128
        } else {
            word(&sb, 88)
        };
        if first != usize::from(size == 1024)
            || blocks <= first
            || per == 0
            || per > 8 * size
            || ipg == 0
            || ipg > 8 * size
            || !inode.is_power_of_two()
            || !(128..=size).contains(&inode)
            || long(&sb, 12) > blocks
            || long(&sb, 16) > long(&sb, 0)
        {
            return Err(bad());
        }
        let count = (blocks - first).div_ceil(per);
        let table = (inode * ipg).div_ceil(size);
        let meta = f.metadata()?;
        if count * ipg != long(&sb, 0)
            || count > 131072
            || table + 3 + (count * 32).div_ceil(size) > per
            || (meta.is_file() && blocks * size > meta.len() as usize)
        {
            return Err(bad());
        }
        Ok(Self {
            sb,
            size,
            blocks,
            held: layout::held(f, size, blocks)?,
            first,
            per,
            ipg,
            table,
            count,
            desc: 32,
            ratio: 1,
            seed: 0,
            unchecked: false,
            staged: BTreeMap::new(),
        })
    }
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
    fn commit(&self, f: &mut File, old: &[u8]) -> Result<()> {
        // Stage and validate backups before writing. Preserve the group
        // number and other local state in secondary superblocks.
        let mut copies = Vec::new();
        for g in 1..self.count {
            if !self.backup(g) {
                continue;
            }
            let offset = self.base(g) * self.size;
            let mut b = read(f, offset, 1024)?;
            if word(&b, 56) != 0xef53
                || b[4..8] != old[4..8]
                || b[20..44] != old[20..44]
                || word(&b, 90) != g & 65535
            {
                return Err(bad());
            }
            for r in [8..12, 48..56, 60..62, 64..72, 80..84, 104..200] {
                if old[r.clone()] != self.sb[r.clone()] {
                    b[r.clone()].copy_from_slice(&self.sb[r])
                }
            }
            copies.push((offset, b))
        }
        for (off, b) in copies {
            write(f, off, &b)?
        }
        write(f, 1024, &self.sb)?;
        f.sync_all()
    }
    fn descriptor(&self, f: &mut File, g: usize) -> Result<Vec<u8>> {
        let d = read(f, (self.first + 1) * self.size + g * 32, 32)?;
        let start = self.base(g);
        let end = (start + self.per).min(self.blocks);
        for pos in [0, 4, 8] {
            let b = long(&d, pos);
            if !(start..end).contains(&b) || pos == 8 && b + self.table > end {
                return Err(bad());
            }
        }
        Ok(d)
    }
}
