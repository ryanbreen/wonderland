//! What the text around the hunks says: file names, times, Git modes, and
//! where the changes for one file end.
use crate::{invalid, GARBAGE};
use std::os::unix::ffi::OsStrExt;
use std::{
    io,
    path::{Component, Path, PathBuf},
};

/// Whether the time after the name, which `rest` starts with, is the epoch.
pub(crate) fn epoch(rest: &[u8]) -> bool {
    let Some(stamp) = rest
        .strip_prefix(b"\t")
        .and_then(|s| s.split(|&b| b == b'\t').next())
        .and_then(|s| std::str::from_utf8(s).ok())
    else {
        return false;
    };
    let epoch = bu_time::Timestamp::new(0, 0).unwrap();
    stamp.trim_end() == "Thu Jan  1 00:00:00 1970"
        || (stamp.starts_with("1970-01-01 ") || stamp.starts_with("1969-12-31 "))
            && bu_time::Zone::utc().parse(stamp, epoch) == Ok(epoch)
}
/// The file name on a header line, and what follows it on that line.
pub(crate) fn header(row: &[u8]) -> io::Result<(PathBuf, &[u8])> {
    let line = row[4..].trim_ascii_end();
    let name = row[4..]
        .split(|b| matches!(b, b'\t' | b'\r' | b'\n'))
        .next()
        .unwrap_or_default();
    if !name.starts_with(b"\"") {
        let name = if row.contains(&b'\t') {
            name
        } else {
            let end = name
                .windows(6)
                .position(|w| {
                    w[0] == b' ' && w[1..5].iter().all(u8::is_ascii_digit) && w[5] == b'-'
                })
                .unwrap_or(name.len());
            name[..end].trim_ascii_end()
        };
        let rest = line.get(name.len()..).unwrap_or_default();
        return Ok((std::ffi::OsStr::from_bytes(name).into(), rest));
    }
    let rest = line.get(name.len()..).unwrap_or_default();
    let mut bytes = name[1..]
        .strip_suffix(b"\"")
        .ok_or_else(|| invalid(GARBAGE))?
        .iter()
        .copied();
    let mut decoded = Vec::new();
    while let Some(c) = bytes.next() {
        if c != b'\\' {
            decoded.push(c);
            continue;
        }
        decoded.push(match bytes.next().ok_or_else(|| invalid(GARBAGE))? {
            c @ (b'"' | b'\\') => c,
            b'a' => 7,
            b'b' => 8,
            b't' => 9,
            b'n' => 10,
            b'v' => 11,
            b'f' => 12,
            b'r' => 13,
            c @ b'0'..=b'3' => {
                let mut v = c - b'0';
                for _ in 0..2 {
                    let Some(d @ b'0'..=b'7') = bytes.next() else {
                        return Err(invalid(GARBAGE));
                    };
                    v = v * 8 + (d - b'0');
                }
                v
            }
            _ => return Err(invalid(GARBAGE)),
        });
    }
    Ok((std::ffi::OsStr::from_bytes(&decoded).into(), rest))
}
// Never let a path taken from the patch traverse a link or escape its root.
pub(crate) fn relative(p: &Path, strip: Option<usize>, follow: bool) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    let parts = if let Some(n) = strip {
        p.components().skip(n).collect()
    } else {
        vec![Component::Normal(p.file_name()?)]
    };
    let last = parts.len();
    for (n, part) in (1..).zip(parts) {
        match part {
            Component::Normal(s) => path.push(s),
            Component::CurDir => continue,
            _ => return None,
        }
        if path.is_symlink() && !(follow && n == last) {
            return None;
        }
    }
    (!path.as_os_str().is_empty()).then_some(path)
}
pub(crate) fn hunks(data: &[u8]) -> Vec<usize> {
    let mut offsets = vec![];
    let mut pos = 0;
    for line in data.split_inclusive(|&c| c == b'\n') {
        if line.starts_with(b"@@ ")
            || line.starts_with(b"***************")
            || line[0].is_ascii_digit() && line.iter().all(|b| b"0123456789,acd\n\r".contains(b))
        {
            offsets.push(pos)
        }
        pos += line.len();
    }
    offsets
}
pub(crate) fn git_mode(row: &[u8]) -> io::Result<Option<(u32, bool)>> {
    for (tag, reverse) in [
        (b"old mode ".as_slice(), true),
        (b"new mode ", false),
        (b"new file mode ", false),
        (b"deleted file mode ", true),
    ] {
        if let Some(bits) = row.strip_prefix(tag) {
            let bits = match bits.trim_ascii_end() {
                b"100644" => 0o644,
                b"100755" => 0o755,
                _ => return Err(invalid("unsupported Git file type or mode")),
            };
            return Ok(Some((bits, reverse)));
        }
    }
    Ok(None)
}
// A removed line beginning "-- " followed by an insertion beginning "++ "
// resembles file headers. Only recognize headers outside counted hunks.
pub(crate) fn sections(data: &[u8]) -> io::Result<Vec<&[u8]>> {
    let mut git_header = false;
    let mut rows = data.split_inclusive(|&c| c == b'\n').peekable();
    let (mut old, mut new, mut pos) = (0usize, 0usize, 0);
    let mut start = None;
    let mut parts = vec![];
    let mut after_separator = false;
    let mut unified = false;
    while let Some(line) = rows.next() {
        if git_header {
            // Validate all modes before any section writes a file.
            git_mode(line)?;
        }
        if old > 0 || new > 0 {
            if line[0] != b'+' && line[0] != b'\\' {
                old = old.saturating_sub(1)
            }
            if line[0] != b'-' && line[0] != b'\\' {
                new = new.saturating_sub(1)
            }
        } else if line.starts_with(b"@@ ") {
            unified = true;
            let mut counts = line.split(|&c| c == b' ').skip(1).map(|s| {
                std::str::from_utf8(s)
                    .ok()
                    .and_then(|s| s.split_once(',')?.1.parse().ok())
                    .unwrap_or(1)
            });
            old = counts.next().unwrap_or(0);
            new = counts.next().unwrap_or(0);
        } else if line.starts_with(b"diff ")
            || line.starts_with(b"Index: ")
            || unified
                && (line == b"\n"
                    || line == b"\r\n"
                    || line == b"-- \n"
                    || line.starts_with(b"commit ")
                    || line.starts_with(b"From "))
        {
            git_header = line.starts_with(b"diff --git ");
            unified = false;
            if let Some(begin) = start.take() {
                parts.push(&data[begin..pos]);
            }
            if git_header || line.starts_with(b"Index: ") {
                start = Some(pos);
            }
        } else if git_header
            && [
                "rename from ",
                "rename to ",
                "copy from ",
                "copy to ",
                "GIT binary patch",
                "Binary files ",
            ]
            .iter()
            .any(|s| line.starts_with(s.as_bytes()))
        {
            return Err(invalid("unsupported Git metadata or binary patch"));
        } else if rows.peek().is_some_and(|next| {
            line.starts_with(b"--- ") && next.starts_with(b"+++ ")
                || !after_separator && line.starts_with(b"*** ") && next.starts_with(b"--- ")
        }) {
            unified = false;
            if git_header {
                git_header = false;
            } else if let Some(begin) = start.replace(pos) {
                if !data[begin..pos].starts_with(b"Index: ") || !hunks(&data[begin..pos]).is_empty()
                {
                    parts.push(&data[begin..pos]);
                }
            }
        }
        after_separator = line.starts_with(b"***************");
        pos += line.len();
    }
    if let Some(begin) = start {
        parts.push(&data[begin..])
    }
    if parts.is_empty() {
        parts.push(data)
    }
    Ok(parts)
}
