//! PKWARE APPNOTE 6.3.10 §§4.3–4.6. Positions are absolute offsets in the
//! volumes put end to end. Validate the index and physical extents before output.
use super::*;
use std::io::SeekFrom;

/// No end-of-central-directory record: not a ZIP file, or a damaged one.
pub(super) const MISSING_END: &str = "missing ZIP end record";

// Little-endian fields (§4.3.3). Callers obtain the entire fixed header first.
pub(super) fn short(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
pub(super) fn long(b: &[u8], i: usize) -> u32 {
    u32::from(short(b, i)) | (u32::from(short(b, i + 2)) << 16)
}
pub(super) fn wide(b: &[u8], i: usize) -> u64 {
    u64::from(long(b, i)) | (u64::from(long(b, i + 4)) << 32)
}
pub(super) fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (item, rest) = data
        .split_at_checked(n)
        .ok_or_else(|| bad("short ZIP field"))?;
    *data = rest;
    Ok(item)
}
fn check(ok: bool) -> Result<()> {
    if !ok {
        return Err(bad("invalid ZIP directory"));
    }
    Ok(())
}
pub(super) fn at<const N: usize>(r: &mut (impl Read + Seek), position: u64) -> Result<[u8; N]> {
    r.seek(SeekFrom::Start(position))?;
    let mut buf = [0; N];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// How much of a file's end to search for the end record: its size with the longest comment,
/// and as much again for what a transfer or a tape has added behind it.
pub(super) const TAIL: u64 = 2 * (22 + u16::MAX as u64);

/// Where the end record is in the last bytes of a file. Its comment should end with the
/// file. Failing that, something was added behind the archive, and the last record in sight
/// is meant.
pub(super) fn last_record(tail: &[u8]) -> Option<usize> {
    let mut found = (0..tail.len().saturating_sub(21))
        .rev()
        .filter(|&i| tail[i..].starts_with(b"PK\x05\x06"));
    let whole = |i: &usize| i + 22 + usize::from(short(tail, i + 20)) == tail.len();
    found.clone().find(whole).or_else(|| found.next())
}

pub(super) struct Directory {
    pub entries: Vec<Member>,
    pub comment: Vec<u8>,
    /// Bytes in front of the first entry.
    pub stub: u64,
    /// How far all offsets were off, when a loose read corrected them.
    pub shift: u64,
    /// Entries whose local header has another CRC, from a loose read.
    pub mismatched: Vec<usize>,
}

impl Directory {
    #[cfg(test)]
    pub fn read(r: &mut (impl Read + Seek), work: &mut Work) -> Result<Self> {
        Self::read_with(r, work, &[0], false)
    }
    /// Read an archive whose volumes start at `starts`. A loose read is for
    /// repairs: it corrects offsets that are all off by the same distance.
    pub fn read_with(
        r: &mut (impl Read + Seek),
        work: &mut Work,
        starts: &[u64],
        loose: bool,
    ) -> Result<Self> {
        // §§4.3.14–16. The comment length is an unsigned short.
        let eof = r.seek(SeekFrom::End(0))?;
        let tail_len = eof.min(TAIL);
        work.charge(tail_len + 1)?;
        r.seek(SeekFrom::Start(eof - tail_len))?;
        let tail = bytes(r, tail_len, TAIL as usize)?;
        let pos = last_record(&tail).ok_or_else(|| bad(MISSING_END))?;
        let h = &tail[pos..];
        let comment = &h[22..];
        let comment = &comment[..comment.len().min(short(h, 20).into())];
        let mut end = eof - tail_len + pos as u64;
        let volume = usize::from(short(h, 4));
        let single = starts.len() == 1;
        check(volume + 1 == starts.len())?;
        let base = *starts
            .get(usize::from(short(h, 6)))
            .ok_or_else(|| bad("invalid ZIP directory"))?;
        let mut count = u64::from(short(h, 10));
        let mut size = u64::from(long(h, 12));
        let mut start = u64::from(long(h, 16));
        let locator = if end >= 20 {
            Some(at::<20>(r, end - 20)?)
        } else {
            None
        };
        if let Some(loc) = locator.filter(|l| l.starts_with(b"PK\x06\x07")) {
            check(long(&loc, 4) == 0 && long(&loc, 16) == 1)?;
            let offset = wide(&loc, 8);
            let z = at::<56>(r, offset)?;
            check(
                z.starts_with(b"PK\x06\x06")
                    && wide(&z, 4) >= 44
                    && offset
                        .checked_add(12)
                        .and_then(|v| v.checked_add(wide(&z, 4)))
                        == Some(end - 20),
            )?;
            check(wide(&z, 16) == 0 && wide(&z, 24) == wide(&z, 32))?;
            for (field, value, marker) in [
                (&mut count, wide(&z, 32), u16::MAX as u64),
                (&mut size, wide(&z, 40), u32::MAX as u64),
                (&mut start, wide(&z, 48), u32::MAX as u64),
            ] {
                check(*field == marker || *field == value)?;
                *field = value;
            }
            end = offset;
        }
        start = start
            .checked_add(base)
            .ok_or_else(|| bad("invalid ZIP directory"))?;
        let shift = start
            .checked_add(size)
            .and_then(|n| end.checked_sub(n))
            .ok_or_else(|| bad("invalid ZIP directory"))?;
        check(!single || short(h, 8) == short(h, 10))?;
        check(shift == 0 || loose && single)?;
        start += shift;
        // Each entry takes 46 bytes, and all of them are in the file.
        check(count <= size / 46)?;
        work.charge(size)?;
        r.seek(SeekFrom::Start(start))?;
        let central = bytes(r, size, usize::MAX)?;
        let mut rest = &central[..];
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let mut member = central_entry(&mut rest, starts)?;
            member.offset = member
                .offset
                .checked_add(shift)
                .ok_or_else(|| bad("invalid ZIP directory"))?;
            entries.push(member);
        }
        check(rest.is_empty())?;
        // Directory order controls listing and -p. Physical order bounds
        // each local header, payload, and descriptor by the next header.
        let mut order: Vec<_> = (0..entries.len()).collect();
        order.sort_unstable_by_key(|&i| entries[i].offset);
        let mut boundary = start;
        let mut mismatched = Vec::new();
        let mut near = ahead::Ahead::new(r);
        for i in order.into_iter().rev() {
            let entry = &mut entries[i];
            let offset = entry.offset;
            if !entry.locate(&mut near, boundary, work, loose)? {
                mismatched.push(i);
            }
            boundary = offset;
        }
        Ok(Self {
            entries,
            comment: comment.to_vec(),
            stub: boundary,
            shift,
            mismatched,
        })
    }
}

// §4.5.3 fields appear in sentinel order. §4.6, extended timestamp:
// flag bit 0 designates a modification time in the directory.
#[derive(Default)]
struct Extra<'a> {
    zip64: Option<&'a [u8]>,
    modified: Option<i64>,
}
impl<'a> Extra<'a> {
    fn parse(mut data: &'a [u8]) -> Result<Self> {
        let mut result = Self::default();
        while !data.is_empty() {
            let field = take(&mut data, 4)?;
            let value = take(&mut data, short(field, 2) as usize)?;
            match short(field, 0) {
                1 => check(result.zip64.replace(value).is_none())?,
                0x5455 if value.len() >= 5 && value[0] & 1 != 0 => {
                    result.modified = Some(long(value, 1) as i32 as i64);
                }
                _ => {}
            }
        }
        Ok(result)
    }
    fn expand(&mut self, n: u32) -> Result<u64> {
        if n != u32::MAX {
            return Ok(n.into());
        }
        let rest = self
            .zip64
            .as_mut()
            .ok_or_else(|| bad("missing Zip64 field"))?;
        Ok(wide(take(rest, 8)?, 0))
    }
}

// §§4.4.4–5 and 7. Bit 3 permits placeholder lengths in the local header.
pub(super) const DESCRIPTOR: u16 = 1 << 3;
/// The data of a member move from one archive to another as they are, whatever
/// their method. A masked directory lacks the names and the sizes, though.
fn readable(flags: u16) -> Result<()> {
    if flags & 1 << 13 != 0 {
        return Err(bad("the directory of the ZIP archive is encrypted"));
    }
    Ok(())
}

fn central_entry(data: &mut &[u8], starts: &[u64]) -> Result<Member> {
    // §§4.3.12 and 4.4.2–17. Unix creators store st_mode in the upper
    // attribute word. Preserve name bytes regardless of the language bit.
    let h = take(data, 46)?;
    check(h.starts_with(b"PK\x01\x02"))?;
    let flags = short(h, 8);
    let method = short(h, 10);
    readable(flags)?;
    let name = take(data, short(h, 28) as usize)?;
    check(!name.is_empty() && name.len() <= PATH_LIMIT && !name.contains(&0))?;
    let fields = take(data, short(h, 30) as usize)?;
    let mut extra = Extra::parse(fields)?;
    let comment = take(data, short(h, 32) as usize)?;
    let size = extra.expand(long(h, 24))?;
    let compressed = extra.expand(long(h, 20))?;
    let mut offset = extra.expand(long(h, 42))?;
    let disk = short(h, 34);
    if disk == u16::MAX {
        check(
            long(
                take(
                    extra
                        .zip64
                        .as_mut()
                        .ok_or_else(|| bad("missing Zip64 disk"))?,
                    4,
                )?,
                0,
            ) == 0,
        )?;
    } else {
        offset = starts
            .get(usize::from(disk))
            .and_then(|start| offset.checked_add(*start))
            .ok_or_else(|| bad("invalid ZIP directory"))?;
    }
    let unix = if h[5] == 3 {
        u32::from(short(h, 40))
    } else {
        0
    };
    let directory = name.ends_with(b"/") || unix & TYPE == DIR || h[38] & 0x10 != 0;
    let kind = if directory {
        DIR
    } else if unix & TYPE == SYM {
        SYM
    } else {
        FILE
    };
    // zip's stdin fixture records the pipe mode on the data member.
    // Materialize those bytes as a regular file.
    let pipe = unix & TYPE == crate::FIFO && kind == FILE;
    if unix & TYPE != 0 && unix & TYPE != kind && !pipe
        || directory && size != 0
        || kind == SYM && size > PATH_LIMIT as u64
    {
        return Err(bad("invalid ZIP file type or size"));
    }
    Ok(Member {
        creator: short(h, 4),
        needed: short(h, 6),
        attr: short(h, 36),
        external: long(h, 38),
        extra: fields.to_vec(),
        local_extra: (0, 0),
        name: name.to_vec(),
        comment: comment.to_vec(),
        flags,
        method,
        aes: None,
        offset,
        compressed,
        size,
        crc: long(h, 16),
        kind,
        modified: extra.modified.map(|t| extended(t, long(h, 12))),
        dos: long(h, 12),
    })
}

/// The fields of a local header that a reader needs in the directory, where they have the
/// same form: the name in Unicode, §4.6.9, and what WinZip's AES needs beside the password.
fn shared(mut fields: &[u8]) -> Result<Vec<u8>> {
    let mut kept = Vec::new();
    while !fields.is_empty() {
        let head = take(&mut fields, 4)?;
        let value = take(&mut fields, short(head, 2) as usize)?;
        if matches!(short(head, 0), 0x7075 | 0x9901) {
            kept.extend([head, value].concat());
        }
    }
    Ok(kept)
}

/// The CRC and the size behind data of a known length. The marker is optional.
fn described(r: &mut (impl Read + Seek), end: u64, packed: u64, big: bool) -> Option<(u32, u64)> {
    let mut data = Vec::new();
    r.seek(SeekFrom::Start(end)).ok()?;
    r.take(24).read_to_end(&mut data).ok()?;
    for start in [4, 0] {
        if start != 0 && !data.starts_with(b"PK\x07\x08") {
            continue;
        }
        let d = data.get(start..start + if big { 20 } else { 12 })?;
        let (found, size) = match big {
            true => (wide(d, 4), wide(d, 12)),
            false => (long(d, 4).into(), long(d, 8).into()),
        };
        if found == packed {
            return Some((long(d, 0), size));
        }
    }
    None
}

/// The CRC, compressed size, and size after data that start at `start`.
fn descriptor(r: &mut (impl Read + Seek), start: u64, big: bool) -> Result<(u32, u64, u64)> {
    let mut at = start;
    loop {
        r.seek(SeekFrom::Start(at))?;
        let mut data = Vec::new();
        r.take(64 << 10).read_to_end(&mut data)?;
        for (i, d) in data.windows(16).enumerate() {
            if !d.starts_with(b"PK\x07\x08") {
                continue;
            }
            let here = at + i as u64;
            let (packed, size) = if big {
                let d = self::at::<24>(r, here)?;
                (wide(&d, 8), wide(&d, 16))
            } else {
                (long(d, 8).into(), long(d, 12).into())
            };
            if packed == here - start {
                return Ok((long(d, 4), packed, size));
            }
        }
        if data.len() < 16 {
            return Err(bad("the data are cut off"));
        }
        at += data.len() as u64 - 15;
    }
}

impl Member {
    /// Read the directory entry at the current position, for a repair.
    pub(super) fn central(r: &mut (impl Read + Seek), room: u64, starts: &[u64]) -> Result<Self> {
        let mut data = Vec::new();
        r.take(room.min(46 + 3 * u64::from(u16::MAX)))
            .read_to_end(&mut data)?;
        central_entry(&mut &data[..], starts)
    }
    /// Read a local header at `at` without a directory. Its data have to
    /// end by `len`, the size of the file.
    pub(super) fn salvage(r: &mut (impl Read + Seek), at: u64, len: u64) -> Result<Self> {
        let h = self::at::<30>(r, at)?;
        let (flags, method) = (short(&h, 6), short(&h, 8));
        readable(flags)?;
        let name = bytes(r, short(&h, 26).into(), PATH_LIMIT)?;
        check(!name.is_empty() && !name.contains(&0))?;
        let fields = bytes(r, short(&h, 28).into(), u16::MAX as usize)?;
        let mut extra = Extra::parse(&fields)?;
        let mut size = extra.expand(long(&h, 22))?;
        let mut compressed = extra.expand(long(&h, 18))?;
        let mut crc = long(&h, 14);
        let extra_at = at + 30 + name.len() as u64;
        let offset = extra_at + fields.len() as u64;
        if flags & DESCRIPTOR != 0 {
            // §4.3.9: the CRC and the sizes follow the data. The header can
            // have the length of the data all the same. Without it, take the
            // first descriptor that agrees with its own position.
            let big = extra.zip64.is_some();
            let end = offset.saturating_add(compressed);
            match described(r, end, compressed, big).filter(|_| compressed != 0) {
                Some(found) => (crc, size) = found,
                None => match descriptor(r, offset, big) {
                    Ok(found) => (crc, compressed, size) = found,
                    Err(e) if compressed == 0 => return Err(e),
                    Err(_) => {}
                },
            }
        }
        if offset.checked_add(compressed).is_none_or(|end| end > len) {
            return Err(bad("the data are cut off"));
        }
        let kind = if name.ends_with(b"/") { DIR } else { FILE };
        Ok(Self {
            creator: 0,
            needed: short(&h, 4),
            attr: 0,
            external: 0,
            extra: shared(&fields)?,
            local_extra: (extra_at, fields.len() as u16),
            name,
            comment: Vec::new(),
            flags,
            method,
            aes: None,
            offset,
            compressed,
            size,
            crc,
            kind,
            modified: extra.modified.map(|t| extended(t, long(&h, 10))),
            dos: long(&h, 10),
        })
    }
    /// Find the data behind the local header. False means that the header has
    /// another CRC than the directory.
    fn locate(
        &mut self,
        r: &mut (impl Read + Seek),
        bound: u64,
        work: &mut Work,
        loose: bool,
    ) -> Result<bool> {
        // §§4.3.7–9. Use compressed size to locate the descriptor.
        let overlap = || bad("overlapping ZIP entries");
        let room = bound
            .checked_sub(self.offset)
            .filter(|&len| len >= 30)
            .ok_or_else(overlap)?;
        let h = at::<30>(r, self.offset)?;
        check(h.starts_with(b"PK\x03\x04"))?;
        check(short(&h, 6) == self.flags && short(&h, 8) == self.method)?;
        let len = short(&h, 26) as usize;
        let extra_len = short(&h, 28) as usize;
        let header = 30 + (len + extra_len) as u64;
        let space = room
            .checked_sub(header)
            .and_then(|n| n.checked_sub(self.compressed))
            .ok_or_else(overlap)?;
        work.charge(header)?;
        check(len == self.name.len() && bytes(r, len as u64, PATH_LIMIT)? == self.name)?;
        let ext = bytes(r, extra_len as u64, u16::MAX as usize)?;
        let mut extra = Extra::parse(&ext)?;
        let modified = extra.modified.map(|t| extended(t, self.dos));
        self.modified = self.modified.or(modified);
        let big = extra.zip64.is_some()
            || self.size > u32::MAX as u64
            || self.compressed > u32::MAX as u64;
        let size = extra.expand(long(&h, 22))?;
        let packed = extra.expand(long(&h, 18))?;
        let descriptor = self.flags & DESCRIPTOR != 0;
        let agrees = |local, central| local == central || descriptor && local == 0;
        let same = agrees(u64::from(long(&h, 14)), u64::from(self.crc));
        if !same && !loose {
            return Err(bad("inconsistent ZIP CRC"));
        }
        let sealed = self.flags & crypt::ENCRYPTED != 0;
        let data = if sealed {
            self.compressed.checked_sub(crypt::HEADER)
        } else {
            Some(self.compressed)
        };
        if data.is_none()
            || !agrees(size, self.size)
            || !agrees(packed, self.compressed)
            || self.method == 0 && data != Some(self.size)
        {
            return Err(bad("inconsistent ZIP sizes"));
        }
        self.offset += header;
        self.local_extra = (self.offset - extra_len as u64, extra_len as u16);
        if descriptor {
            r.seek(SeekFrom::Start(self.offset + self.compressed))?;
            let data = bytes(r, space.min(24), 24)?;
            let matches = |d: &[u8]| {
                d.len() >= if big { 20 } else { 12 }
                    && long(d, 0) == self.crc
                    && if big {
                        wide(d, 4) == self.compressed && wide(d, 12) == self.size
                    } else {
                        u64::from(long(d, 4)) == self.compressed
                            && u64::from(long(d, 8)) == self.size
                    }
            };
            // The CRC itself can equal the optional signature.
            if !matches(&data) && !data.strip_prefix(b"PK\x07\x08").is_some_and(matches) {
                return Err(bad("invalid ZIP data descriptor"));
            }
        }
        Ok(same)
    }
}
