//! fstab(5), proc_pid_mountinfo(5), and the six-column /proc/mounts fallback.
#![forbid(unsafe_code)]
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::Path,
};
pub mod columns;
pub mod helper;
pub mod order;
#[derive(Clone, Default)]
pub struct Mount {
    pub id: Option<u64>,
    pub parent: Option<u64>,
    pub device: Option<(u64, u64)>,
    pub root: OsString,
    pub source: OsString,
    pub target: OsString,
    pub kind: OsString,
    pub options: OsString,
    pub vfs: OsString,
    pub super_options: OsString,
    pub propagation: &'static str,
    /// The words of mountinfo that tell the peer group and the master.
    pub optional: OsString,
    /// The field of an fstab for dump(8).
    pub dump: u32,
    pub pass: u32,
}
/// Decode the octal escapes that fstab(5) and the kernel's tables write for
/// white space and backslashes.
pub fn unescape(field: &[u8]) -> OsString {
    self::field(field)
}
fn field(mut s: &[u8]) -> OsString {
    if !s.contains(&b'\\') {
        return OsString::from_vec(s.to_vec());
    }
    let mut b = Vec::with_capacity(s.len());
    while let Some((&first, rest)) = s.split_first() {
        if let [b'\\', a @ b'0'..=b'3', m @ b'0'..=b'7', z @ b'0'..=b'7', tail @ ..] = s {
            b.push((a - b'0') * 64 + (m - b'0') * 8 + (z - b'0'));
            s = tail;
        } else {
            b.push(first);
            s = rest;
        }
    }
    OsString::from_vec(b)
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or oversized mount table",
    )
}
fn number(n: &[u8]) -> io::Result<u64> {
    std::str::from_utf8(n)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)
}
/// A field for dump(8) or fsck(8), where a number below zero says no more than zero does.
fn pass(field: &[u8]) -> io::Result<u32> {
    let digits = field.strip_prefix(b"-").unwrap_or(field);
    let value = number(digits)?;
    Ok(match digits.len() == field.len() {
        true => u32::try_from(value).unwrap_or(u32::MAX),
        false => 0,
    })
}
pub fn parse(data: &[u8], info: bool) -> io::Result<Vec<Mount>> {
    parse_rows(data, info, None)
}
/// `ignored` is there for an fstab file, and gets the number of each line that
/// does not parse.
fn parse_rows(
    data: &[u8],
    info: bool,
    mut ignored: Option<&mut dyn FnMut(usize)>,
) -> io::Result<Vec<Mount>> {
    if data.len() > LIMIT as usize {
        return Err(invalid());
    }
    // The kernel writes a carriage return or a form feed in a path as it is.
    let kernel = info && cfg!(not(target_os = "breenix"));
    let separator = |b: &u8| match kernel {
        true => matches!(b, b' ' | b'\t'),
        false => b.is_ascii_whitespace(),
    };
    let mut out = Vec::new();
    let mut f = Vec::new();
    for (index, line) in data.split(|&c| c == 10).enumerate() {
        f.clear();
        f.extend(
            line.split(separator)
                .filter(|s| !s.is_empty())
                .take(1025),
        );
        // fstab(5): a comment has a line of its own.
        if f.is_empty() || !info && f[0].starts_with(b"#") {
            continue;
        }
        if let Some(ignored) = &mut ignored {
            if f.len() == 3 {
                f.push(b"defaults");
            }
            if f.len() < 4 || f.iter().skip(4).take(2).any(|s| pass(s).is_err()) {
                ignored(index + 1);
                continue;
            }
        }
        if f.len() < 4 || f.len() > 1024 {
            return Err(invalid());
        }
        let row = if info {
            let sep = f.iter().position(|&s| s == b"-").ok_or_else(invalid)?;
            if sep < 6 || f.len() < sep + 4 {
                return Err(invalid());
            }
            let mut dev = f[2].split(|&b| b == b':');
            let major = number(dev.next().ok_or_else(invalid)?)?;
            let minor = number(dev.next().ok_or_else(invalid)?)?;
            if dev.next().is_some() {
                return Err(invalid());
            }
            let tags = &f[6..sep];
            let propagation = match (
                tags.iter().any(|t| t.starts_with(b"shared:")),
                tags.iter().any(|t| t.starts_with(b"master:")),
            ) {
                (true, true) => "shared,slave",
                (true, false) => "shared",
                (false, true) => "private,slave",
                _ if tags.contains(&&b"unbindable"[..]) => "private,unbindable",
                _ => "private",
            };
            let mut options = Vec::with_capacity(f[5].len() + f[sep + 3].len() + 1);
            options.extend_from_slice(f[5]);
            for opt in f[sep + 3].split(|&b| b == b',') {
                match opt {
                    b"ro" if options.starts_with(b"rw") => options[1] = b'o',
                    b"rw" | b"ro" | b"" => (),
                    _ => {
                        options.push(b',');
                        options.extend_from_slice(opt);
                    }
                }
            }
            Mount {
                id: Some(number(f[0])?),
                parent: Some(number(f[1])?),
                device: Some((major, minor)),
                root: field(f[3]),
                target: field(f[4]),
                options: field(&options),
                vfs: field(f[5]),
                super_options: field(f[sep + 3]),
                propagation,
                optional: field(&tags.join(&b' ')),
                dump: 0,
                kind: field(f[sep + 1]),
                source: field(f[sep + 2]),
                pass: 0,
            }
        } else {
            Mount {
                id: None,
                parent: None,
                device: None,
                root: "/".into(),
                source: field(f[0]),
                target: field(f[1]),
                kind: field(f[2]),
                options: field(f[3]),
                vfs: field(f[3]),
                super_options: OsString::new(),
                propagation: "",
                optional: OsString::new(),
                dump: f.get(4).map_or(Ok(0), |s| pass(s))?,
                pass: f.get(5).map_or(Ok(0), |s| pass(s))?,
            }
        };
        out.push(row);
    }
    Ok(out)
}
/// For a file that never ends. The kernel keeps 100,000 mounts by default, and
/// writes several hundred bytes for some.
const LIMIT: u64 = 1 << 28;
/// Read an fstab file. `ignored` gets the number of each line that does not parse.
pub fn read_fstab_with(path: &OsStr, ignored: &mut dyn FnMut(usize)) -> io::Result<Vec<Mount>> {
    parse_fstab(&load(path)?, ignored)
}
pub fn parse_fstab(data: &[u8], ignored: &mut dyn FnMut(usize)) -> io::Result<Vec<Mount>> {
    parse_rows(data, false, Some(ignored))
}
/// The bytes of a table. A table over the limit does not parse.
pub fn load(path: &OsStr) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut data)?;
    Ok(data)
}
pub fn read(path: &OsStr, info: bool) -> io::Result<Vec<Mount>> {
    parse(&load(path)?, info)
}
#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub fn mounts() -> io::Result<Vec<Mount>> {
    match read(OsStr::new("/proc/self/mountinfo"), true) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => read(OsStr::new("/proc/mounts"), false),
        other => other,
    }
}
/// macOS and FreeBSD list mounts through getfsstat(2), which gives each
/// one's source, target, and type, and on FreeBSD the options. The fields it does
/// not give stay empty, the root within the mounted file system included.
#[cfg(not(any(target_os = "breenix", target_os = "linux")))]
pub fn mounts() -> io::Result<Vec<Mount>> {
    Ok(bu_sys::mounts()?
        .into_iter()
        .map(|m| Mount {
            #[cfg(target_os = "freebsd")]
            options: m.options.clone(),
            #[cfg(target_os = "freebsd")]
            vfs: m.options,
            #[cfg(not(target_os = "freebsd"))]
            options: OsString::new(),
            #[cfg(not(target_os = "freebsd"))]
            vfs: OsString::new(),
            id: None,
            parent: None,
            device: None,
            root: OsString::new(),
            source: m.source,
            target: m.target,
            kind: m.kind,
            super_options: OsString::new(),
            propagation: "",
            optional: OsString::new(),
            dump: 0,
            pass: 0,
        })
        .collect())
}
/// Children before parents, including stacked mounts, and what was mounted later
/// first, because it may lie over its neighbors. Without IDs use path components.
pub fn descendants(rows: &[Mount], base: usize) -> Vec<usize> {
    if rows[base].id.is_none() {
        let mut order: Vec<_> = (0..rows.len())
            .rev()
            .filter(|&i| Path::new(&rows[i].target).starts_with(&rows[base].target))
            .collect();
        order.sort_by_key(|&i| std::cmp::Reverse(rows[i].target.len()));
        return order;
    }
    let mut children = std::collections::HashMap::<u64, Vec<usize>>::new();
    for (i, r) in rows.iter().enumerate() {
        if let Some(p) = r.parent {
            children.entry(p).or_default().push(i)
        }
    }
    let mut seen = vec![false; rows.len()];
    let mut stack = vec![base];
    let mut out = Vec::new();
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        out.push(i);
        if let Some(list) = rows[i].id.and_then(|id| children.get(&id)) {
            stack.extend(list.iter().rev())
        }
    }
    out.reverse();
    out
}
pub fn matches(list: &OsStr, kind: &OsStr) -> bool {
    let s = list.as_bytes();
    let exclude = s.starts_with(b"no") || s.starts_with(b"!");
    s.split(|&b| b == b',').any(|p| {
        if exclude {
            p.strip_prefix(b"no")
                .or_else(|| p.strip_prefix(b"!"))
                .unwrap_or(p)
                == kind.as_bytes()
        } else {
            p == kind.as_bytes()
        }
    }) != exclude
}
/// Whether the options have each one in the list. One after "no" must be
/// absent, and one after "+" is taken as it is.
pub fn options_match(list: &[u8], options: &[u8]) -> bool {
    let has = |wanted: &[u8]| {
        options.split(|&b| b == b',').any(|option| {
            option == wanted
                || (!wanted.contains(&b'=')
                    && option
                        .strip_prefix(wanted)
                        .is_some_and(|v| v.starts_with(b"=")))
        })
    };
    let mut words = list.split(|&b| b == b',').filter(|word| !word.is_empty());
    words.all(
        |word| match (word.strip_prefix(b"+"), word.strip_prefix(b"no")) {
            (Some(word), _) => has(word),
            (_, Some(word)) => !has(word),
            _ => has(word),
        },
    )
}
/// Join the mount namespace of a process, or the one that a file names. A
/// failure comes with the name of the file.
pub fn enter(namespace: &OsStr) -> Result<(), (OsString, io::Error)> {
    use std::os::fd::AsFd;
    const NEW_MOUNTS: u32 = 0x20000;
    let digits = !namespace.is_empty() && namespace.as_bytes().iter().all(u8::is_ascii_digit);
    let file = if digits {
        let id = namespace.to_string_lossy();
        format!("/proc/{id}/ns/mnt").into()
    } else {
        namespace.to_owned()
    };
    File::open(&file)
        .and_then(|f| bu_sys::namespace::setns(f.as_fd(), NEW_MOUNTS))
        .map_err(|e| (file, e))
}

pub fn device(dev: u64) -> (u64, u64) {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    {
        (bu_sys::device::major(dev), bu_sys::device::minor(dev))
    }
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    {
        (
            ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xfffff000),
            (dev & 255) | ((dev >> 12) & 0xffffff00),
        )
    }
}
pub fn mounted(path: &Path) -> io::Result<Option<(u64, u64)>> {
    let meta = fs::metadata(path)?;
    let dev = device(meta.dev());
    let full = fs::canonicalize(path)?;
    if let Ok(rows) = mounts() {
        return Ok(rows
            .iter()
            .rev()
            .find(|m| Path::new(&m.target) == full)
            .map(|m| m.device.unwrap_or(dev)));
    }
    if !meta.is_dir() {
        return Ok(None);
    }
    let parent = fs::metadata(full.join(".."))?;
    Ok((meta.dev() != parent.dev() || meta.ino() == parent.ino()).then_some(dev))
}

/// A table that a command takes for empty can cost a file system.
#[test]
fn a_long_table_is_read_whole() {
    let mut table = Vec::new();
    for n in 0..40000 {
        let place = if n == 7 { "a\rb\x0cc" } else { "d" };
        table.extend(format!("{n} 1 7:3 / /mnt/{place}/{n} rw - ext4 /dev/loop3 rw\n").bytes());
    }
    let rows = parse(&table, true).unwrap();
    assert_eq!(rows.len(), 40000);
    #[cfg(not(target_os = "breenix"))]
    assert_eq!(rows[7].target, "/mnt/a\rb\x0cc/7");
}

#[test]
fn option_lists() {
    let options = b"rw,nosuid,size=1024k";
    for (list, fits) in [
        (&b"rw"[..], true),
        (b"nosuid", true),
        (b"+nosuid", true),
        (b"nonosuid", false),
        (b"size", true),
        (b"size=1024k", true),
        (b"size=1", false),
        (b"nosize", false),
        (b"rw,ro", false),
        (b"", true),
    ] {
        let name = String::from_utf8_lossy(list);
        assert_eq!(options_match(list, options), fits, "{name}");
    }
}
