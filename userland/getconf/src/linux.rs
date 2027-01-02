//! What Debian's getconf answers where the C library that this command is built with has
//! another value: limits of the GNU C library, which programs on the system are built
//! with, and what the kernel says. Each value was read from Debian 13's getconf, on
//! ARM64 and on x86-64.
use super::Query::{self, Cache, Library, Limit, Path as File, System, Text, Unset};
use bu_sys::util::limits;
use std::{fs, io, os::unix::fs::FileTypeExt, path::Path};

const X86: bool = cfg!(target_arch = "x86_64");
const FLAG: Query = Text(if X86 { "-m64" } else { "" });
const NONE: Query = Text("");
const VERSION: Query = Limit(200_809);
const ANY: Query = Limit(i32::MAX as i128);

const LIBRARY: &[(&str, Query)] = &[
    ("AIO_PRIO_DELTA_MAX", Limit(20)),
    ("ATEXIT_MAX", ANY),
    ("CHARCLASS_NAME_MAX", Limit(2048)),
    ("COLL_WEIGHTS_MAX", Limit(255)),
    ("EXPR_NEST_MAX", Limit(32)),
    ("HOST_NAME_MAX", Limit(64)),
    ("LINE_MAX", Limit(2048)),
    ("LOGNAME_MAX", Limit(256)),
    ("MB_LEN_MAX", Limit(16)),
    ("NL_ARGMAX", Limit(4096)),
    ("NL_LANGMAX", Limit(2048)),
    ("NL_MSGMAX", ANY),
    ("NL_NMAX", ANY),
    ("NL_SETMAX", ANY),
    ("NL_TEXTMAX", ANY),
    ("NSS_BUFLEN_GROUP", Limit(1024)),
    ("NSS_BUFLEN_PASSWD", Limit(1024)),
    ("PASS_MAX", Limit(8192)),
    ("POSIX2_CHAR_TERM", VERSION),
    ("POSIX2_COLL_WEIGHTS_MAX", Limit(255)),
    ("POSIX2_C_BIND", VERSION),
    ("POSIX2_C_DEV", VERSION),
    ("POSIX2_EXPR_NEST_MAX", Limit(32)),
    ("POSIX2_LINE_MAX", Limit(2048)),
    ("POSIX2_LOCALEDEF", VERSION),
    ("POSIX2_RE_DUP_MAX", Limit(32767)),
    ("POSIX2_SW_DEV", VERSION),
    ("POSIX_V6_LP64_OFF64_CFLAGS", FLAG),
    ("POSIX_V6_LP64_OFF64_LDFLAGS", FLAG),
    ("POSIX_V7_ILP32_OFF32_CFLAGS", NONE),
    ("POSIX_V7_ILP32_OFF32_LDFLAGS", NONE),
    ("POSIX_V7_ILP32_OFF32_LIBS", NONE),
    ("POSIX_V7_ILP32_OFFBIG_CFLAGS", NONE),
    ("POSIX_V7_ILP32_OFFBIG_LDFLAGS", NONE),
    ("POSIX_V7_ILP32_OFFBIG_LIBS", NONE),
    ("POSIX_V7_LP64_OFF64_CFLAGS", FLAG),
    ("POSIX_V7_LP64_OFF64_LDFLAGS", FLAG),
    ("POSIX_V7_LP64_OFF64_LIBS", NONE),
    ("POSIX_V7_LPBIG_OFFBIG_CFLAGS", NONE),
    ("POSIX_V7_LPBIG_OFFBIG_LDFLAGS", NONE),
    ("POSIX_V7_LPBIG_OFFBIG_LIBS", NONE),
    (
        "POSIX_V7_WIDTH_RESTRICTED_ENVS",
        Text("POSIX_V7_LP64_OFF64"),
    ),
    ("PTHREAD_KEYS_MAX", Limit(1024)),
    (
        "PTHREAD_STACK_MIN",
        Limit(if X86 { 16384 } else { 131_072 }),
    ),
    ("RE_DUP_MAX", Limit(32767)),
    ("RTSIG_MAX", Limit(32)),
    ("SEM_NSEMS_MAX", Unset),
    ("SSIZE_MAX", Limit(32767)),
    ("STREAM_MAX", Limit(16)),
    ("SYMLOOP_MAX", Unset),
    ("TZNAME_MAX", Unset),
    ("XBS5_LP64_OFF64_CFLAGS", FLAG),
    ("XBS5_LP64_OFF64_LDFLAGS", FLAG),
    ("_POSIX2_LINE_MAX", Limit(2048)),
    ("_POSIX_PRIORITIZED_IO", VERSION),
    ("_POSIX_PRIORITY_SCHEDULING", VERSION),
    ("_POSIX_STREAM_MAX", Limit(16)),
    ("_POSIX_SYNCHRONIZED_IO", VERSION),
    ("_POSIX_THREAD_PRIO_INHERIT", VERSION),
    ("_POSIX_THREAD_PRIO_PROTECT", VERSION),
    ("_POSIX_TZNAME_MAX", Unset),
    (
        "_POSIX_V7_WIDTH_RESTRICTED_ENVS",
        Text("POSIX_V7_LP64_OFF64"),
    ),
    ("_XOPEN_LEGACY", Limit(1)),
    ("_XOPEN_REALTIME", Limit(1)),
    ("_XOPEN_REALTIME_THREADS", Limit(1)),
    ("_XOPEN_XCU_VERSION", Limit(4)),
    ("_XOPEN_XPG2", Limit(1)),
    ("_XOPEN_XPG3", Limit(1)),
    ("_XOPEN_XPG4", Limit(1)),
];

type Value = Option<Vec<u8>>;

fn number(n: impl std::fmt::Display) -> Value {
    Some(n.to_string().into_bytes())
}

/// The value, unless `query` has the right one.
pub(super) fn value(name: &str, query: Query, path: &Path) -> Option<io::Result<Value>> {
    if let Some((_, query)) = LIBRARY.iter().find(|(known, _)| *known == name) {
        return Some(query.value(path));
    }
    Some(Ok(match query {
        System(0) => number(arguments(limits(0, 3, None).ok()?[0])),
        System(3) => number(first(Path::new("/proc/sys/kernel/ngroups_max"))?),
        System(34) => match limits(0, 11, None).ok()?[0] {
            u64::MAX => None,
            n => number(n),
        },
        System(83) => number(installed()?),
        System(84) => {
            let online = fs::read_to_string("/sys/devices/system/cpu/online").ok()?;
            number(processors(&online)?)
        }
        // Memory in buffers does not count.
        System(86) => {
            let memory = fs::read_to_string("/proc/meminfo").ok()?;
            let free = memory.lines().find_map(|l| l.strip_prefix("MemFree:"))?;
            let kib: u64 = free.trim().strip_suffix("kB")?.trim().parse().ok()?;
            let page = u64::try_from(bu_sys::configuration::system(30).ok()??).ok()?;
            number(kib * 1024 / page)
        }
        File(key) => return Some(file(key, path)),
        Library(name) => version().map(|v| format!("{name} {v}").into_bytes()),
        Cache(level, kind, what) => cache(level, kind, what),
        _ => return None,
    }))
}

/// The first number of a file.
fn first(path: &Path) -> Option<u64> {
    let text = fs::read_to_string(path).ok()?;
    let digits = text.trim_end();
    let end = digits.find(|c: char| !c.is_ascii_digit());
    let n: u64 = digits[..end.unwrap_or(digits.len())].parse().ok()?;
    // The size of a cache comes in KiB.
    Some(if digits.ends_with('K') { n << 10 } else { n })
}

/// execve(2): a fourth of the stack limit, within these bounds.
fn arguments(stack: u64) -> u64 {
    (stack / 4).clamp(128 << 10, 6 << 20)
}

/// The processors in a list such as 0-3,8.
fn processors(list: &str) -> Option<u64> {
    list.trim_end().split(',').try_fold(0, |sum, part| {
        let (from, to) = part.split_once('-').unwrap_or((part, part));
        let (from, to): (u64, u64) = (from.parse().ok()?, to.parse().ok()?);
        Some(sum + to.checked_sub(from)? + 1)
    })
}

/// The processors that the system has, with those that are off.
fn installed() -> Option<usize> {
    let names = fs::read_dir("/sys/devices/system/cpu").ok()?;
    let count = names
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let digits = name.as_encoded_bytes().strip_prefix(b"cpu");
            digits.is_some_and(|d| !d.is_empty() && d.iter().all(u8::is_ascii_digit))
        })
        .count();
    (count > 0).then_some(count)
}

/// pathconf(3). The first ones are the same for each file, which need not exist.
fn file(key: i32, path: &Path) -> io::Result<Value> {
    match key {
        1 | 2 => return Ok(number(255)),
        4 | 5 => return Ok(number(4096)),
        7 => return Ok(number(1)),
        8 => return Ok(number(0)),
        9 | 11 | 12 | 14 | 15 | 19 | 21 | 22 | 23 => return Ok(None),
        _ => {}
    }
    let known = fs::metadata(path)?;
    if key == 6 {
        return Ok(number(1));
    }
    if key == 10 {
        let whole = known.is_file() || known.file_type().is_block_device();
        return Ok(number(1).filter(|_| whole));
    }
    let system = bu_sys::statfs(path)?;
    // statfs(2) lists these numbers.
    let ((links, bits), marks) = match system.f_type {
        0xef53 => ((65_000, 64), 1),
        0x5846_5342 => ((i64::from(i32::MAX), 64), 1),
        0xf2f5_2010 => ((32_000, 64), 1),
        0x4d44 => ((127, 33), 0),
        _ => ((127, 64), 1),
    };
    Ok(number(match key {
        0 => links,
        3 => system.f_namelen,
        13 => bits,
        16 => system.f_bsize,
        17 | 18 => system.f_frsize,
        20 => marks,
        _ => return Ok(None),
    }))
}

/// The version in the text that the system's GNU C library carries about itself.
pub fn version() -> Option<String> {
    let arch = std::env::consts::ARCH;
    let places = [
        format!("/lib/{arch}-linux-gnu"),
        format!("/usr/lib/{arch}-linux-gnu"),
        "/lib64".into(),
        "/usr/lib64".into(),
        "/lib".into(),
        "/usr/lib".into(),
    ];
    let library = places
        .iter()
        .find_map(|place| fs::read(Path::new(place).join("libc.so.6")).ok())?;
    let mark = b"stable release version ";
    let at = library.windows(mark.len()).position(|w| w == mark)? + mark.len();
    let text = library[at..].iter().take(16);
    let version: String = text
        .map(|&b| char::from(b))
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    Some(version.trim_end_matches('.').to_string()).filter(|v| !v.is_empty())
}

/// What the kernel knows of a cache of the first processor. The original gives 0 for one
/// it knows nothing of on ARM64, and nothing on x86-64.
fn cache(level: u8, kind: &str, what: &str) -> Value {
    let folders = fs::read_dir("/sys/devices/system/cpu/cpu0/cache").ok();
    let found = folders.into_iter().flatten().flatten().find_map(|entry| {
        let folder = entry.path();
        let is = |name, value: &str| {
            fs::read_to_string(folder.join(name)).is_ok_and(|text| text.trim_end() == value)
        };
        (is("level", &level.to_string()) && is("type", kind))
            .then(|| first(&folder.join(what)))
            .flatten()
    });
    if let Some(found) = found {
        return number(found);
    }
    #[cfg(target_arch = "aarch64")]
    if level == 1 && what == "coherency_line_size" {
        let [instructions, data] = bu_sys::cpu::cache_lines();
        return number(if kind == "Data" { data } else { instructions });
    }
    number(0).filter(|_| !X86)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_follow_the_system() {
        // Read from Debian's getconf with these stack limits, in KiB.
        for (stack, expected) in [
            (100, 131_072),
            (512, 131_072),
            (1024, 262_144),
            (8192, 2_097_152),
            (100_000, 6_291_456),
        ] {
            assert_eq!(arguments(stack << 10), expected);
        }
        assert_eq!(arguments(u64::MAX), 6_291_456);
        assert_eq!(processors("0-17\n"), Some(18));
        assert_eq!(processors("0,2-3,8\n"), Some(4));
        assert_eq!(processors("\n"), None);
    }
}
