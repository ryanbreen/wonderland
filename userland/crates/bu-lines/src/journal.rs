//! What a copy for -r has inside: the text as it was when the copy was started, or the file
//! that has it, and after that each change. So keeping a change takes as long as the change,
//! and not as long as the text.
use super::{
    buffer::{hunks::Hunk, Buffer, Line, Lines, Text},
    files::Disk,
    format::Form,
};
use std::{ffi::OsStr, fs, io, os::unix::ffi::OsStrExt};

// Private format v4: signature, Unix nanoseconds (u128 LE), absolute pathname terminated by
// NUL, then parts. Each has its letter, its length (u64 LE), the CRC-32 of the rest of it
// (u32 LE), a line for the form of the file, and
// T: the text with a newline after each line,
// F: the size of the file (u64 LE) and when it was written, in seconds and nanoseconds (i64
//    LE), and its absolute pathname. The text is what that file has,
// E: for each place that is another, from the first on, its row, how many lines went away, how
//    many bytes came (u64 LE), and these bytes, with a newline after each line.
pub(crate) const MAGIC: &[u8] = b"Wonderland ex recovery 4\n";
pub(crate) const HEAD: usize = 1 + size_of::<u64>() + size_of::<u32>();

/// The file that a text was read from, or was written to as a whole.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub path: Vec<u8>,
    pub disk: Disk,
    pub form: Form,
    /// The version of the text that the file has.
    pub version: u64,
}

impl Source {
    /// Whether the file is still what it was.
    pub fn is_there(&self) -> bool {
        Disk::now(&self.path) == self.disk
    }
}

/// The text that a copy keeps.
pub(crate) struct Kept {
    pub text: Vec<u8>,
    pub form: Form,
    /// The copy needs the file that it is of, and that is another one now.
    pub changed: bool,
}

fn part(kind: u8, form: Form, write: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut part = vec![0; HEAD];
    part.extend_from_slice(form.line().as_bytes());
    write(&mut part);
    let sum = bu_crc::crc32(0, &part[HEAD..]);
    let length = (part.len() - HEAD) as u64;
    part[0] = kind;
    part[1..HEAD - 4].copy_from_slice(&length.to_le_bytes());
    part[HEAD - 4..HEAD].copy_from_slice(&sum.to_le_bytes());
    part
}

/// All of a text.
pub(crate) fn whole(buffer: &Buffer) -> Vec<u8> {
    part(b'T', buffer.form, |part| part.extend(buffer.bytes()))
}

/// The file that has the text, if it can be told from others.
pub(crate) fn from_file(source: &Source) -> Option<Vec<u8>> {
    let Disk::File([_, _, size], (seconds, nanoseconds)) = source.disk else {
        return None;
    };
    Some(part(b'F', source.form, |part| {
        part.extend(size.to_le_bytes());
        part.extend(seconds.to_le_bytes());
        part.extend(nanoseconds.to_le_bytes());
        part.extend_from_slice(&source.path);
    }))
}

/// The places where a text is another.
pub(crate) fn edits(buffer: &Buffer, hunks: &[Hunk]) -> Vec<u8> {
    let new = |hunk: &Hunk| buffer.lines.range(hunk.rows()).map(|line| &line.text[..]);
    let hunks = hunks.iter().map(|hunk| (hunk.at, hunk.old, new(hunk)));
    replaced(buffer.form, hunks)
}
/// The same of rows, how many others were there, and the lines that are there now.
pub(crate) fn replaced<'a>(
    form: Form,
    hunks: impl Iterator<Item = (usize, usize, impl Iterator<Item = &'a [u8]>)>,
) -> Vec<u8> {
    part(b'E', form, |part| {
        for (at, old, new) in hunks {
            let start = part.len();
            part.extend((at as u64).to_le_bytes());
            part.extend((old as u64).to_le_bytes());
            part.extend([0; 8]);
            let first = part.len();
            for line in new {
                part.extend_from_slice(line);
                part.push(b'\n');
            }
            let length = (part.len() - first) as u64;
            part[start + 16..first].copy_from_slice(&length.to_le_bytes());
        }
    })
}

fn take<'a>(data: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (taken, rest) = data.split_at_checked(count)?;
    *data = rest;
    Some(taken)
}
fn number(data: &mut &[u8]) -> Option<u64> {
    let bytes = take(data, size_of::<u64>())?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

/// How many bytes the first part has, which starts with these.
pub(crate) fn first_part(head: [u8; HEAD]) -> Option<u64> {
    let length = number(&mut &head[1..])?;
    length.checked_add(HEAD as u64)
}

/// The next part: its kind, its form, and the rest. A crash can leave one that is not complete.
fn next<'a>(data: &mut &'a [u8]) -> Option<(u8, Form, &'a [u8])> {
    let kind = take(data, 1)?[0];
    let length = usize::try_from(number(data)?).ok()?;
    let sum = u32::from_le_bytes(take(data, 4)?.try_into().ok()?);
    let part = take(data, length)?;
    if bu_crc::crc32(0, part) != sum {
        return None;
    }
    let end = part.iter().position(|&b| b == b'\n')?;
    Some((kind, Form::from_line(&part[..end])?, &part[end + 1..]))
}

fn lines(data: &[u8]) -> impl Iterator<Item = Line> {
    Text::lines(data.to_vec()).map(|text| Line { id: 0, text })
}

/// The text of the file that a copy is of, and whether that is another file now.
fn file_text(form: Form, mut part: &[u8]) -> Option<(Vec<u8>, bool)> {
    let size = number(&mut part)?;
    let time = (number(&mut part)? as i64, number(&mut part)? as i64);
    let Disk::File([_, _, now], written) = Disk::now(part) else {
        return Some((Vec::new(), true));
    };
    // Its device can have another number after the system has started again.
    let same = (now, written) == (size, time);
    let data = fs::read(OsStr::from_bytes(part));
    let text = data.ok().and_then(|data| form.text(data));
    Some(match text {
        Some(text) => (text, !same),
        None => (Vec::new(), true),
    })
}

/// Whether each part of a copy is complete.
pub(crate) fn is_whole(mut data: &[u8]) -> bool {
    let any = !data.is_empty();
    while !data.is_empty() {
        if next(&mut data).is_none() {
            return false;
        }
    }
    any
}

/// Make the text out of the parts of a copy, as far as they are complete.
pub(crate) fn read(mut data: &[u8]) -> io::Result<Kept> {
    let wrong = || io::Error::from(io::ErrorKind::InvalidData);
    let (kind, mut form, first) = next(&mut data).ok_or_else(wrong)?;
    let mut changed = false;
    let mut text: Lines = match kind {
        b'T' => lines(first).collect(),
        b'F' => {
            let (text, other) = file_text(form, first).ok_or_else(wrong)?;
            changed = other;
            lines(&text).collect()
        }
        _ => return Err(wrong()),
    };
    while let Some((b'E', now, mut part)) = next(&mut data) {
        form = now;
        while !part.is_empty() {
            let mut hunk = || {
                let at = usize::try_from(number(&mut part)?).ok()?;
                let old = usize::try_from(number(&mut part)?).ok()?;
                let length = usize::try_from(number(&mut part)?).ok()?;
                Some((at, old, take(&mut part, length)?))
            };
            let (at, old, new) = hunk().ok_or_else(wrong)?;
            // In a file that is another one now, the lines that were typed are still worth
            // having, as close to their place as there is one.
            let at = at.min(text.len());
            let old = old.min(text.len() - at);
            text.splice(at..at + old, lines(new).collect());
        }
    }
    let mut data = Vec::new();
    for line in text.iter() {
        data.extend_from_slice(&line.text);
        data.push(b'\n');
    }
    Ok(Kept {
        text: data,
        form,
        changed,
    })
}
