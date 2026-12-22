//! fstrim(8): ask a mounted filesystem to discard its unused blocks with
//! FITRIM (Breenix need K38). Breenix lets only root ask and answers
//! EOPNOTSUPP until a filesystem implements trimming, which this reports as
//! the reference does for any filesystem without it.
//!
//! The messages and exit statuses follow util-linux 2.41.5's fstrim as
//! observed in the pinned capture image. With -a, -A, and -I the manual has
//! the reference skip devices that cannot discard; this reads no sysfs (which
//! Breenix lacks), so it skips what the tables show (no device, a pseudo
//! filesystem, read-only, X-fstrim.notrim) and reports a filesystem that
//! refuses FITRIM as the reference does when it tries one, without counting
//! it as a failure; --quiet-unsupported silences that.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_part::units;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    process::ExitCode,
};

const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("fstab", Some('A'), Arg::Flag),
    Spec::new("listed-in", Some('I'), Arg::Required),
    Spec::new("offset", Some('o'), Arg::Required),
    Spec::new("length", Some('l'), Arg::Required),
    Spec::new("minimum", Some('m'), Arg::Required),
    Spec::new("types", Some('t'), Arg::Required),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("quiet-unsupported", None, Arg::Flag),
    Spec::new("dry-run", Some('n'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

const HELP: &str = "Usage: fstrim [OPTION]... (DIRECTORY | -a | -A | -I FILES)
Tell a mounted filesystem to discard the blocks it is not using.
  -a, --all               every mounted filesystem on a device
  -A, --fstab             the mounted filesystems /etc/fstab names
  -I, --listed-in FILES   the first of these colon-separated tables that
                          has entries (fstab or mounts format)
  -t, --types LIST        only these types with -a, -A, or -I ('no' negates)
  -o, --offset BYTES      start this far into the filesystem
  -l, --length BYTES      search this many bytes for free blocks
  -m, --minimum BYTES     skip free runs shorter than this
  -n, --dry-run           do everything except the discard
  -v, --verbose           print how many bytes were discarded
      --quiet-unsupported say nothing when a filesystem cannot discard
  -h, --help              show this help and exit
  -V, --version           show the version and exit
BYTES take KiB, MiB, and larger suffixes (the iB may be left out) or KB,
MB, and larger.
";

const EBADF: i32 = 9;
const ENOTTY: i32 = 25;
const EROFS: i32 = 30;
const EOPNOTSUPP: i32 = 95;
/// statfs(2)'s ST_RDONLY in f_flags.
const READ_ONLY: i64 = 1;

#[derive(Clone, Copy)]
struct Range {
    offset: u64,
    length: u64,
    minimum: u64,
}

struct Settings {
    range: Range,
    verbose: bool,
    quiet: bool,
    dry: bool,
}

/// What one trim did, or why it did not.
enum Outcome {
    Trimmed(u64),
    Unsupported,
    Failed(String, Option<i32>),
}

fn trim(path: &Path, s: &Settings) -> Outcome {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => return Outcome::Failed(format!("cannot open: {}", bu_diag::file_error(&e)), e.raw_os_error()),
    };
    if s.dry {
        return Outcome::Trimmed(0);
    }
    match bu_sys::storage::trim(&file, s.range.offset, s.range.length, s.range.minimum) {
        Ok(n) => Outcome::Trimmed(n),
        Err(e) if matches!(e.raw_os_error(), Some(EOPNOTSUPP) | Some(ENOTTY)) => Outcome::Unsupported,
        Err(e) => Outcome::Failed(format!("FITRIM ioctl failed: {}", bu_diag::file_error(&e)), e.raw_os_error()),
    }
}

/// `NAME: 54.2 MiB (56810496 bytes) trimmed`, or `NAME: 0 B (dry run) trimmed`.
pub fn amount(bytes: u64, dry: bool) -> String {
    if dry {
        format!("{} (dry run) trimmed", units::long(0))
    } else {
        format!("{} ({bytes} bytes) trimmed", units::long(bytes))
    }
}

fn single(diag: &Diagnostics, path: &OsStr, s: &Settings) -> ExitCode {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"fstrim: stat of ");
            let _ = err.write_all(path.as_bytes());
            let _ = writeln!(err, " failed: {}", bu_diag::file_error(&e));
            return ExitCode::FAILURE;
        }
    };
    if !meta.is_dir() {
        return diag.plain_operand(path, "not a directory");
    }
    match trim(Path::new(path), s) {
        Outcome::Trimmed(n) => {
            if s.verbose || s.dry {
                let mut out = bu_sys::Stdout;
                let _ = out.write_all(path.as_bytes());
                let _ = writeln!(out, ": {}", amount(n, s.dry));
            }
            ExitCode::SUCCESS
        }
        Outcome::Unsupported if s.quiet => ExitCode::SUCCESS,
        Outcome::Unsupported => diag.plain_operand(path, "the discard operation is not supported"),
        Outcome::Failed(why, _) => diag.plain_operand(path, why),
    }
}

/// One filesystem a table names: its device, mount point, type, and options.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub source: Vec<u8>,
    pub target: Vec<u8>,
    pub kind: Vec<u8>,
    pub options: Vec<u8>,
}

/// fstab(5) and /proc/mounts lines: fields split by blanks, with octal
/// escapes such as `\040` in the names.
pub fn table(data: &[u8]) -> Vec<Entry> {
    fn decode(field: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(field.len());
        let mut i = 0;
        while i < field.len() {
            let octal = field.get(i + 1..i + 4).filter(|d| d.iter().all(|b| (b'0'..=b'7').contains(b)));
            match (field[i], octal) {
                (b'\\', Some(d)) => {
                    out.push(d.iter().fold(0u8, |acc, b| acc.wrapping_mul(8) + (b - b'0')));
                    i += 4;
                }
                (b, _) => {
                    out.push(b);
                    i += 1;
                }
            }
        }
        out
    }
    data.split(|&b| b == b'\n')
        .filter_map(|line| {
            let mut fields = line
                .split(|&b| b == b' ' || b == b'\t')
                .filter(|f| !f.is_empty());
            let source = fields.next()?;
            if source.starts_with(b"#") {
                return None;
            }
            let target = fields.next()?;
            Some(Entry {
                source: decode(source),
                target: decode(target),
                kind: fields.next().map(decode).unwrap_or_default(),
                options: fields.next().map(decode).unwrap_or_default(),
            })
        })
        .collect()
}

/// `-t`: a comma list of types, all forbidden when the list starts with
/// "no", or each forbidden that starts with "no" (mount(8)'s rule).
pub fn type_allowed(list: Option<&[u8]>, kind: &[u8]) -> bool {
    let Some(list) = list else {
        return kind != b"autofs";
    };
    let negated = list.starts_with(b"no");
    let mut named = false;
    for item in list.split(|&b| b == b',') {
        let (no, name) = match item.strip_prefix(b"no") {
            Some(rest) => (true, rest),
            None => (negated, item),
        };
        if name == kind {
            return !no;
        }
        named |= !no;
    }
    !named || negated
}

/// Filesystems with no blocks of their own to discard, which the table modes
/// pass over by the type the mount table gives them.
const PSEUDO: &[&[u8]] = &[
    b"autofs", b"binfmt_misc", b"bpf", b"cgroup", b"cgroup2", b"configfs", b"debugfs",
    b"devpts", b"efivarfs", b"fusectl", b"hugetlbfs", b"mqueue", b"nsfs", b"proc", b"pstore",
    b"securityfs", b"sysfs", b"tracefs",
];

/// Whether -a, -A, or -I passes over a table entry before opening it: not a
/// device, a type -t leaves out, a pseudo filesystem, mounted read-only, or
/// marked X-fstrim.notrim. A device tag that could not be resolved (a host
/// with neither a mount table nor /dev/disk links) still names a device.
fn passed_over(entry: &Entry, mounted_kind: &[u8], types: Option<&[u8]>) -> bool {
    !(entry.source.starts_with(b"/dev/") || TAGS.iter().any(|(tag, _)| entry.source.starts_with(tag)))
        || !type_allowed(types, &entry.kind)
        || PSEUDO.contains(&mounted_kind)
        || entry
            .options
            .split(|&b| b == b',')
            .any(|o| o == b"X-fstrim.notrim" || o == b"ro")
}

/// Trim each entry, given with the type its mount has. A filesystem mounted
/// at more than one place, or named twice, is trimmed once.
fn many(entries: Vec<(Entry, Vec<u8>)>, types: Option<&[u8]>, s: &Settings) -> ExitCode {
    use std::os::unix::fs::MetadataExt;
    let mut seen: Vec<u64> = Vec::new();
    let (mut good, mut bad) = (0, 0);
    for (entry, mounted_kind) in entries {
        if passed_over(&entry, &mounted_kind, types) {
            continue;
        }
        let target = OsStr::from_bytes(&entry.target);
        let Ok(handle) = File::open(target) else { continue };
        let Ok(meta) = handle.metadata() else { continue };
        match bu_sys::fstatfs(handle.as_fd()) {
            Ok(fs) if fs.f_flags & READ_ONLY == 0 && !seen.contains(&meta.dev()) => {}
            _ => continue,
        }
        seen.push(meta.dev());
        match trim(Path::new(target), s) {
            Outcome::Trimmed(n) => {
                good += 1;
                if s.verbose || s.dry {
                    let mut out = bu_sys::Stdout;
                    let _ = out.write_all(&entry.target);
                    let _ = write!(out, ": {} on ", amount(n, s.dry));
                    let _ = out.write_all(&entry.source);
                    let _ = out.write_all(b"\n");
                }
            }
            // Reported, but not counted as a failure (observed with -I).
            Outcome::Unsupported => {
                if !s.quiet {
                    let mut err = io::stderr().lock();
                    let _ = err.write_all(b"fstrim: ");
                    let _ = err.write_all(&entry.target);
                    let _ = writeln!(err, ": the discard operation is not supported");
                }
            }
            Outcome::Failed(_, Some(EROFS | EBADF)) => {}
            Outcome::Failed(why, _) => {
                bad += 1;
                let mut err = io::stderr().lock();
                let _ = err.write_all(b"fstrim: ");
                let _ = err.write_all(&entry.target);
                let _ = writeln!(err, ": {why}");
            }
        }
    }
    match (good, bad) {
        (_, 0) => ExitCode::SUCCESS,
        (0, _) => ExitCode::from(32),
        _ => ExitCode::from(64),
    }
}

/// The entries of the first file in a colon-separated list that has any.
/// Missing and empty files are passed over. None when no file could be
/// read, an empty list when the files hold no entries.
pub fn first_table(files: &[u8]) -> Option<Vec<Entry>> {
    let mut read = false;
    for name in files.split(|&b| b == b':') {
        if let Ok(data) = std::fs::read(OsStr::from_bytes(name)) {
            read = true;
            let entries = table(&data);
            if !entries.is_empty() {
                return Some(entries);
            }
        }
    }
    read.then(Vec::new)
}

/// -A and -I: the first file of the list with entries, the mounted ones
/// only, and the root filesystem from the kernel command line when the file
/// leaves it out. As observed, no readable file at all exits 32 and no
/// entries 255.
fn listed(files: &[u8], types: Option<&[u8]>, s: &Settings) -> ExitCode {
    let mut entries = match first_table(files) {
        None => return ExitCode::from(32),
        Some(e) if e.is_empty() => return ExitCode::from(255),
        Some(e) => e,
    };
    if !entries.iter().any(|e| e.target == b"/") {
        let cmdline = std::fs::read("/proc/cmdline").unwrap_or_default();
        if let Some(root) = cmdline
            .split(|b| b.is_ascii_whitespace())
            .find_map(|w| w.strip_prefix(b"root="))
        {
            entries.insert(
                0,
                Entry {
                    source: root.to_vec(),
                    target: b"/".to_vec(),
                    kind: Vec::new(),
                    options: Vec::new(),
                },
            );
        }
    }
    // Without a mount table (a host with no /proc), a target is mounted when
    // it is a directory on another device than its parent, or the root.
    let mounted = std::fs::read("/proc/mounts").ok().map(|d| table(&d));
    let chosen = entries
        .into_iter()
        .filter_map(|mut e| {
            let (source, kind) = match &mounted {
                Some(list) => {
                    let m = list.iter().rev().find(|m| m.target == e.target)?;
                    (m.source.clone(), m.kind.clone())
                }
                None if mount_point(&e.target) => (Vec::new(), e.kind.clone()),
                None => return None,
            };
            match tagged_device(&e.source, &source) {
                Some(device) => e.source = device,
                // With a mount table, a tag that names no device takes the
                // mounted source, which is not a device either; without
                // one, the tag stays and still counts as a device.
                None if mounted.is_some() && TAGS.iter().any(|(t, _)| e.source.starts_with(t)) => {
                    e.source = source
                }
                None => {}
            }
            Some((e, kind))
        })
        .collect();
    many(chosen, types, s)
}

/// The device tags a table's source may carry, and their /dev/disk links.
const TAGS: [(&[u8], &str); 4] = [
    (b"UUID=", "by-uuid"),
    (b"LABEL=", "by-label"),
    (b"PARTUUID=", "by-partuuid"),
    (b"PARTLABEL=", "by-partlabel"),
];

/// A table's `UUID=`, `LABEL=`, `PARTUUID=`, or `PARTLABEL=` source as a
/// device: the /dev/disk/by-* link's target where the host has one, or else
/// the device the mount table shows at that target.
fn tagged_device(source: &[u8], mounted: &[u8]) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStringExt;
    let (value, dir) = TAGS.iter().find_map(|(tag, dir)| Some((source.strip_prefix(*tag)?, *dir)))?;
    let mut link = format!("/dev/disk/{dir}/").into_bytes();
    link.extend_from_slice(value.strip_prefix(b"\"").and_then(|v| v.strip_suffix(b"\"")).unwrap_or(value));
    match std::fs::canonicalize(OsStr::from_bytes(&link)) {
        Ok(device) => Some(device.into_os_string().into_vec()),
        Err(_) if mounted.starts_with(b"/dev/") => Some(mounted.to_vec()),
        Err(_) => None,
    }
}

/// Whether `target` is the root or a directory on another device than its
/// parent's.
fn mount_point(target: &[u8]) -> bool {
    use std::os::unix::fs::MetadataExt;
    let path = Path::new(OsStr::from_bytes(target));
    match (std::fs::metadata(path), std::fs::metadata(path.join(".."))) {
        (Ok(m), Ok(parent)) => m.is_dir() && (m.dev() != parent.dev() || m.ino() == parent.ino()),
        _ => false,
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("fstrim");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    let mut settings = Settings {
        range: Range { offset: 0, length: u64::MAX, minimum: 0 },
        verbose: false,
        quiet: false,
        dry: false,
    };
    let (mut all, mut fstab, mut listed_in, mut types) = (false, false, None, None);
    for o in &parsed.options {
        let value = o.value.map(OsStr::as_bytes);
        let number = |what: &str| {
            let text = value.unwrap_or_default();
            std::str::from_utf8(text).ok().and_then(units::parse).ok_or_else(|| {
                diag.error(
                    format_args!(
                        "failed to parse {what}: '{}': Invalid argument",
                        String::from_utf8_lossy(text)
                    ),
                    1,
                )
            })
        };
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "all" => all = true,
            "fstab" => fstab = true,
            "listed-in" => listed_in = value,
            "types" => types = value,
            "verbose" => settings.verbose = true,
            "quiet-unsupported" => settings.quiet = true,
            "dry-run" => settings.dry = true,
            "offset" => match number("offset") {
                Ok(n) => settings.range.offset = n,
                Err(code) => return code,
            },
            "length" => match number("length") {
                Ok(n) => settings.range.length = n,
                Err(code) => return code,
            },
            _ => match number("minimum extent length") {
                Ok(n) => settings.range.minimum = n,
                Err(code) => return code,
            },
        }
    }
    let table_mode = all || fstab || listed_in.is_some();
    match (table_mode, parsed.operands.len()) {
        (false, 0) => return diag.error("no mountpoint specified", 1),
        (true, 0) | (false, 1) => {}
        _ => return diag.usage("unexpected number of arguments", 1),
    }
    if let Some(files) = listed_in {
        return listed(files, types, &settings);
    }
    if fstab {
        return listed(b"/etc/fstab", types, &settings);
    }
    if all {
        // -a has no other list of filesystems, so a missing table is an error.
        let mounted = match std::fs::read("/proc/mounts") {
            Ok(d) => table(&d),
            Err(e) => return diag.plain_operand("/proc/mounts", bu_diag::file_error(&e)),
        };
        let entries = mounted
            .into_iter()
            .map(|e| {
                let kind = e.kind.clone();
                (e, kind)
            })
            .collect();
        return many(entries, types, &settings);
    }
    single(&diag, parsed.operands[0], &settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_decode_names_and_skip_comments() {
        let rows = table(b"# UNCONFIGURED FSTAB\n/dev/disk0p1\t/my\\040disk ext2 rw,X-fstrim.notrim 0 0\n\nproc /proc proc rw 0 0\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].target, b"/my disk");
        assert_eq!(rows[0].options, b"rw,X-fstrim.notrim");
        assert_eq!(rows[1].source, b"proc");
    }

    #[test]
    fn types_follow_the_mount_rule() {
        assert!(type_allowed(None, b"ext4"));
        assert!(!type_allowed(None, b"autofs"));
        assert!(type_allowed(Some(b"ext4"), b"ext4"));
        assert!(!type_allowed(Some(b"ext4"), b"ext2"));
        assert!(!type_allowed(Some(b"noext4"), b"ext4"));
        assert!(type_allowed(Some(b"noext4"), b"ext2"));
        assert!(!type_allowed(Some(b"noext4,ext2"), b"ext2"));
    }

    #[test]
    fn table_modes_pass_over_what_the_tables_rule_out() {
        let rows = table(
            b"/dev/vda1 /a ext4 defaults 0 0\n/dev/vda1 /b ext4 defaults,ro 0 0\n\
              /dev/vda1 /c ext4 X-fstrim.notrim 0 0\ntmpfs /d tmpfs rw 0 0\n\
              /dev/vda1 /proc ext4 rw 0 0\n",
        );
        let kinds: [&[u8]; 5] = [b"ext4", b"ext4", b"ext4", b"tmpfs", b"proc"];
        let kept: Vec<bool> =
            rows.iter().zip(kinds).map(|(e, k)| !passed_over(e, k, None)).collect();
        assert_eq!(kept, [true, false, false, false, false]);
        // -t applies to the type the table gives, not the mounted one.
        assert!(passed_over(&rows[0], b"tmpfs", Some(b"noext4")));
        assert!(!passed_over(&rows[0], b"tmpfs", Some(b"ext4")));
    }

    #[test]
    fn tags_name_the_mounted_device() {
        let mounted: &[u8] = b"/dev/sda2";
        assert_eq!(tagged_device(b"UUID=no-such-uuid-w1", mounted), Some(mounted.to_vec()));
        assert_eq!(tagged_device(b"LABEL=\"no such label\"", b"tmpfs"), None);
        assert_eq!(tagged_device(b"/dev/sda1", mounted), None);
        assert!(mount_point(b"/"));
        assert!(!mount_point(b"/no-such-directory-w1"));
        // With no mount table, an unresolved tag still names a device.
        let entry = |source: &[u8]| Entry {
            source: source.to_vec(),
            target: b"/".to_vec(),
            kind: b"ext4".to_vec(),
            options: b"defaults".to_vec(),
        };
        assert!(!passed_over(&entry(b"UUID=no-such-uuid-w1"), b"ext4", None));
        assert!(passed_over(&entry(b"tmpfs"), b"ext4", None));
    }

    #[test]
    fn listed_files_skip_missing_and_empty_ones() {
        let dir = std::env::temp_dir().join(format!("fstrim-listed-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let (empty, tab) = (dir.join("empty"), dir.join("tab"));
        std::fs::write(&empty, "# none\n").unwrap();
        std::fs::write(&tab, "/dev/vda1 /tmp ext4 defaults 0 0\n").unwrap();
        let list = |names: &[&Path]| {
            let joined: Vec<&[u8]> = names.iter().map(|p| p.as_os_str().as_bytes()).collect();
            first_table(&joined.join(&b':'))
        };
        let missing = dir.join("missing");
        assert_eq!(list(&[&missing]), None);
        assert_eq!(list(&[&missing, &empty]), Some(Vec::new()));
        assert_eq!(list(&[&empty, &missing, &tab]).unwrap()[0].target, b"/tmp");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn amounts_match_the_reference() {
        assert_eq!(amount(56810496, false), "54.2 MiB (56810496 bytes) trimmed");
        assert_eq!(amount(0, false), "0 B (0 bytes) trimmed");
        assert_eq!(amount(57333760, true), "0 B (dry run) trimmed");
    }
}
