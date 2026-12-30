//! Members of archives that ar(1) makes: `library(member)`.
use crate::{
    text::{Map, Str},
    tree::{path, Time},
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};

/// The archive and the member of a name, if it is one of these.
pub fn parts(name: &[u8]) -> Option<(&[u8], &[u8])> {
    let inner = name.strip_suffix(b")")?;
    let open = bu_bytes::find_byte(inner, b'(').filter(|&open| open > 0)?;
    let (library, member) = (&inner[..open], &inner[open + 1..]);
    (!member.is_empty()).then_some((library, member))
}

/// The members of an archive with their times. Nothing means that the file is no archive.
pub fn members(library: &[u8]) -> io::Result<Option<Map<Str, Time>>> {
    let mut file = File::open(path(library))?;
    let mut magic = [0; 8];
    if file.read_exact(&mut magic).is_err() || (magic != *b"!<arch>\n" && magic != *b"!<thin>\n") {
        return Ok(None);
    }
    let thin = magic == *b"!<thin>\n";
    let mut found = Map::default();
    let mut long: Vec<u8> = Vec::new();
    let mut header = [0; 60];
    while file.read_exact(&mut header).is_ok() {
        if header[58..] != *b"`\n" {
            return Ok(None);
        }
        let number = |text: &[u8]| -> Option<u64> { std::str::from_utf8(text).ok()?.trim_end().parse().ok() };
        let Some(mut size) = number(&header[48..58]) else { return Ok(None) };
        let time = number(&header[16..28]).unwrap_or(0);
        let raw = crate::text::trim_end(&header[..16]);
        let mut held = true;
        if raw == b"//" {
            (&mut file).take(size).read_to_end(&mut long)?;
            if size % 2 == 1 {
                file.seek(SeekFrom::Current(1))?;
            }
            continue;
        }
        let name: Option<Vec<u8>> = if matches!(raw, b"/" | b"/SYM64/" | b"__.SYMDEF" | b"__.SYMDEF SORTED") {
            None
        } else if let Some(length) = raw.strip_prefix(b"#1/").and_then(number) {
            // BSD puts a long name in front of the member's bytes.
            let mut name = Vec::new();
            (&mut file).take(length).read_to_end(&mut name)?;
            size = size.saturating_sub(length);
            while name.last() == Some(&0) {
                name.pop();
            }
            Some(name)
        } else if let Some(offset) = raw.strip_prefix(b"/").and_then(number) {
            held = !thin;
            let start = usize::try_from(offset).unwrap_or(usize::MAX);
            let rest = long.get(start..).unwrap_or(b"");
            let end = bu_bytes::find_byte(rest, b'\n').unwrap_or(rest.len());
            Some(rest[..end].strip_suffix(b"/").unwrap_or(&rest[..end]).to_vec())
        } else {
            held = !thin;
            Some(raw.strip_suffix(b"/").unwrap_or(raw).to_vec())
        };
        if let Some(name) = name.filter(|name| !name.starts_with(b"__.SYMDEF")) {
            let time = Time::try_from(time).unwrap_or(Time::MAX).saturating_mul(1_000_000_000);
            found.entry(name.into()).or_insert(time);
        }
        if held {
            file.seek(SeekFrom::Current(i64::try_from(size + size % 2).unwrap_or(i64::MAX)))?;
        }
    }
    Ok(Some(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_needs_an_archive() {
        assert_eq!(parts(b"lib.a(x.o)"), Some((&b"lib.a"[..], &b"x.o"[..])));
        assert_eq!(parts(b"(x.o)"), None);
        assert_eq!(parts(b"lib.a()"), None);
        assert_eq!(parts(b"lib.a"), None);
    }
}
