#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_human::{BlockSize, Display, Scale, Units};
use bu_mount::Mount;
use bu_nls::Numbers;
use bu_opt::{Arg, Spec};
use bu_quote::Style;
use bu_sys::FsStatus;
use std::{
    collections::{hash_map::Entry, HashMap, HashSet},
    env,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const DIAG: Diagnostics<'static> = Diagnostics("df");
const HELP: &str = "Usage: df [OPTION]... [FILE]...
Show the space on each mounted filesystem or the ones containing FILE.
  -a, --all                Include empty and duplicate filesystems
  -B, --block-size=SIZE    Report counts in units of SIZE
  -h, --human-readable     Choose binary units
  -H, --si                 Choose decimal units
  -k, -m                   Use 1024 or 1048576 byte units
  -i, --inodes             Show inode counts
  -l, --local              Omit remote mounts
  -P, --portability        Use the POSIX table
  -T, --print-type         Include filesystem types
  -t, --type=TYPE          Select one filesystem type (repeatable)
  -x, --exclude-type=TYPE  Omit this type (repeatable)
      --sync, --no-sync    Flush before measuring, or skip it (default)
      --total              Append totals across the selected mounts
      --output[=FIELDS]    Print all fields or a comma-separated list of
                           source,fstype,itotal,iused,iavail,ipcent,
                           size,used,avail,pcent,file,target
      --help, --version    Show usage or release
";
const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("block-size", None, Arg::Required),
    Spec::short_value("-B", 'B'),
    Spec::new("human-readable", Some('h'), Arg::Flag),
    Spec::new("si", Some('H'), Arg::Flag),
    Spec::new("inodes", Some('i'), Arg::Flag),
    Spec::new("-k", Some('k'), Arg::Flag),
    Spec::new("local", Some('l'), Arg::Flag),
    Spec::new("-m", Some('m'), Arg::Flag),
    Spec::new("no-sync", None, Arg::Flag),
    Spec::new("output", None, Arg::Optional),
    Spec::new("portability", Some('P'), Arg::Flag),
    Spec::new("sync", None, Arg::Flag),
    Spec::new("type", Some('t'), Arg::Required),
    Spec::new("print-type", Some('T'), Arg::Flag),
    Spec::new("total", None, Arg::Flag),
    Spec::new("exclude-type", Some('x'), Arg::Required),
    Spec::new("-v", Some('v'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const FIELDS: &[&str] = &[
    "source", "fstype", "itotal", "iused", "iavail", "ipcent", "size", "used", "avail", "pcent",
    "file", "target",
];

#[derive(Default)]
struct Settings {
    all: bool,
    local: bool,
    total: bool,
    sync: bool,
    portable: bool,
    inodes: bool,
    types: bool,
    include: HashSet<std::ffi::OsString>,
    exclude: HashSet<std::ffi::OsString>,
    custom: bool,
    /// The unit is a word such as MiB without a number, which the heading keeps.
    binary: bool,
    fields: Vec<&'static str>,
}

impl Settings {
    fn output(&mut self, fields: Option<&str>) -> Result<(), String> {
        self.custom = true;
        let list = fields.map_or_else(|| FIELDS.to_vec(), |s| s.split(',').collect());
        for name in list {
            let Some(&field) = FIELDS.iter().find(|&&f| f == name) else {
                return Err(format!(
                    "option --output: field {} unknown",
                    Style::Locale.quote(name)
                ));
            };
            if self.fields.contains(&field) {
                return Err(format!(
                    "option --output: field {} used more than once",
                    Style::Locale.quote(field)
                ));
            }
            self.fields.push(field);
        }
        Ok(())
    }
    /// --output decides about the columns alone.
    fn conflict(&self) -> Option<String> {
        let used = [(self.inodes, 'i'), (self.portable, 'P'), (self.types, 'T')];
        let (_, flag) = used.into_iter().find(|(used, _)| *used && self.custom)?;
        Some(format!("options -{flag} and --output are mutually exclusive"))
    }
    fn columns(&mut self) {
        if self.fields.is_empty() {
            self.fields.push("source");
            if self.types {
                self.fields.push("fstype");
            }
            if self.inodes {
                self.fields.extend_from_slice(&FIELDS[2..6]);
            } else {
                self.fields.extend_from_slice(&FIELDS[6..10]);
            }
            self.fields.push("target");
        }
    }
    fn selected(&self, m: &Mount) -> bool {
        (self.include.is_empty() || self.include.contains(&m.kind))
            && !self.exclude.contains(&m.kind)
            && !(self.local
                && (m.source.as_encoded_bytes().contains(&b':')
                    || m.source.as_encoded_bytes().starts_with(b"//")))
    }
    fn headers(&self, unit: &BlockSize) -> Vec<String> {
        self.fields
            .iter()
            .map(|&field| {
                match field {
                    "source" => "Filesystem",
                    "fstype" => "Type",
                    "itotal" => "Inodes",
                    "iused" => "IUsed",
                    "iavail" => "IFree",
                    "ipcent" => "IUse%",
                    "size" => {
                        return match unit {
                            BlockSize::Human(_) => "Size".into(),
                            BlockSize::Fixed(n, _) if self.portable => format!("{n}-blocks"),
                            BlockSize::Fixed(n, _) => {
                                // The units that divide the size more often name it.
                                let times = |base: u128| {
                                    let rest = |n: &u128| Some(n / base).filter(|_| n % base == 0);
                                    std::iter::successors(Some(n.get()), rest).count()
                                };
                                let (scale, byte) = match times(1024) > times(1000) {
                                    true if self.binary => (Scale::Iec, "iB"),
                                    true => (Scale::Iec, ""),
                                    false => (Scale::Si, "B"),
                                };
                                let size = scale.format(n.get()).replace(".0", "");
                                format!("{size}{byte}-blocks")
                            }
                        }
                    }
                    "used" => "Used",
                    "avail" if self.custom || matches!(unit, BlockSize::Human(_)) => "Avail",
                    "avail" => "Available",
                    "pcent" if self.portable && !matches!(unit, BlockSize::Human(_)) => "Capacity",
                    "pcent" => "Use%",
                    "file" => "File",
                    "target" => "Mounted on",
                    _ => unreachable!(),
                }
                .to_owned()
            })
            .collect()
    }
}

// Sum unrounded byte counts, even across mounts with different fragment sizes.
// Reserved blocks reduce the space available to ordinary users.
#[derive(Default)]
struct Counts {
    size: u128,
    used: u128,
    avail: u128,
    files: u128,
    allocated: u128,
    free: u128,
}
impl Counts {
    fn add(&mut self, s: &FsStatus) {
        let scale = if s.f_frsize > 0 {
            s.f_frsize
        } else {
            s.f_bsize.max(1)
        } as u128;
        self.size += u128::from(s.f_blocks) * scale;
        self.used += u128::from(s.f_blocks.saturating_sub(s.f_bfree)) * scale;
        self.avail += u128::from(s.f_bavail) * scale;
        self.files += u128::from(s.f_files);
        self.allocated += u128::from(s.f_files.saturating_sub(s.f_ffree));
        self.free += u128::from(s.f_ffree);
    }
    fn row(
        &self,
        settings: &Settings,
        unit: &Units,
        numbers: &Numbers,
        mount: &Mount,
        file: &std::ffi::OsStr,
    ) -> Vec<std::ffi::OsString> {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let size = |bytes| OsString::from_vec(unit.format(bytes, numbers));
        let inode = |count| OsString::from_vec(unit.count(count, numbers));
        settings
            .fields
            .iter()
            .map(|&field| match field {
                "source" => mount.source.clone(),
                "fstype" => mount.kind.clone(),
                "target" => mount.target.clone(),
                "file" => file.to_owned(),
                "size" => size(self.size),
                "used" => size(self.used),
                "avail" => size(self.avail),
                "pcent" => percent(self.used, self.used + self.avail).into(),
                "itotal" => inode(self.files),
                "iused" => inode(self.allocated),
                "iavail" => inode(self.free),
                "ipcent" => percent(self.allocated, self.files).into(),
                _ => unreachable!(),
            })
            .collect()
    }
}
/// What takes the place of the figures of a mount that nobody can look at.
fn blank(fields: &[&str], row: &mut [std::ffi::OsString]) {
    for (field, cell) in fields.iter().zip(row) {
        if !matches!(*field, "source" | "target" | "file") {
            *cell = "-".into();
        }
    }
}
/// Which mounts nobody can reach, by the parents that the system names. A mount is lost
/// below one on its own root. So is all that is mounted in a mount whose mount point is
/// below a later one, or below one on a directory above it, in the same parent. The root
/// of the tree may name itself as its parent (proc_pid_mountinfo(5)). It covers nothing.
fn covered(mounts: &[Mount]) -> Vec<bool> {
    use std::collections::HashMap;
    let above = |m: &Mount| m.parent.filter(|_| m.parent != m.id);
    // The first and the last mount on a directory in one parent.
    let mut places: HashMap<_, (usize, usize)> = HashMap::new();
    let mut numbers = HashMap::new();
    for (i, m) in mounts.iter().enumerate() {
        if let Some(parent) = above(m) {
            let place = (parent, Path::new(&m.target));
            places.entry(place).or_insert((i, i)).1 = i;
        }
        if let Some(id) = m.id {
            numbers.entry(id).or_insert(i);
        }
    }
    let beside = |i: usize| {
        let Some(parent) = above(&mounts[i]) else { return false };
        let mut above = Path::new(&mounts[i].target).ancestors();
        let here = above.next().and_then(|at| places.get(&(parent, at)));
        here.is_some_and(|&(_, last)| last > i) || above.any(|at| places.contains_key(&(parent, at)))
    };
    let beside: Vec<_> = (0..mounts.len()).map(beside).collect();
    let covered = |i: usize| {
        let parents = std::iter::successors(Some(i), |&at| {
            above(&mounts[at]).and_then(|parent| numbers.get(&parent).copied())
        });
        let on_root = mounts[i].id.and_then(|id| places.get(&(id, Path::new(&mounts[i].target))));
        on_root.is_some_and(|&place| place != (i, i))
            || parents.take(mounts.len()).any(|at| beside[at])
    };
    (0..mounts.len()).map(covered).collect()
}

#[test]
fn a_mount_below_another_is_covered() {
    // x on /c, w on /c/s in it, y on /c over both, and v on /c/s in y. A later q on /e
    // hides p on /e/f.
    let table = b"1 0 0:1 / / rw - ext4 r rw
2 1 0:2 / /c rw - tmpfs x rw
3 2 0:3 / /c/s rw - tmpfs w rw
4 2 0:4 / /c rw - tmpfs y rw
5 4 0:5 / /c/s rw - tmpfs v rw
6 1 0:6 / /cd rw - tmpfs z rw
7 1 0:7 / /e/f rw - tmpfs p rw
8 1 0:8 / /e rw - tmpfs q rw
";
    let mounts = bu_mount::parse(table, true).unwrap();
    let covered = covered(&mounts);
    let shown = mounts.iter().zip(covered).filter(|(_, covered)| !covered);
    let shown: Vec<_> = shown.map(|(m, _)| m.source.to_str().unwrap()).collect();
    assert_eq!(shown, ["r", "y", "v", "z", "q"]);
}

#[test]
fn a_root_that_is_its_own_parent_covers_nothing() {
    let table = b"0 0 0:2 / / rw - breenfs none rw\n1 0 0:3 / /home rw - breenfs none rw\n";
    assert_eq!(covered(&bu_mount::parse(table, true).unwrap()), [false, false]);
}

fn percent(used: u128, total: u128) -> String {
    if total == 0 {
        "-".into()
    } else {
        format!("{}%", (used * 100).div_ceil(total))
    }
}

fn width(s: &std::ffi::OsStr) -> usize {
    use bu_bytes::ByteSlice;
    if s.is_ascii() {
        return s.len();
    }
    s.as_encoded_bytes()
        .units()
        .map(|u| {
            u.scalar()
                .map_or(1, |c| bu_locale::wcwidth(c).max(0) as usize)
        })
        .sum()
}
fn table(
    out: &mut impl Write,
    fields: &[&str],
    rows: &mut [Vec<std::ffi::OsString>],
) -> io::Result<()> {
    // A line break in a name would look like the end of a row.
    for cell in rows.iter_mut().flatten() {
        let bytes = cell.as_encoded_bytes();
        if bytes.iter().any(u8::is_ascii_control) {
            let shown = bytes.iter().map(|b| if b.is_ascii_control() { b'?' } else { *b });
            *cell = std::os::unix::ffi::OsStringExt::from_vec(shown.collect());
        }
    }
    let widths: Vec<_> = (0..fields.len())
        .map(|i| {
            rows.iter()
                .map(|r| width(&r[i]))
                .max()
                .unwrap_or(0)
                .max(match fields[i] {
                    "source" => 14,
                    "size" | "used" | "avail" => 5,
                    _ => 0,
                })
        })
        .collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                write!(out, " ")?;
            }
            let padding = widths[i] - width(cell);
            if matches!(fields[i], "source" | "fstype" | "file" | "target") {
                out.write_all(cell.as_encoded_bytes())?;
                if i + 1 < fields.len() {
                    write!(out, "{:padding$}", "")?;
                }
            } else {
                write!(out, "{:padding$}", "")?;
                out.write_all(cell.as_encoded_bytes())?;
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

fn find_mount<'a>(mounts: &'a [Mount], covered: &[bool], path: &Path) -> io::Result<&'a Mount> {
    let resolved = path.canonicalize()?;
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    let _ = covered;
    if let Some(device) = mounts.iter().find(|m| Path::new(&m.source) == resolved) {
        return Ok(device);
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    {
        let target = bu_sys::mount_target(&resolved)?;
        mounts
            .iter()
            .find(|m| m.target == target)
            .ok_or_else(|| io::Error::other("no matching mount"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    mounts
        .iter()
        .zip(covered)
        .filter(|(m, covered)| !**covered && resolved.starts_with(&m.target))
        .map(|(m, _)| m)
        .max_by_key(|m| m.target.len())
        .ok_or_else(|| io::Error::other("no matching mount"))
}

/// What two mounts of one filesystem have in common.
fn identity(target: impl AsRef<Path>, stat: &FsStatus) -> Result<u64, [i32; 2]> {
    use std::os::unix::fs::MetadataExt;
    // Binds have distinct statfs IDs but share the writer's native device.
    // Retain mount identity if only statfs was accessible.
    std::fs::metadata(target)
        .map(|m| m.dev())
        .map_err(|_| stat.f_fsid)
}

#[test]
fn bind_mounts_share_capacity() {
    let mut stat = FsStatus {
        f_fsid: [1, 0],
        ..FsStatus::default()
    };
    let first = identity(".", &stat);
    stat.f_fsid = [2, 0];
    assert_eq!(identity("src", &stat), first);
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return DIAG.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return DIAG.usage(e, 1),
    };
    let mut settings = Settings::default();
    let mut requested = None;
    for opt in parsed.options {
        let arg = opt.value.and_then(|s| s.to_str());
        if opt.name == "output" && opt.value.is_some() && arg.is_none() {
            return DIAG.usage(
                format!(
                    "option --output: field {} unknown",
                    String::from_utf8(
                        Style::Locale.quote_bytes(opt.value.unwrap().as_encoded_bytes())
                    )
                    .expect("locale quoting escapes invalid bytes")
                ),
                1,
            );
        }
        match opt.name {
            "help" => return DIAG.help(HELP, 0),
            "version" => return DIAG.version(env!("CARGO_PKG_VERSION"), 0),
            "all" => settings.all = true,
            "inodes" => settings.inodes = true,
            "total" => settings.total = true,
            "portability" => settings.portable = true,
            "local" => settings.local = true,
            "sync" => settings.sync = true,
            "no-sync" => settings.sync = false,
            "type" => {
                settings
                    .include
                    .insert(opt.value.unwrap_or_default().to_owned());
            }
            "exclude-type" => {
                settings
                    .exclude
                    .insert(opt.value.unwrap_or_default().to_owned());
            }
            "print-type" => settings.types = true,
            "block-size" | "-B" => {
                let option = if opt.name == "-B" {
                    "-B"
                } else {
                    "--block-size"
                };
                let word = opt.value.unwrap_or_default();
                settings.binary = word.to_str().filter(|word| {
                    word.ends_with("iB") && word.starts_with(|c: char| c.is_ascii_alphabetic())
                }).is_some();
                match bu_human::size(option, word) {
                    Ok(unit) => requested = Some(unit),
                    Err(e) => return DIAG.error(e, 1),
                }
            }
            "human-readable" => requested = Some(BlockSize::Human(Scale::Iec).into()),
            "si" => requested = Some(BlockSize::Human(Scale::Si).into()),
            "-k" => requested = bu_human::parse("1024").map(Units::from),
            "-m" => requested = bu_human::parse("1048576").map(Units::from),
            "output" => {
                settings.custom = true;
                let told = settings.conflict().map_or(Ok(()), Err);
                if let Err(e) = told.and_then(|()| settings.output(arg)) {
                    return DIAG.usage(e, 1);
                }
            }
            "-v" => {} // Accepted for compatibility with older df invocations.
            _ => unreachable!(),
        }
        if let Some(e) = settings.conflict() {
            return DIAG.usage(e, 1);
        }
    }
    settings.columns();
    if let Some(kind) = settings.include.intersection(&settings.exclude).next() {
        return DIAG.error(
            format!(
                "file system type {} both selected and excluded",
                String::from_utf8(Style::Locale.quote_bytes(kind.as_encoded_bytes()))
                    .expect("locale quoting escapes invalid bytes")
            ),
            1,
        );
    }
    let unit = requested.unwrap_or_else(|| {
        let vars: HashMap<_, _> = env::vars_os().collect();
        Display::Df.resolve(|k| {
            if settings.portable && k != "POSIXLY_CORRECT" {
                None
            } else {
                vars.get(std::ffi::OsStr::new(k)).and_then(|s| s.to_str())
            }
        })
    });
    let mounts = match bu_mount::mounts() {
        Ok(m) => m,
        Err(e) => return DIAG.error(format!("cannot read table of mounted file systems: {}", bu_diag::file_error(&e)), 1),
    };
    let numbers = unit.numbers();
    let mut status = 0;
    let mut rows = vec![settings
        .headers(&unit.size)
        .into_iter()
        .map(Into::into)
        .collect()];
    let mut total = Counts::default();
    let mut seen = HashMap::new();
    let mut selected = Vec::new();
    let covered = covered(&mounts);
    let explicit = !parsed.operands.is_empty();
    if explicit {
        for operand in parsed.operands {
            match find_mount(&mounts, &covered, Path::new(operand)) {
                Ok(m) => selected.push((m, false, operand)),
                Err(e) => {
                    DIAG.error(
                        format!(
                            "{}: {}",
                            bu_diag::input_name(operand),
                            bu_diag::file_error(&e)
                        ),
                        1,
                    );
                    status = 1;
                }
            }
        }
    } else {
        let all = mounts.iter().zip(&covered);
        selected.extend(all.map(|(m, covered)| (m, *covered, std::ffi::OsStr::new("-"))));
    }
    if settings.sync {
        bu_sys::sync_storage();
    }
    for (mount, covered, file) in selected {
        if !settings.selected(mount) {
            continue;
        }
        let stat = match covered {
            // The path leads to what covers it.
            true => Err(io::ErrorKind::NotFound.into()),
            false => bu_sys::statfs(Path::new(&mount.target)),
        };
        let stat = match stat {
            Ok(s) => s,
            Err(e)
                if !explicit
                    && matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) =>
            {
                if settings.all {
                    let mut row = Counts::default().row(&settings, &unit, &numbers, mount, file);
                    blank(&settings.fields, &mut row);
                    rows.push(row);
                } else if covered {
                    // What the path leads to takes this place among the rows.
                    if let Ok(there) = std::fs::metadata(&mount.target) {
                        use std::os::unix::fs::MetadataExt;
                        if let Entry::Vacant(place) = seen.entry(Ok(there.dev())) {
                            place.insert((rows.len(), [usize::MAX; 2]));
                            rows.push(vec![])
                        }
                    }
                }
                continue;
            }
            Err(e) => {
                DIAG.operand(&mount.target, bu_diag::file_error(&e));
                status = 1;
                continue;
            }
        };
        let mut counts = Counts::default();
        counts.add(&stat);
        let row = counts.row(&settings, &unit, &numbers, mount, file);
        if !explicit && !settings.all {
            if stat.f_blocks == 0 {
                continue;
            }
            // Of several mounts of one filesystem the first stands, until one has a shorter
            // path and shows a part of it whose own path is no longer.
            let lengths = [mount.target.len(), mount.root.len()];
            match seen.entry(identity(&mount.target, &stat)) {
                Entry::Vacant(place) => {
                    place.insert((rows.len(), lengths));
                }
                Entry::Occupied(mut place) => {
                    let (at, [target, root]) = *place.get();
                    if lengths[0] < target && lengths[1] <= root {
                        if rows[at].is_empty() {
                            total.add(&stat)
                        }
                        place.insert((at, lengths));
                        rows[at] = row;
                    }
                    continue;
                }
            }
        }
        rows.push(row);
        total.add(&stat);
    }
    rows.retain(|row| !row.is_empty());
    if rows.len() == 1 {
        if status == 0 {
            return DIAG.error("no file systems processed", 1);
        }
        return ExitCode::FAILURE;
    }
    if settings.total {
        let label = Mount {
            source: "total".into(),
            kind: "-".into(),
            target: if settings.fields.contains(&"source") {
                "-"
            } else {
                "total"
            }
            .into(),
            ..Mount::default()
        };
        rows.push(total.row(&settings, &unit, &numbers, &label, std::ffi::OsStr::new("-")));
    }
    DIAG.finish(
        bu_diag::stdout(|out| table(out, &settings.fields, &mut rows)),
        status,
    )
}
