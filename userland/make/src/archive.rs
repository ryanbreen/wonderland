//! Members of archives that ar(1) makes: `library(member)`.
use bu_messages::{text, tr, Message};
use crate::text::seen;
use crate::{
    text::{Map, Str},
    tree::{path, Time},
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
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
    let mut found = Map::default();
    let archive = scan(&mut File::open(path(library))?, |name, time, _| {
        let time = Time::try_from(time).unwrap_or(Time::MAX).saturating_mul(1_000_000_000);
        found.entry(name.into()).or_insert(time);
    })?;
    Ok(archive.then_some(found))
}

/// Set the time of a member. The whole message otherwise.
pub fn touch(library: &[u8], member: &[u8]) -> Result<(), Message> {
    let about = |error: io::Error| text!("touch: %s: %s", seen(library), crate::functions::reason_of(&error));
    let mut file = match File::options().read(true).write(true).open(path(library)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(tr!("touch: Archive '%s' does not exist", seen(library))),
        opened => opened.map_err(about)?,
    };
    let mut place = None;
    let archive = scan(&mut file, |name, _, at| {
        if name == member {
            place.get_or_insert(at);
        }
    });
    if !archive.map_err(about)? {
        return Err(tr!("touch: '%s' is not a valid archive", seen(library)));
    }
    let Some(place) = place else { return Err(tr!("touch: Member '%s' does not exist in '%s'", seen(member), seen(library))) };
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    file.seek(SeekFrom::Start(place + 16)).and_then(|_| file.write_all(format!("{seconds:<12}").as_bytes())).map_err(about)
}

/// Call `each` with the name of each member, its time, and the place of its header. Whether the
/// file is an archive.
fn scan(mut file: &mut File, mut each: impl FnMut(&[u8], u64, u64)) -> io::Result<bool> {
    let mut magic = [0; 8];
    if file.read_exact(&mut magic).is_err() || (magic != *b"!<arch>\n" && magic != *b"!<thin>\n") {
        return Ok(false);
    }
    let thin = magic == *b"!<thin>\n";
    let mut long: Vec<u8> = Vec::new();
    let mut header = [0; 60];
    loop {
        let place = file.stream_position()?;
        if file.read_exact(&mut header).is_err() {
            return Ok(true);
        }
        if header[58..] != *b"`\n" {
            return Ok(false);
        }
        let number = |text: &[u8]| -> Option<u64> { std::str::from_utf8(text).ok()?.trim_end().parse().ok() };
        let Some(mut size) = number(&header[48..58]) else { return Ok(false) };
        let odd = size % 2;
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
            each(&name, time, place);
        }
        if held {
            file.seek(SeekFrom::Current(i64::try_from(size + odd).unwrap_or(i64::MAX)))?;
        }
    }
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
