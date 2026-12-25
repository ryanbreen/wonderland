//! The two tar formats of cpio. POSIX pax, ustar Interchange Format, and tar(5),
//! Old-Style Archive Format. The tar-formats golden shows the digits of each field.
use super::*;
use crate::tar::write::put;
use crate::tar::{block, checksum, entry, field, old_map, unsigned, valid, Block, Pax};

/// The most bytes a name has in its own field.
const NAME: usize = 100;
/// The most bytes of leading directories in ustar's prefix field.
const PREFIX: usize = 155;

/// The header of a member, or nothing when the format has no room for the member. That has
/// been said then.
pub fn header(format: Format, e: &Entry) -> Result<Option<Block>> {
    let refuse = |why: &str| report(&[b"cpio: ", &reporting::named(&e.name), why.as_bytes()]);
    let ustar = format == Format::Ustar;
    let flag = match e.kind() {
        FILE if e.hard => b'1',
        FILE => b'0',
        SYM => b'2',
        DIR => b'5',
        CHAR if ustar => b'3',
        BLOCK if ustar => b'4',
        FIFO if ustar => b'6',
        SOCKET if ustar => b'0',
        _ => {
            refuse(" not dumped: not a regular file\n");
            return Ok(None);
        }
    };
    let mut h = [0; 512];
    let mut name = &e.name[..];
    if name.len() > NAME {
        let start = &name[..name.len().min(PREFIX + 1)];
        let slash = start.iter().rposition(|&c| c == b'/');
        match slash.filter(|&n| ustar && n > 0 && name.len() - n - 1 <= NAME) {
            Some(n) => {
                put(&mut h[345..500], &name[..n]);
                name = &name[n + 1..];
            }
            None => {
                refuse(": file name too long\n");
                return Ok(None);
            }
        }
    }
    // The reference ends the target of a symbolic link within the field.
    if e.kind() == SYM && e.link.len() >= NAME {
        refuse(": symbolic link too long\n");
        return Ok(None);
    }
    put(&mut h[..NAME], name);
    put(&mut h[157..257], &e.link);
    h[156] = flag;
    let (major, minor) = if matches!(e.kind(), CHAR | BLOCK) {
        parts(e.rdev)
    } else {
        (0, 0)
    };
    for (at, digits, kind, value) in [
        (100, 7, "mode", u64::from(e.mode & 0o7777)),
        (108, 7, "uid", u64::from(e.uid)),
        (116, 7, "gid", u64::from(e.gid)),
        (124, 11, "size", e.stored),
        (136, 11, "mtime", e.mtime.0 as u64),
        (329, 7, "major", major),
        (337, 7, "minor", minor),
    ] {
        let max = (1u64 << (3 * digits)) - 1;
        if value > max {
            let why = format!(": value {kind} {value} out of allowed range 0..{max}\n");
            let told = refuse(&why);
            // The reference names no file that is too large, and stores a wrong size.
            return if kind == "size" { Err(told) } else { Ok(None) };
        }
        if at < 300 || ustar {
            put(&mut h[at..], format!("{value:0digits$o}").as_bytes());
        }
    }
    if ustar {
        put(&mut h[257..265], b"ustar\x0000");
        for (at, table, id) in [(265, Table::Users, e.uid), (297, Table::Groups, e.gid)] {
            let name = table.name_of(id).filter(|name| !name.is_empty());
            // The last byte of the field ends the name.
            let name = name.unwrap_or_else(|| id.to_string().into_bytes());
            put(&mut h[at..at + 31], &name);
        }
    }
    let sum = checksum(&h);
    put(&mut h[148..156], format!("{sum:07o}").as_bytes());
    Ok(Some(h))
}

/// Read a member of a tar archive. Long names come from the headers that GNU tar and pax
/// put before the member.
pub fn member(r: &mut Input<impl Read>) -> Result<Entry> {
    let mut extra = Pax::default();
    let mut budget = EXT_LIMIT;
    loop {
        let h = block(r)?;
        if !valid(&h) {
            return Err(bad("invalid header: checksum error"));
        }
        let size = unsigned(&h[124..136])?;
        if matches!(h[156], b'L' | b'K' | b'x' | b'X' | b'g') {
            let data = bytes(r, size, budget)?;
            budget = budget
                .checked_sub(data.len() + 512)
                .ok_or_else(|| bad("excess tar metadata"))?;
            skip(r, pad(size, 512))?;
            match h[156] {
                b'L' => extra.path = Some(field(&data).to_vec()),
                b'K' => extra.link = Some(field(&data).to_vec()),
                b'g' => {}
                _ => extra.parse(&data, None, None)?,
            }
            continue;
        }
        let mut e = entry(&h)?;
        extra.apply(&mut e, r)?;
        match h[156] {
            b'S' => {
                e.size = unsigned(&h[483..495])?;
                e.spans = Some(old_map(&h, r)?);
            }
            // The list of names in a folder of an incremental backup.
            b'D' => {
                skip(r, e.stored + pad(e.stored, 512))?;
                (e.size, e.stored) = (0, 0);
            }
            _ => {}
        }
        // Neither is a whole file: the rest of one from an earlier volume, and a label.
        e.letter = Some(h[156]).filter(|flag| matches!(flag, b'M' | b'V'));
        e.nlink = 1;
        return Ok(e);
    }
}
