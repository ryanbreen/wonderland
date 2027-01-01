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
        // Without a tab, a blank ends the name too.
        let name = if row.contains(&b'\t') {
            name
        } else {
            name.split(|&b| b == b' ').next().unwrap_or_default()
        };
        let rest = line.get(name.len()..).unwrap_or_default();
        return Ok((std::ffi::OsStr::from_bytes(name).into(), rest));
    }
    let rest = line.get(name.len()..).unwrap_or_default();
    Ok((unquote(name)?, rest))
}
/// A name in quotes, as Git and diff write one that has odd characters.
fn unquote(name: &[u8]) -> io::Result<PathBuf> {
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
    Ok(std::ffi::OsStr::from_bytes(&decoded).into())
}

/// A file's part of a Git patch: the lines above its hunks.
#[derive(Default)]
pub(crate) struct Git {
    /// The old and the new name, with the first component that Git adds.
    pub names: Option<[PathBuf; 2]>,
    /// The mode that the patch gives when applied forward, and in reverse.
    pub modes: [Option<u32>; 2],
    /// The kind of file that it is afterward, and before.
    pub kinds: [Option<Kind>; 2],
    /// Whether the file is made (false) or deleted (true).
    pub change: Option<bool>,
    pub moves: Option<Move>,
    /// Whether the change itself is a binary patch.
    pub binary: bool,
    /// The bytes before the line that starts the hunks' own header.
    pub header: usize,
    /// The bytes up to the end of the last line that belongs to the header.
    pub known: usize,
}
/// What a patch, or a name in a directory, has the text of.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    File,
    /// The text is where the symbolic link leads.
    Link,
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Move {
    Rename,
    Copy,
}
/// The length of the data of a binary patch: up to two blocks, each with a line that says
/// its kind, and a blank line at its end.
fn binary_data(text: &[u8]) -> usize {
    let mut length = 0;
    let mut block = false;
    for row in text.split_inclusive(|&c| c == b'\n') {
        if !block && !row.starts_with(b"literal ") && !row.starts_with(b"delta ") {
            break;
        }
        block = !matches!(row, b"\n" | b"\r\n");
        length += row.len();
    }
    length
}
/// The two names after `diff --git`. Blanks in them make them ambiguous.
fn two_names(mut text: &[u8]) -> Option<[PathBuf; 2]> {
    let mut take = || {
        let name = if text.starts_with(b"\"") {
            let mut escaped = false;
            let end = text[1..].iter().position(|&c| {
                let end = c == b'"' && !escaped;
                escaped = c == b'\\' && !escaped;
                end
            })?;
            let (name, rest) = text.split_at(end + 2);
            text = rest;
            unquote(name).ok()?
        } else {
            let end = text.iter().position(|&c| c == b' ');
            let (name, rest) = text.split_at(end.unwrap_or(text.len()));
            text = rest;
            std::ffi::OsStr::from_bytes(name).into()
        };
        text = text.strip_prefix(b" ").unwrap_or(text);
        (!name.as_os_str().is_empty()).then_some(name)
    };
    let names = [take()?, take()?];
    text.is_empty().then_some(names)
}
pub(crate) fn git(chunk: &[u8]) -> io::Result<Option<Git>> {
    let mut rows = chunk.split_inclusive(|&c| c == b'\n');
    let Some(names) = rows.next().and_then(|r| r.strip_prefix(b"diff --git ")) else {
        return Ok(None);
    };
    let mut git = Git {
        names: two_names(names.trim_ascii_end()),
        ..Git::default()
    };
    // The names on the lines of a rename or a copy, without a first component.
    let mut said = [None, None];
    let mut moves = [None; 2];
    let mut pos = b"diff --git ".len() + names.len();
    git.known = pos;
    git.header = chunk.len();
    let mut rows = rows.peekable();
    while let Some(row) = rows.next() {
        // Hunks can follow without the two lines that name the files.
        let next = rows.peek().copied().unwrap_or_default();
        let hunk = || row.starts_with(b"@@ -") || row[0].is_ascii_digit() && commands(row, next);
        if row.starts_with(b"--- ") || row.starts_with(b"+++ ") || hunk() {
            git.header = pos;
            git.known = pos;
            break;
        }
        pos += row.len();
        if row.starts_with(b"GIT binary patch") {
            git.binary = true;
            git.known = pos + binary_data(&chunk[pos..]);
            break;
        }
        // What Git writes for a binary change without --binary.
        if row.starts_with(b"Binary files ") {
            git.binary = true;
            git.known = pos;
            break;
        }
        for (words, kind, new) in [
            (b"rename from ".as_slice(), Move::Rename, false),
            (b"rename to ", Move::Rename, true),
            (b"copy from ", Move::Copy, false),
            (b"copy to ", Move::Copy, true),
        ] {
            if let Some(name) = row.strip_prefix(words) {
                let name = name.trim_ascii_end();
                let name = if name.starts_with(b"\"") {
                    unquote(name)?
                } else {
                    std::ffi::OsStr::from_bytes(name).into()
                };
                let side = usize::from(new);
                said[side] = Some(Path::new(["a", "b"][side]).join(name));
                moves[side] = Some(kind);
            }
        }
        for (tag, reverse, change) in [
            (b"old mode ".as_slice(), true, false),
            (b"new mode ", false, false),
            (b"new file mode ", false, true),
            (b"deleted file mode ", true, true),
        ] {
            if let Some(mode) = row.strip_prefix(tag) {
                let side = usize::from(reverse);
                (git.kinds[side], git.modes[side]) = git_mode(mode);
                if change {
                    git.change = Some(reverse);
                }
            }
        }
        if let Some(rest) = row.strip_prefix(b"index ") {
            // The mode that a file has before and after.
            let mode = rest.splitn(2, |&c| c == b' ').nth(1).map(git_mode);
            if let Some((Some(kind), _)) = mode {
                git.kinds = [Some(kind); 2];
            }
        }
        const WORDS: [&[u8]; 11] = [
            b"index ",
            b"old mode ",
            b"new mode ",
            b"new file mode ",
            b"deleted file mode ",
            b"similarity index ",
            b"dissimilarity index ",
            b"rename from ",
            b"rename to ",
            b"copy from ",
            b"copy to ",
        ];
        if WORDS.iter().any(|w| row.starts_with(w)) {
            git.known = pos;
        }
    }
    git.moves = moves[0].filter(|_| moves[0] == moves[1]);
    if let (None, [Some(old), Some(new)]) = (&git.names, said) {
        git.names = Some([old, new]);
    }
    Ok(Some(git))
}

/// Why a name in a patch names no file to change.
#[derive(PartialEq)]
pub(crate) enum Unusable {
    /// It has no component left.
    Short,
    /// It leads out of the directory. The name is what is left of it.
    Dangerous(PathBuf),
    /// It leads through a symbolic link.
    Link(PathBuf),
}
/// The file that a name in the patch stands for. Never let it traverse a link or escape
/// its root. `is_link` tells whether a name is that of a link.
pub(crate) fn relative(
    p: &Path,
    strip: Option<usize>,
    is_link: impl Fn(&Path) -> bool,
) -> Result<PathBuf, Unusable> {
    let mut path = PathBuf::new();
    let parts = if let Some(n) = strip {
        p.components().skip(n).collect()
    } else {
        vec![Component::Normal(p.file_name().ok_or(Unusable::Short)?)]
    };
    let whole = || parts.iter().collect::<PathBuf>();
    let last = parts.len();
    let mut link = false;
    for (n, part) in (1..).zip(&parts) {
        match part {
            Component::Normal(s) => path.push(s),
            Component::CurDir => continue,
            _ => return Err(Unusable::Dangerous(whole())),
        }
        link |= n != last && is_link(&path);
    }
    if path.as_os_str().is_empty() {
        Err(Unusable::Short)
    } else if link {
        Err(Unusable::Link(path))
    } else {
        Ok(path)
    }
}
/// Add the files that a part of the patch names.
pub(crate) fn named(chunk: &[u8], git: Option<&Git>, strip: Option<usize>, to: &mut Vec<PathBuf>) {
    let rows = &chunk[git.map_or(0, |git| git.header)..];
    let rows = rows.split_inclusive(|&c| c == b'\n').take(3);
    let heads = rows.filter_map(|row| match row.strip_prefix(b"Index: ") {
        Some(name) => Some(std::ffi::OsStr::from_bytes(name.trim_ascii_end()).into()),
        None if [b"--- ", b"+++ ", b"*** "]
            .iter()
            .any(|h| row.starts_with(*h)) =>
        {
            Some(header(row).ok()?.0)
        }
        None => None,
    });
    let names = git.and_then(|git| git.names.clone());
    for name in names.into_iter().flatten().chain(heads) {
        to.extend(match strip {
            Some(n) => Some(name.components().skip(n).collect()),
            None => name.file_name().map(PathBuf::from),
        });
    }
}
/// Whether a line is text of a normal diff. That of an empty line has no blank after its mark
/// when diff ran with --suppress-blank-empty.
pub(crate) fn normal(line: &[u8]) -> bool {
    matches!(line, [b'<' | b'>', b' ' | b'\t' | b'\r' | b'\n', ..])
}
/// Whether a line is a command of an ed script, or one of a normal diff above its text.
fn commands(line: &[u8], next: &[u8]) -> bool {
    // The dots that an ed script takes off again.
    let dots = [b"s/.//\n".as_slice(), b"s/^\\.//\n"];
    if let Some(numbers) = dots.iter().find_map(|end| line.strip_suffix(*end)) {
        return numbers.iter().all(|b| b"0123456789,".contains(b));
    }
    let line = line.trim_ascii_end();
    let Some(at) = line.iter().position(|b| b"acdi".contains(b)) else {
        return false;
    };
    let numbers = |part: &[u8]| part.iter().all(|b| b.is_ascii_digit() || *b == b',');
    numbers(&line[..at]) && numbers(&line[at + 1..]) && (at + 1 == line.len() || normal(next))
}
pub(crate) fn hunks(data: &[u8]) -> Vec<usize> {
    let mut offsets = vec![];
    let mut pos = 0;
    let mut lines = data.split_inclusive(|&c| c == b'\n').peekable();
    while let Some(line) = lines.next() {
        let next = lines.peek().copied().unwrap_or_default();
        if line.starts_with(b"@@ ")
            || line.starts_with(b"***************")
            || line[0].is_ascii_digit() && commands(line, next)
        {
            offsets.push(pos)
        }
        pos += line.len();
    }
    offsets
}
/// The kind and the mode that Git writes as six octal digits. A submodule has neither: the
/// patch is then for a file with the line that names its commit.
fn git_mode(digits: &[u8]) -> (Option<Kind>, Option<u32>) {
    let digits = std::str::from_utf8(digits.trim_ascii_end());
    let mode = digits.ok().and_then(|d| u32::from_str_radix(d, 8).ok());
    match mode {
        // Subversion writes 120644.
        Some(mode) if mode & !0o777 == 0o120000 => (Some(Kind::Link), None),
        Some(mode) if mode & !0o777 == 0o100000 => (Some(Kind::File), Some(mode & 0o777)),
        _ => (None, None),
    }
}
/// Whether a line outside the hunks is no text of any file: it names one, or stands where
/// nothing else of a patch can.
fn outside_text(line: &[u8], between: bool) -> bool {
    let names: [&[u8]; 6] = [b"diff ", b"Index: ", b"--- ", b"+++ ", b"rename ", b"copy "];
    between && !matches!(line[0], b'<' | b'>') || names.iter().any(|name| line.starts_with(name))
}
/// An error that shows the line at this place of a patch.
fn wrong_line(what: &str, data: &[u8], pos: usize, line: &[u8]) -> io::Error {
    let number = 1 + data[..pos].iter().filter(|c| **c == b'\n').count();
    let line = String::from_utf8_lossy(line);
    super::invalid(format!("{what} at line {number}: {line}"))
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
    // Whether the line is text that an ed script adds.
    let mut added = false;
    // Whether an ed script has begun, whose next commands need no line number.
    let mut script = false;
    // A line that names one file alone, without the other one beside it.
    let mut alone = None;
    while let Some(line) = rows.next() {
        if added {
            added = line != b".\n";
            pos += line.len();
            continue;
        }
        if old > 0 || new > 0 {
            if line[0] != b'+' && line[0] != b'\\' {
                old = old.saturating_sub(1)
            }
            if line[0] != b'-' && line[0] != b'\\' {
                new = new.saturating_sub(1)
            }
        } else if outside_text(line, start.is_none() || unified || git_header) && line.contains(&0) {
            let number = 1 + data[..pos].iter().filter(|c| **c == b'\n').count();
            return Err(super::invalid(format!(
                "patch line {number} contains NUL byte"
            )));
        } else if script && line.starts_with(b"@@ -") {
            // A command of an ed script in front of it would be all that is carried out.
            return Err(wrong_line("malformed patch", data, pos, line));
        } else if line.starts_with(b"@@ ") {
            unified = true;
            if let Some(at) = alone.take().filter(|_| line.starts_with(b"@@ -")) {
                if let Some(begin) = start.replace(at) {
                    parts.push(&data[begin..at]);
                }
            }
            let mut counts = line.split(|&c| c == b' ').skip(1).map(|s| {
                std::str::from_utf8(s)
                    .ok()
                    .and_then(|s| s.split_once(',')?.1.parse().ok())
                    .unwrap_or(1)
            });
            old = counts.next().unwrap_or(0);
            new = counts.next().unwrap_or(0);
        } else if (line[0].is_ascii_digit() || script)
            && line.strip_suffix(b"\n").is_some_and(|l| {
                let command = l.last().is_some_and(|c| b"acdi".contains(c));
                command && l[..l.len() - 1].iter().all(|c| b"0123456789,".contains(c))
            })
        {
            script = true;
            added = !line.ends_with(b"d\n");
            // Text of a normal diff below it: its command has lost a number.
            if !added && rows.peek().is_some_and(|next| normal(next)) {
                return Err(wrong_line("missing line number", data, pos, line));
            }
        } else if script && line[0].is_ascii_digit() && normal(rows.peek().unwrap_or(&&b""[..])) {
            // Nothing of a normal diff can follow an ed script, which would pass it over.
            return Err(wrong_line("malformed patch", data, pos, line));
        } else if line.starts_with(b"diff ")
            || line.starts_with(b"Index: ")
            || unified
                && (matches!(line, b"\n" | b"\r\n")
                    // A blank line that was lost can stand before the next hunk.
                    && !rows.peek().is_some_and(|next| next.starts_with(b"@@ "))
                    || line == b"-- \n"
                    || line == b"--\n"
                    || line.starts_with(b"commit ")
                    || line.starts_with(b"From "))
        {
            git_header = line.starts_with(b"diff --git ");
            alone = None;
            unified = false;
            script = false;
            if let Some(begin) = start.take() {
                parts.push(&data[begin..pos]);
            }
            if git_header || line.starts_with(b"Index: ") {
                start = Some(pos);
            }
        } else if rows.peek().is_some_and(|next| {
            line.starts_with(b"--- ") && next.starts_with(b"+++ ")
                || !after_separator && line.starts_with(b"*** ") && next.starts_with(b"--- ")
        }) {
            unified = false;
            alone = None;
            if git_header {
                git_header = false;
            } else if let Some(begin) = start.replace(pos) {
                if !hunks(&data[begin..pos]).is_empty() {
                    parts.push(&data[begin..pos]);
                }
            }
        } else if (line.starts_with(b"--- ") || line.starts_with(b"+++ "))
            && !git_header
            && alone.is_none()
            && !(start.is_some() && !unified)
        {
            alone = Some(pos);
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
