#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_ext2::{features, Apart, Erased, Format, Ground, Medium, Source, Stats, Undo};
use bu_opt::{Arg, Parsed, Spec};
use bu_uuid::Uuid;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Error, ErrorKind, IsTerminal, Result, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Path,
    process::ExitCode,
};

mod conf;
mod damaged;
mod extended;
mod settings;
use conf::Conf;
use settings::Settings;

const HELP: &str = "Usage: mke2fs [OPTIONS] DEVICE [SIZE]
Create an ext2, ext3, or ext4 filesystem on a block device or in an image file.
An image that does not exist is made when SIZE is given.
  -t TYPE     Make ext2, ext3, or ext4, by /etc/mke2fs.conf
  -T LIST     Usage: small, floppy, news, largefile, and others of that file
  -b BYTES    Use blocks of this size, or of at least this size after a minus
  -C BYTES    Use clusters of this size, with -O bigalloc
  -c          Read every block first, and set bad ones aside; -cc writes as well
  -D          Accepted for direct transfers, which change nothing here
  -d DIR      Copy the files in DIR to the new filesystem
  -E LIST     Set extended options, such as stride=16 or nodiscard
  -e ACTION   On an error, continue, remount-ro, or panic
  -F          Do not ask before replacing what is there
  -G COUNT    Keep the tables of this many groups together
  -g BLOCKS   Put this many blocks in a group
  -I BYTES    Set the inode size
  -i BYTES    Make one inode for this many bytes
  -J LIST     Add a journal: size=N MiB, location=N, or device=NAME
  -j          Add a journal
  -L LABEL    Store up to 16 bytes of the volume name
  -l FILE     Set the blocks aside that FILE lists as bad
  -M DIR      Record DIR as the last mount point
  -m PERCENT  Reserve this share of blocks (default 5)
  -N COUNT    Request this many inodes, rounded up by group
  -n          Show the layout without writing
  -O LIST     Add features, or remove them after a caret
  -o SYSTEM   Record linux, hurd, freebsd, or lites as the creator
  -q          Suppress progress output
  -S          Write superblocks and group descriptors alone
  -U UUID     Use this UUID, or random, time, or clear
  -v          Show more of the layout
  -z FILE     Keep what is overwritten in FILE, for e2undo
  --help      Show this guide
  -V, --version  Show the package version
";
const OPTIONS: &[Spec] = &[
    Spec::new("b", Some('b'), Arg::Required),
    Spec::new("C", Some('C'), Arg::Required),
    Spec::new("c", Some('c'), Arg::Flag),
    Spec::new("D", Some('D'), Arg::Flag),
    Spec::new("d", Some('d'), Arg::Required),
    Spec::new("E", Some('E'), Arg::Required),
    Spec::new("e", Some('e'), Arg::Required),
    Spec::new("F", Some('F'), Arg::Flag),
    Spec::new("G", Some('G'), Arg::Required),
    Spec::new("g", Some('g'), Arg::Required),
    Spec::new("I", Some('I'), Arg::Required),
    Spec::new("i", Some('i'), Arg::Required),
    Spec::new("J", Some('J'), Arg::Required),
    Spec::new("j", Some('j'), Arg::Flag),
    Spec::new("L", Some('L'), Arg::Required),
    Spec::new("l", Some('l'), Arg::Required),
    Spec::new("M", Some('M'), Arg::Required),
    Spec::new("m", Some('m'), Arg::Required),
    Spec::new("N", Some('N'), Arg::Required),
    Spec::new("n", Some('n'), Arg::Flag),
    Spec::new("O", Some('O'), Arg::Required),
    Spec::new("o", Some('o'), Arg::Required),
    Spec::new("q", Some('q'), Arg::Flag),
    Spec::new("R", Some('R'), Arg::Required),
    Spec::new("r", Some('r'), Arg::Required),
    Spec::new("S", Some('S'), Arg::Flag),
    Spec::new("T", Some('T'), Arg::Required),
    Spec::new("t", Some('t'), Arg::Required),
    Spec::new("U", Some('U'), Arg::Required),
    Spec::new("v", Some('v'), Arg::Flag),
    Spec::new("z", Some('z'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
/// The systems that a superblock names as its creator, by number.
const CREATORS: [&str; 5] = ["Linux", "Hurd", "Masix", "FreeBSD", "Lites"];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args(env!("CARGO_PKG_VERSION"), argv)
}
pub fn run_with_args(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_type(None, version, argv)
}
/// Run as a program that makes one type, unless -t names another.
pub fn run_type(
    kind: Option<&str>,
    version: &str,
    mut argv: impl Iterator<Item = OsString>,
) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("mke2fs");
    let diag = Diagnostics(name);
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    if parsed.options.iter().any(|o| o.name == "version") {
        return diag.version(version, 0);
    }
    if parsed.options.iter().any(|o| o.name == "help") {
        return diag.help(HELP, 0);
    }
    let mut out = bu_sys::stdout();
    let result = Settings::parse(name, &parsed, kind).and_then(|settings| {
        let done = run(name, &parsed, settings, &mut out);
        // What was said so far comes before the error.
        out.flush().and(done)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        // The original has these without its name in front.
        Err(e) if e.kind() == ErrorKind::InvalidData => {
            let _ = writeln!(io::stderr(), "{e}");
            ExitCode::from(1)
        }
        Err(e) if e.kind() == ErrorKind::Interrupted => ExitCode::from(1),
        Err(e) => diag.error(bu_diag::file_error(&e), 1),
    }
}

/// An error in words that go to the terminal as they are.
fn plain(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, text.into())
}
/// The end after everything there is to say was said.
fn stopped() -> Error {
    ErrorKind::Interrupted.into()
}

/// A number of blocks, or of bytes when a unit follows it.
fn length(s: &str, block: usize) -> Option<usize> {
    let (digits, unit) = match s.as_bytes().last()?.to_ascii_lowercase() {
        b'k' => (&s[..s.len() - 1], 1 << 10),
        b'm' => (&s[..s.len() - 1], 1 << 20),
        b'g' => (&s[..s.len() - 1], 1 << 30),
        b't' => (&s[..s.len() - 1], 1 << 40),
        b's' => (&s[..s.len() - 1], 512),
        _ => (s, block),
    };
    digits.parse::<usize>().ok()?.checked_mul(unit)
}

fn random_uuid() -> Result<Uuid> {
    let mut random = [0; 16];
    if bu_sys::random_bytes(&mut random)? != 16 {
        return Err(Error::other("short random read"));
    }
    Ok(Uuid::v4(random))
}

/// Ask whether to go on. After a delay that mke2fs.conf sets, no answer is a yes.
fn proceed(out: &mut impl Write, conf: &Conf) -> Result<()> {
    write!(out, "Proceed anyway? (y,N) ")?;
    out.flush()?;
    let delay = conf.delay()?;
    let input = io::stdin();
    if delay > 0 && !bu_sys::terminal::poll_inputs(&[input.as_fd()], delay)?[0] {
        writeln!(out)?;
        return Ok(());
    }
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    if matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
        return Ok(());
    }
    writeln!(out)?;
    Err(stopped())
}

/// The device or the image, and how large it is to be.
struct Target<'a> {
    path: &'a OsStr,
    /// Whether this run makes the file.
    fresh: bool,
    asked: Option<usize>,
}
impl<'a> Target<'a> {
    fn find(name: &str, p: &Parsed<'a>, unit: usize) -> Result<Self> {
        let (path, size) = match p.operands.as_slice() {
            [path] => (*path, None),
            [path, size, ..] => (*path, Some(*size)),
            [] => return Err(Error::other("missing image")),
        };
        let shown = path.to_string_lossy();
        let asked = match size {
            None => None,
            Some(text) => {
                let size = text.to_str().and_then(|text| length(text, unit));
                Some(size.filter(|&n| n > 0).ok_or_else(|| {
                    let text = text.to_string_lossy();
                    plain(format!(
                        "{name}: invalid blocks '{text}' on device '{shown}'"
                    ))
                })?)
            }
        };
        if p.operands.len() > 2 {
            return Err(Error::other("extra operand"));
        }
        let fresh = matches!(std::fs::symlink_metadata(path),
            Err(e) if e.kind() == ErrorKind::NotFound);
        if fresh && asked.is_none() {
            let text = "does not exist and no size was specified.";
            return Err(plain(format!("The file {shown} {text}")));
        }
        Ok(Self { path, fresh, asked })
    }
}

fn run<'a>(
    name: &str,
    p: &Parsed<'a>,
    mut settings: Settings<'a>,
    out: &mut impl Write,
) -> Result<()> {
    let has = |key: &str| p.options.iter().any(|o| o.name == key);
    let (quiet, dry, verbose, force) = (has("q"), has("n"), has("v"), has("F"));
    let conf = Conf::read()?;
    if !quiet {
        writeln!(bu_sys::messages(), "mke2fs 1.47.2 (1-Jan-2025)")?;
    }
    let target = Target::find(name, p, settings.unit())?;
    let mut apart = settings.apart(out, quiet)?;
    let image = Path::new(target.path);
    let known = std::fs::metadata(image).ok();
    let mut source = settings.source(known.map(|meta| (meta.dev(), meta.ino())))?;
    if target.fresh {
        if dry {
            // The reference makes no file for a trial either, and then has
            // nothing to look at (case dry-absent).
            return Err(Error::other(
                "No such file or directory while trying to determine hardware sector size",
            ));
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(image)?;
        if !quiet {
            let line = [b"Creating regular file ", target.path.as_bytes(), b"\n"];
            out.write_all(&line.concat())?;
        }
    }
    if !dry && bu_probe::refuse_in_use(None, image, "will not make a filesystem here!")? {
        return Err(stopped());
    }
    let mut file = bu_probe::image(image, !dry)?;
    if let Some(apart) = &apart {
        if apart.is_on(&file)? {
            return Err(Error::other(
                "the journal device is the device of the filesystem itself",
            ));
        }
    }
    if !dry {
        file = bu_ext2::writable(file)?;
    }
    let there = bu_probe::size(&file)? as usize;
    let start = settings.offset();
    let rest = there.saturating_sub(start);
    let bytes = target.asked.unwrap_or(rest);
    if bytes > rest && !file.metadata()?.is_file() {
        return Err(Error::other("the size is larger than the device"));
    }
    let asks = !target.fresh && io::stdin().is_terminal();
    if asks {
        // Whatever starts with the disk can reach past the offset.
        let mut known = bu_ext2::contents(out, &mut file, 0, target.path)?;
        if start > 0 {
            known |= bu_ext2::contents(out, &mut file, start, target.path)?;
        }
        if known && !force {
            proceed(out, &conf)?;
        }
    }
    settings.choose(target.path, conf, bytes, out, force)?;
    let sector = bu_probe::sector(&file)? as usize;
    let mut format = settings.format((target.asked, there), sector, quiet, out, force)?;
    let looked = start;
    let start = settings.offset();
    // The type can have an offset of its own.
    if asks && start != looked && bu_ext2::contents(out, &mut file, start, target.path)? && !force {
        proceed(out, &settings.conf)?;
    }
    // Work the layout out first, so that a bad one changes nothing.
    let discard = settings.discard()?;
    let lay_out = |format: &Format<'a>| {
        format.clone().plan().map_err(|e| match e.kind() {
            ErrorKind::StorageFull => {
                let device = target.path.to_string_lossy();
                plain(format!("{device}: {e} while setting up superblock"))
            }
            _ => e,
        })
    };
    let listed = settings.damaged.map(damaged::listed).transpose()?;
    let mut bad = listed.unwrap_or_default();
    let mut plan = lay_out(&format)?;
    let stats = plan.stats();
    // A journal that another filesystem uses stays with that. The one that this takes the
    // place of is none.
    if let Some(apart) = &apart {
        let mut old = [0; 1024];
        if !target.fresh && start.saturating_add(2048) <= there {
            std::os::unix::fs::FileExt::read_exact_at(&file, &mut old, start as u64 + 1024)?;
        }
        let is_old = old[56..58] == [0x53, 0xef];
        let user = if is_old { &old[104..120] } else { &[] };
        let user = user.try_into().unwrap_or(format.uuid.0);
        apart.check_for(&user)?;
    }
    if let Some(source) = source.as_mut().filter(|_| !plan.is_journal()) {
        source.plain |= settings.is_plain();
        plan.fill(source)?;
    }
    if stats.small {
        writeln!(bu_sys::messages(), "\nFilesystem too small for a journal")?;
    }
    // Files go elsewhere when a block is set aside.
    let again = |format: &Format<'a>| {
        let mut plan = lay_out(format)?;
        if let Some(source) = &source {
            plan.fill(source)?;
        }
        Ok::<_, Error>(plan)
    };
    if !bad.is_empty() && !plan.is_journal() {
        bad = damaged::usable(bad, &plan)?;
        format.damaged.clone_from(&bad);
        plan = again(&format)?;
    }
    if dry {
        describe(out, &stats, &format, verbose)?;
        return Ok(());
    }
    // The blocks that a last group is too small for are not part of the file.
    let whole = stats.blocks * format.size;
    let end = start
        .checked_add(whole)
        .ok_or_else(|| Error::other(format!("the offset {start} is past the end of the device")))?;
    // The question and the scan take time, in which the image can be mounted. A device is claimed
    // since it was opened.
    let is_free = || match bu_probe::image_in_use(&file)? {
        None => Ok(()),
        Some(how) => Err(plain(format!(
            "{} {}; will not make a filesystem here!",
            target.path.to_string_lossy(),
            how.text()
        ))),
    };
    // Blocks that are damaged change the layout, which is known before anything is discarded.
    if settings.scans > 0 {
        let writes = settings.scans > 1;
        if writes && (settings.undo.is_some() || settings.undo_folder()?.1) {
            return Err(Error::other(
                "-cc writes over what an undo file is to keep; use -c with it",
            ));
        }
        let blocks = end.min(there).saturating_sub(start) / format.size;
        let first: Option<&dyn Fn() -> Result<()>> = if writes { Some(&is_free) } else { None };
        let found = damaged::sought(&file, start, (format.size, blocks), first, quiet)?;
        if !found.is_empty() && plan.is_journal() {
            return Err(Error::other("a journal device cannot have bad blocks"));
        }
        if !found.is_empty() {
            bad.extend(found);
            format.damaged = damaged::usable(bad, &plan)?;
            let new = again(&format)?;
            if format.only {
                damaged::stay(&plan, &new)?;
            }
            plan = new;
        }
    }
    for at in plan.damaged_copies() {
        writeln!(
            bu_sys::messages(),
            "Warning: the backup superblock/group descriptors at block {at} contain\n\tbad \
             blocks.\n"
        )?;
    }
    let stats = plan.stats();
    if stats.crowded {
        return Err(plain("\nTotal journal size too big for filesystem."));
    }
    is_free()?;
    if end > there {
        // If the image cannot grow, the undo file of the time before stays.
        file.set_len(end as u64)?;
        file.set_len(there as u64)?;
    }
    let mut log = undo(&settings, (target.path, start), target.fresh, out)?;
    if end > there {
        file.set_len(end as u64)?;
    }
    let mut medium = if target.fresh {
        Medium::Fresh
    } else {
        Medium::Used
    };
    // What a log keeps is gone when it is discarded first.
    if discard && !target.fresh && !format.only && log.is_none() {
        let erased = bu_ext2::erase(&file, start, whole)?;
        if !quiet {
            let result = match &erased {
                Erased::Failed(e) => format!("failed - {}", bu_diag::file_error(e)),
                _ => format!("done{:28}", ""),
            };
            progress(out, "Discarding device blocks", stats.blocks, &result)?;
        }
        if matches!(erased, Erased::Zeros) {
            medium = Medium::Erased;
            if verbose {
                let text = "Discard succeeded and will return 0s - skipping inode table wipe";
                writeln!(out, "{text}")?;
            }
        }
    }
    if settings.is_zeroed() {
        medium = Medium::Erased;
    }
    if !quiet {
        describe(out, &stats, &format, verbose)?;
        out.flush()?;
    }
    const LAST: &str = "Writing superblocks and filesystem accounting information";
    if !quiet && plan.is_journal() {
        let width = stats.blocks.to_string().len();
        let count = format!("{:>width$}/{}", 1024, stats.blocks);
        let back = "\x08".repeat(count.len());
        let blank = " ".repeat(count.len());
        writeln!(out, "Zeroing journal device: {count}{back}{blank}{back}")?;
    } else if !quiet {
        let done = format!("done{:28}", "");
        let tables = "Allocating group tables";
        if plan.is_packed() {
            writeln!(out, "{tables}: {done}")?;
        } else {
            progress(out, tables, stats.groups, &done)?;
        }
    }
    if format.only {
        let device = target.path.to_string_lossy();
        writeln!(
            bu_sys::messages(),
            "{device} may be further corrupted by superblock rewrite"
        )?;
        if !quiet && stats.journal > 0 {
            writeln!(out, "Skipping journal creation in super-only mode")?;
        }
    } else if !quiet && !plan.is_journal() {
        let done = format!("done{:28}", "");
        progress(out, "Writing inode tables", stats.groups, &done)?;
        if stats.journal > 0 {
            writeln!(out, "Creating journal ({} blocks): done", stats.journal)?;
        }
        if let Some(device) = settings.device() {
            writeln!(out, "Adding journal to device {device}: done")?;
        }
        if format.incompat & features::MMP != 0 {
            let text = "Multiple mount protection is enabled with update interval";
            writeln!(out, "{text} {} seconds.", format.seconds())?;
        }
        if source.is_some() {
            writeln!(out, "Copying files into the device: done")?;
        }
    }
    let shorter = plan.write(Ground {
        file: &mut file,
        start,
        medium,
        log: log.as_mut(),
    })?;
    if let Some(log) = log {
        log.finish(&mut file)?;
    }
    // Whoever comes too early for this finds a journal that is not the one of the volume.
    if let Some(apart) = &mut apart {
        apart.set_users(&[format.uuid.0])?;
    }
    for path in &shorter {
        let text = "the file got shorter while it was copied";
        writeln!(bu_sys::messages(), "{name}: {}: {text}", path.display())?;
    }
    if !quiet && !plan.is_journal() {
        progress(out, LAST, stats.groups, "done\n")?;
        if format.checks && std::env::var_os("MKE2FS_SKIP_CHECK_MSG").is_none() {
            writeln!(
                out,
                "This filesystem will be automatically checked every {} mounts or\n180 days, \
                 whichever comes first.  Use tune2fs -c or -i to override.",
                format.mounts()
            )?;
        }
    }
    if !shorter.is_empty() {
        return Err(stopped());
    }
    Ok(())
}

/// Begin the file of -z, or the one that mke2fs.conf asks for.
fn undo(
    settings: &Settings<'_>,
    disk: (&OsStr, usize),
    fresh: bool,
    out: &mut impl Write,
) -> Result<Option<Undo>> {
    let (folder, force) = settings.undo_folder()?;
    let log = settings.undo.unwrap_or_default();
    let is_none = |folder: Option<&OsStr>| folder == Some(OsStr::new("none"));
    let folder = folder.map(OsStr::new);
    let named = std::env::var_os("E2FSPROGS_UNDO_DIR").filter(|named| !named.is_empty());
    let named = named.as_deref();
    // The folder of the environment comes before that of mke2fs.conf.
    let wanted = !log.is_empty() || !is_none(named.or(folder));
    if !wanted || settings.undo.is_none() && !force {
        return Ok(None);
    }
    match Undo::begin_new(log, folder, disk, out) {
        // Nobody asked for it this time, and there is nothing to lose.
        Err(e) if settings.undo.is_none() && fresh => {
            writeln!(bu_sys::messages(), "Warning: no undo file: {e}")?;
            Ok(None)
        }
        log => log.map(Some),
    }
}

/// A count that ran from nothing to its end, as the reference leaves it behind.
fn progress(out: &mut impl Write, what: &str, most: usize, result: &str) -> Result<()> {
    let width = most.to_string().len();
    let count = format!("{:>width$}/{most}", 0);
    let back = "\x08".repeat(count.len());
    let blank = " ".repeat(count.len());
    writeln!(out, "{what}: {count}{back}{blank}{back}{result}")
}

/// Tell what the new filesystem has.
fn describe(out: &mut impl Write, stats: &Stats, f: &Format<'_>, verbose: bool) -> Result<()> {
    if verbose {
        out.write_all(&[b"Filesystem label=", f.label, b"\n"].concat())?;
        let log = f.size.trailing_zeros() - 10;
        let [unit, units] = match f.restrict & features::CLUSTERS {
            0 => ["Fragment", "fragments"],
            _ => ["Cluster", "clusters"],
        };
        let system = CREATORS.get(f.creator).copied().unwrap_or("(unknown os)");
        writeln!(
            out,
            "OS type: {system}\nBlock size={0} (log={log})\n{unit} size={3} (log={4})\nStride={1} blocks, Stripe width={2} blocks",
            f.size, f.stride, f.stripe, f.size * f.cluster, log + f.cluster.trailing_zeros()
        )?;
        writeln!(
            out,
            "{} inodes, {} blocks\n{} blocks ({:.2}%) reserved for the super user\nFirst data block={}",
            stats.inodes,
            stats.blocks,
            stats.reserved,
            100. * stats.reserved as f64 / stats.blocks as f64,
            stats.first,
        )?;
        if f.owner != (0, 0) {
            writeln!(out, "Root directory owner={}:{}", f.owner.0, f.owner.1)?;
        }
        if let Some(most) = stats.most {
            writeln!(out, "Maximum filesystem blocks={most}")?;
        }
        writeln!(
            out,
            "{} block group{}\n{3} blocks per group, {4} {units} per group\n{} inodes per group",
            stats.groups,
            if stats.groups < 2 { "" } else { "s" },
            stats.inodes / stats.groups.max(1),
            stats.per,
            stats.per / f.cluster,
        )?;
    } else {
        writeln!(
            out,
            "Creating filesystem with {} {}k blocks and {} inodes",
            stats.blocks,
            f.size / 1024,
            stats.inodes
        )?;
    }
    if stats.groups == 0
        || stats.groups > 1 && (f.compat & features::SPARSE_2 != 0 || !stats.backups.is_empty())
    {
        if f.uuid.0 != [0; 16] {
            writeln!(out, "Filesystem UUID: {}", f.uuid)?;
        }
        write!(out, "Superblock backups stored on blocks: ")?;
        let mut column = usize::MAX;
        for (i, block) in stats.backups.iter().enumerate() {
            let text = block.to_string();
            if i > 0 {
                write!(out, ", ")?;
            }
            if column > 78 - text.len() {
                write!(out, "\n\t")?;
                column = 8;
            }
            write!(out, "{text}")?;
            column += text.len() + 2;
        }
        writeln!(out)?;
    }
    writeln!(out)
}

/// The journal on the device of the filesystem itself, by each name that it can have, and
/// clusters that nothing mounts.
#[test]
fn what_cannot_be_is_refused_before_it_is_written() {
    let top = std::env::temp_dir().join(format!("mke2fs-refused-{}", std::process::id()));
    std::fs::create_dir(&top).unwrap();
    let place = |name: &str| top.join(name).into_os_string().into_string().unwrap();
    let make = |args: &[&str]| {
        let args = ["mke2fs", "-q", "-F", "-b", "1024"].iter().chain(args);
        run_with_args("", args.map(OsString::from))
    };
    let (log, link, other) = (place("log"), place("link"), place("other"));
    let soft = place("soft");
    make(&["-O", "journal_dev", &log, "2M"]);
    std::fs::hard_link(&log, &link).unwrap();
    std::os::unix::fs::symlink("log", &soft).unwrap();
    let before = std::fs::read(&log).unwrap();
    assert!(before.len() == 2 << 20 && before[1024 + 56..][..2] == [0x53, 0xef]);
    let device = format!("device={log}");
    for name in [&log, &link, &soft] {
        make(&["-J", &device, name, "2M"]);
        assert!(std::fs::read(&log).unwrap() == before, "{name}");
    }
    std::fs::write(&other, vec![7; 2 << 20]).unwrap();
    make(&["-O", "bigalloc,extent", "-C", "512M", &other]);
    assert!(std::fs::read(&other).unwrap().iter().all(|&b| b == 7));
    // What is to be rescued is not written over by a test, and the size of a short image is no fault.
    make(&["-S", "-cc", &other]);
    assert!(std::fs::read(&other).unwrap().iter().all(|&b| b == 7));
    let short = place("short");
    std::fs::write(&short, [7; 4096]).unwrap();
    make(&["-c", "-E", "offset=1048576", &short, "2M"]);
    let made = std::fs::read(&short).unwrap();
    assert_eq!(made[(1 << 20) + 1024 + 56..][..2], [0x53, 0xef]);
    // Another device can have it.
    make(&["-J", &device, &other]);
    let made = std::fs::read(&other).unwrap();
    assert_eq!(made[1024 + 0xd0..][..16], before[1024 + 104..][..16]);
    assert!(std::fs::read(&log).unwrap() != before);
    std::fs::remove_dir_all(&top).unwrap();
}
