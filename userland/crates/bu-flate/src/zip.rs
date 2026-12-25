//! Single-file conversion as in the GNU gzip manual §1. Signatures,
//! flag bits, sizes, and field offsets follow PKWARE APPNOTE §§4.3.7–16,
//! 4.4.4–5, and 4.5.3. Skip the archive name before decoding.
use super::*;

fn word(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes([b[p], b[p + 1]])
}
fn long(b: &[u8], p: usize) -> u32 {
    u32::from(word(b, p)) | (u32::from(word(b, p + 2)) << 16)
}
fn skip(input: &mut impl Read, n: u64, work: &mut Work) -> io::Result<()> {
    work.charge(n)?;
    if io::copy(&mut input.take(n), &mut io::sink())? != n {
        return Err(corrupt());
    }
    Ok(())
}

/// What follows the first entry of an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rest {
    /// The directory, or the end of an archive that is cut short.
    Nothing,
    Entries,
    /// Bytes that can hide more entries.
    Unknown,
}

/// Expand the first entry of an archive, and say what follows. That has no part
/// in the entry, so an archive that is cut short there, or damaged, still gives
/// it.
pub fn unzip(
    input: &mut impl BufRead,
    out: &mut impl Write,
    work: &mut Work,
) -> io::Result<(Stats, Rest)> {
    let h = read::<30>(input)?;
    if long(&h, 0) != 0x04034b50 {
        return Err(corrupt());
    }
    let flags = word(&h, 6);
    if flags & 1 != 0 {
        return Err(invalid("encrypted zip file"));
    }
    let descriptor = flags & 8 != 0;
    let method = word(&h, 8);
    let header = 30 + u64::from(word(&h, 26)) + u64::from(word(&h, 28));
    skip(input, header - 30, work)?;
    let mut checked = framing::Checked {
        out,
        stats: Stats {
            header,
            members: 1,
            ..Stats::default()
        },
        format: Format::Gzip,
    };
    let mut crc = long(&h, 14);
    let mut length = long(&h, 22);
    let mut compressed = long(&h, 18);
    // Take counts consumed bytes, including bit-reader lookahead only
    // once it has been consumed. Do not allocate from a declared size.
    let mut payload = input.by_ref().take(u64::MAX);
    match method {
        8 => inflate::Inflater::new().inflate(&mut payload, &mut checked, WINDOW, work)?,
        // Nothing delimits stored data in front of a descriptor.
        0 if !descriptor && length == compressed => {
            work.charge(length.into())?;
            if io::copy(&mut payload.by_ref().take(length.into()), &mut checked)?
                != u64::from(length)
            {
                return Err(corrupt());
            }
        }
        _ => return Err(invalid("unsupported zip compression method")),
    }
    let consumed = u64::MAX - payload.limit();
    if descriptor {
        crc = u32::from_le_bytes(read(input)?);
        if crc == 0x08074b50 {
            crc = u32::from_le_bytes(read(input)?);
        }
        // gzip 1.13 interprets a streaming descriptor as 32-bit even
        // with ZIP64 sentinels (gzip/suite/inputs/zip.in).
        let fields = read::<8>(input)?;
        compressed = long(&fields, 0);
        length = long(&fields, 4);
    }
    checked.stats.verify(crc, length)?;
    if u64::from(compressed) != consumed {
        return Err(corrupt());
    }
    let mut next = Vec::new();
    input.take(12).read_to_end(&mut next)?;
    let mut next = next.as_slice();
    // An empty entry agrees with the first half of a 64-bit descriptor (APPNOTE
    // 4.3.9.2), whose last field, the size, is still to come.
    if descriptor {
        let size = checked.stats.size.to_le_bytes();
        next = next.strip_prefix(&size).unwrap_or(next);
    }
    let rest = match next {
        [b'P', b'K', 3, 4, ..] => Rest::Entries,
        [b'P', b'K', 1, 2, ..] | [] | [_] | [_, _] | [_, _, _] => Rest::Nothing,
        _ => Rest::Unknown,
    };
    Ok((checked.stats, rest))
}
