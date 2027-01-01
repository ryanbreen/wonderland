//! What an archive says about itself, read so that one damaged part does not
//! hide the rest. The other ZIP tools write archives, and refuse a damaged
//! one as a whole; unzip reports each part and goes on with the next.
//!
//! Field numbers are those of PKWARE APPNOTE 6.3.10. What goes wrong in which
//! words comes from captures of archives with one field changed.
use super::*;
use crate::zip::directory::{at, last_record, long, short, take, wide, DESCRIPTOR, TAIL};
use bu_locale::charset::CODE_PAGE_850;
use std::borrow::Cow;
use std::io::SeekFrom;

/// The flag of a name in UTF-8.
const UTF8: u16 = 1 << 11;
/// The version of the format that a member may ask for, times ten.
const VERSION: u16 = 63;
/// An archive without its last record is none, or not whole.
pub(super) const NO_END: &[u8] = b"  End-of-central-directory signature not found.  Either this file is not
  a zipfile, or it constitutes one disk of a multi-part archive.  In the
  latter case the central directory and zipfile comment will be found on
  the last disk(s) of this archive.
";

pub(super) struct Found {
    /// The member, whose name is the one to list, match, and extract.
    pub entry: Member,
    /// The name as the central directory has it.
    pub raw: Vec<u8>,
    /// Its place in the directory, from 1.
    pub number: usize,
    /// Where the directory has its local header, in which volume.
    pub offset: u64,
    pub volume: u16,
    /// The length of the comment in the directory.
    pub comment: usize,
    /// -L changed the case of the name.
    pub lower: bool,
    /// What to say before the member is used.
    pub notes: Vec<Note>,
    /// The directory has a Unicode name that is not for this member.
    pub misnamed: Option<Note>,
    /// The directory has extra fields for it.
    pub extended: bool,
    /// Why there is no way to its data.
    pub flaw: Option<Note>,
    /// Why this program can't unpack it.
    pub unsupported: Option<String>,
    /// Damage to an extra field, which only a test reports.
    pub fields: Option<String>,
    pub accessed: Option<i64>,
    pub owner: Option<(u32, u32)>,
}

#[derive(Default)]
pub(super) struct Survey {
    pub entries: Vec<Found>,
    pub comment: Vec<u8>,
    pub notes: Vec<Note>,
    /// Why there are no totals: the directory ends too early.
    pub broken: Option<Note>,
    /// What to say at the end: something else stands behind the directory.
    pub unfinished: Option<Note>,
    /// How many members the last record gives.
    pub count: u64,
    /// What else it gives.
    pub record: fields::Record,
    /// The numbers of this volume and of the one where the directory starts.
    pub volumes: (u32, u32),
    /// The archive has no members and says so.
    pub empty: bool,
    /// Where the directory starts.
    start: u64,
    /// How far all offsets are off.
    shift: i64,
    /// Where the volumes of a split archive start, if all of them are here.
    pub starts: Vec<u64>,
}

/// The extra fields of a header, §4.5, as far as they can be read.
#[derive(Default)]
struct Fields<'a> {
    zip64: Option<&'a [u8]>,
    modified: Option<i64>,
    accessed: Option<i64>,
    owner: Option<(u32, u32)>,
    unicode: Option<&'a [u8]>,
    aes: Option<crypt::Strength>,
    damage: Option<String>,
}
impl<'a> Fields<'a> {
    fn read(mut data: &'a [u8]) -> Self {
        let mut f = Self::default();
        let time = |v: &[u8], i: usize| i64::from(long(v, i) as i32);
        while data.len() >= 4 {
            let (id, len) = (short(data, 0), usize::from(short(data, 2)));
            let rest = &data[4..];
            let Some((v, next)) = rest.split_at_checked(len) else {
                f.damage = Some(format!(
                    "EF block length ({len} bytes) exceeds remaining EF data ({} bytes)",
                    rest.len()
                ));
                return f;
            };
            match (id, len) {
                (1, _) => f.zip64 = f.zip64.or(Some(v)),
                // §4.6, universal time. The flags say which times a local
                // header has; a central one has at most the first.
                (0x5455, 1..) => {
                    let mut times = v[1..].chunks_exact(4);
                    f.modified = (v[0] & 1 != 0).then(|| times.next()).flatten().map(|t| time(t, 0));
                    f.accessed = (v[0] & 2 != 0).then(|| times.next()).flatten().map(|t| time(t, 0));
                }
                // Info-ZIP's old Unix field, and the one after it.
                (0x5855, 8..) => {
                    f.accessed = f.accessed.or(Some(time(v, 0)));
                    f.modified = f.modified.or(Some(time(v, 4)));
                    if len >= 12 {
                        f.owner = f.owner.or(Some((short(v, 8).into(), short(v, 10).into())));
                    }
                }
                (0x7855, 4..) => f.owner = Some((short(v, 0).into(), short(v, 2).into())),
                (0x7875, 1..) if v[0] == 1 => f.owner = owner(&v[1..]).or(f.owner),
                (0x7075, _) => f.unicode = Some(v),
                (0x9901, _) => f.aes = crypt::Strength::read(v),
                _ => (),
            }
            data = next;
        }
        f
    }
    /// A size or an offset: §4.5.3 keeps those that need it in the extra field,
    /// in the order of the header.
    fn expand(&mut self, n: u32) -> u64 {
        let wide_one = (n == u32::MAX)
            .then_some(self.zip64.as_mut())
            .flatten()
            .and_then(|rest| take(rest, 8).ok());
        wide_one.map_or(n.into(), |v| wide(v, 0))
    }
}

/// Info-ZIP's Unix field of any width: the size of a number and the number,
/// first for the user and then for the group.
fn owner(mut v: &[u8]) -> Option<(u32, u32)> {
    let mut id = || {
        let len = take(&mut v, 1).ok()?[0];
        let digits = take(&mut v, len.into()).ok()?;
        let n = digits.iter().rev().try_fold(0u64, |n, &b| Some(n.checked_mul(256)? | u64::from(b)));
        u32::try_from(n?).ok()
    };
    Some((id()?, id()?))
}

/// The methods that this program can't unpack, with the names that the
/// reference has for some of them.
fn unsupported(method: u16) -> Option<String> {
    let name = match method {
        0 | 1 | 6 | 8 | 9 | 12 | 14 | 95 => return None,
        2..=5 => "reduce",
        7 => "tokenize",
        10 => "DCL implode",
        18 => "IBM/Terse",
        19 => "IBM LZ77",
        97 => "WavPack",
        98 => "PPMd",
        _ => return Some(format!("unsupported compression method {method}")),
    };
    Some(format!("`{name}' method not supported"))
}

/// The name in a Unicode field, §4.6.9. It counts only for the name whose
/// checksum it has. -UU does without it. Like any name it can be any bytes.
fn checked<'a>(
    field: Option<&'a [u8]>,
    raw: &[u8],
    o: &Options,
) -> std::result::Result<Option<&'a [u8]>, Note> {
    let Some(field) = field.filter(|_| o.unicode < 2) else {
        return Ok(None);
    };
    let name = field.split_at_checked(5).and_then(|(head, name)| {
        let good = head[0] == 1 && long(head, 1) == bu_crc::crc32(0, raw);
        name.split(|&b| b == 0).next().filter(|s| good && !s.is_empty())
    });
    let text: &[u8] = match field.first() {
        Some(2..) => b"\nwarning:  Unicode Path version > 1\n",
        _ => b"\nwarning:  Unicode Path checksum invalid\n",
    };
    name.map(Some).ok_or_else(|| Note(text.to_vec(), 0))
}

/// Characters outside ASCII as -U writes them.
fn escaped(name: &[u8]) -> Vec<u8> {
    let mut out = String::new();
    for c in String::from_utf8_lossy(name).chars() {
        match u32::from(c) {
            0..0x80 => out.push(c),
            n @ 0x80..0x1_0000 => out.push_str(&format!("#U{n:04x}")),
            n => out.push_str(&format!("#L{n:06x}")),
        }
    }
    out.into_bytes()
}

/// The text of a name or a comment. Programs of MS-DOS, OS/2, and Windows wrote
/// code page 850 or something close to it. The reference turns that into
/// Latin-1. It does so to UTF-8 as well, which later programs of these systems
/// write, and to characters that Latin-1 lacks. That text stays as it is here.
fn converted(text: &[u8], creator: u16) -> Cow<'_, [u8]> {
    // MS-DOS, OS/2, and version 5.0 of Windows NT.
    let foreign = matches!(creator >> 8, 0 | 6) || creator == 0x0b32;
    if !foreign || std::str::from_utf8(text).is_ok() {
        return text.into();
    }
    let latin = |&b: &u8| match b.checked_sub(128) {
        Some(high) => u8::try_from(CODE_PAGE_850[usize::from(high)]).ok(),
        None => Some(b),
    };
    text.iter().map(latin).collect::<Option<Vec<u8>>>().map_or(text.into(), Cow::from)
}

/// The way back for a password. None: it is the same, or has no such form.
pub(super) fn to_dos(password: &[u8]) -> Option<Vec<u8>> {
    let byte = |&b: &u8| match b {
        0..=127 => Some(b),
        _ => (128..=255).zip(CODE_PAGE_850).find(|(_, c)| **c == u16::from(b)).map(|(own, _)| own),
    };
    let other = password.iter().map(byte).collect::<Option<Vec<u8>>>()?;
    (other != password).then_some(other)
}

/// The next member of the directory, §4.3.12. `starts` has the volumes of a split
/// archive.
fn member(data: &mut &[u8], number: usize, starts: &[u64], o: &Options) -> Option<Found> {
    let h = take(data, 46).ok()?;
    let raw = take(data, short(h, 28).into()).ok()?;
    let extra = take(data, short(h, 30).into()).ok()?;
    let comment = take(data, short(h, 32).into()).ok()?;
    let mut fields = Fields::read(extra);
    let size = fields.expand(long(h, 24));
    let compressed = fields.expand(long(h, 20));
    let stored = fields.expand(long(h, 42));
    let mut offset = stored;
    if starts.len() > 1 {
        // A place behind any file is reported as a bad one.
        let start = starts.get(usize::from(short(h, 34)));
        offset = start.map_or(u64::MAX, |start| start.saturating_add(offset));
    }
    let (creator, needed) = (short(h, 4), short(h, 6));
    let (flags, method) = (short(h, 8), short(h, 10));
    let external = long(h, 38);
    // §4.4.17 has no NUL in a name, and the reference reads up to one.
    let mut name = converted(raw.split(|&b| b == 0).next()?, creator).into_owned();
    let mut misnamed = None;
    // §4.4.4: bit 11 says that the name is UTF-8. The reference takes it so only from a
    // member with extra fields.
    let flagged = flags & 1 << 11 != 0 && !extra.is_empty() && o.unicode < 2;
    let mut unicode = flagged;
    if flagged {
        name = raw.split(|&b| b == 0).next()?.to_vec();
        if o.unicode == 1 && std::str::from_utf8(&name).is_ok() {
            name = escaped(&name);
        }
    }
    match checked(fields.unicode, raw, o) {
        Ok(Some(better)) => {
            unicode = true;
            name = if o.unicode == 1 { escaped(better) } else { better.to_vec() };
        }
        Ok(None) => (),
        Err(note) => misnamed = Some(note),
    }
    let system = creator >> 8;
    // The systems whose names -L changes, from a capture of all of them.
    let lower = o.lower > 1 || o.lower == 1 && matches!(system, 0 | 2 | 4 | 9 | 10 | 15 | 17);
    // It leaves a name in Unicode as it is.
    if lower && !unicode {
        name.make_ascii_lowercase();
    }
    let version = needed & 0xff;
    let too_new = (version > VERSION).then(|| {
        let (major, minor) = (version / 10, version % 10);
        let (ours, part) = (VERSION / 10, VERSION % 10);
        format!("need PK compat. v{major}.{minor} (can do v{ours}.{part})")
    });
    // §4.4.4: strong encryption, and a directory without its values.
    let sealed = flags & (1 << 6 | 1 << 13) != 0;
    let strong = sealed.then(|| "strong encryption is not supported".to_string());
    let aes = fields.aes.take().filter(|_| method == crypt::AES && flags & crypt::ENCRYPTED != 0);
    let packing = aes.as_ref().map_or(method, |aes| aes.method);
    let unix = external >> 16;
    let link = matches!(system, 3 | 19) && unix & TYPE == SYM && size != 0;
    let kind = if name.ends_with(b"/") {
        DIR
    } else if link {
        SYM
    } else {
        FILE
    };
    Some(Found {
        entry: Member {
            creator,
            needed,
            attr: short(h, 36),
            external,
            extra: if o.mode == Mode::Info { extra.to_vec() } else { Vec::new() },
            local_extra: (0, 0),
            name,
            comment: converted(comment, creator).into_owned(),
            flags,
            method,
            aes,
            offset,
            compressed,
            size,
            crc: long(h, 16),
            kind,
            modified: fields.modified.map(|t| extended(t, long(h, 12))),
            dos: long(h, 12),
        },
        raw: raw.to_vec(),
        number,
        offset: stored,
        volume: short(h, 34),
        comment: comment.len(),
        lower,
        notes: Vec::new(),
        misnamed,
        extended: !extra.is_empty(),
        flaw: None,
        unsupported: too_new.or(strong).or_else(|| unsupported(packing)),
        fields: fields.damage,
        accessed: fields.accessed,
        owner: fields.owner,
    })
}

/// Where the volumes start in a file that has them all one after the other. They
/// have the same size, except for the last one, and `start` counts from the one
/// that the directory starts in. Only one: this is no such file.
fn joined(
    r: &mut (impl Read + Seek),
    (end, start, size): (u64, u64, u64),
    (last, first): (u32, u32),
) -> Result<Vec<u64>> {
    let before = end.checked_sub(size).and_then(|at| at.checked_sub(start));
    let before = before.unwrap_or_default();
    let count = u64::from(first);
    if count == 0 || before == 0 || before % count != 0 || !(first..1 << 16).contains(&last) {
        return Ok(vec![0]);
    }
    // §8.5.3 has a mark in front of the first volume.
    if &at::<4>(r, 0)? != b"PK\x07\x08" {
        return Ok(vec![0]);
    }
    Ok((0..=u64::from(last)).map(|n| n * (before / count)).collect())
}

impl Survey {
    /// None: there is no end record. `name` is for the notes, and `starts` has
    /// the volumes that `r` consists of. If it is empty, `r` is the last volume and
    /// nothing else.
    pub fn read(
        r: &mut (impl Read + Seek),
        work: &mut Work,
        name: &[u8],
        starts: Vec<u64>,
        o: &Options,
    ) -> Result<Option<Self>> {
        let mut s = Self {
            starts,
            ..Self::default()
        };
        let Some(end) = s.end(r, work, name)? else {
            return Ok(None);
        };
        if !s.empty && o.mode != Mode::Comment {
            s.central(r, work, end, o)?;
        }
        Ok(Some(s))
    }

    fn note(&mut self, status: u8, parts: &[&[u8]]) {
        self.notes.push(Note(parts.concat(), status));
    }

    /// Find the last record, §4.3.16, and with it the directory. Gives the
    /// end of the directory.
    fn end(
        &mut self,
        r: &mut (impl Read + Seek),
        work: &mut Work,
        name: &[u8],
    ) -> Result<Option<(u64, u16)>> {
        let eof = r.seek(SeekFrom::End(0))?;
        let tail_len = eof.min(TAIL);
        work.charge(tail_len + 1)?;
        r.seek(SeekFrom::Start(eof - tail_len))?;
        let tail = bytes(r, tail_len, TAIL as usize)?;
        let Some(pos) = last_record(&tail) else {
            return Ok(None);
        };
        let h = &tail[pos..];
        let len = usize::from(short(h, 20)).min(h.len() - 22);
        self.comment = h[22..22 + len].to_vec();
        if len < usize::from(short(h, 20)) {
            self.note(1, &[b"\ncaution:  zipfile comment truncated\n"]);
        }
        let mut end = eof - tail_len + pos as u64;
        let mut entries = u64::from(short(h, 10));
        let mut here = u64::from(short(h, 8));
        let mut size = u64::from(long(h, 12));
        let mut start = u64::from(long(h, 16));
        let mut volume = u32::from(short(h, 4));
        let mut first = u32::from(short(h, 6));
        let locator = match end {
            20.. => at::<20>(r, end - 20)?,
            _ => [0; 20],
        };
        // How far the Zip64 record is from where its locator says.
        let mut moved = None;
        if locator.starts_with(b"PK\x06\x07") {
            // §4.3.14. With something in front of the archive the record is
            // not where the locator says, but just before it.
            let mut place = None;
            for at in [Some(wide(&locator, 8)), (end - 20).checked_sub(56)] {
                let Some(at) = at.filter(|n| n.checked_add(56).is_some_and(|e| e <= end)) else {
                    continue;
                };
                let z = self::at::<56>(r, at)?;
                if z.starts_with(b"PK\x06\x06") {
                    place = Some((at, z));
                    break;
                }
            }
            let (at, z) = place.ok_or_else(|| bad("the Zip64 end record is damaged"))?;
            let (this, other) = (u64::from(volume), u64::from(first));
            let all = [
                // Only the low half counts below.
                (entries, u16::MAX.into(), wide(&z, 32)),
                (here, u16::MAX.into(), wide(&z, 24)),
                (size, u32::MAX.into(), wide(&z, 40)),
                (start, u32::MAX.into(), wide(&z, 48)),
                (this, u16::MAX.into(), long(&z, 16).into()),
                (other, u16::MAX.into(), long(&z, 20).into()),
            ];
            // A record that says something else than the last one is not its other half.
            if all.iter().all(|(own, full, wide)| own == full || own == wide) {
                [entries, here, size, start] = [all[0].2, all[1].2, all[2].2, all[3].2];
                (volume, first) = (long(&z, 16), long(&z, 20));
                end = at;
                moved = Some(i128::from(at) - i128::from(wide(&locator, 8)));
            }
        }
        self.volumes = (volume, first);
        self.count = entries;
        self.record = fields::Record { place: end, start, size, here };
        let count = entries as u16;
        if count == 0 && size == 0 {
            self.empty = true;
            self.note(1, &[b"warning [", name, b"]:  zipfile is empty\n"]);
            return Ok(Some((end, 0)));
        }
        if self.starts.len() == 1 {
            self.starts = joined(r, (end, start, size), self.volumes)?;
        }
        if let Some(n) = self.starts.get(first as usize).filter(|_| self.starts.len() > 1) {
            start = start.saturating_add(*n);
        }
        let shift = i128::from(end) - i128::from(start) - i128::from(size);
        let place = i128::from(start) + shift;
        let signed = |r: &mut _, at: i128| -> Result<bool> {
            let at = u64::try_from(at).ok().filter(|n| n.saturating_add(4) <= end);
            at.map_or(Ok(false), |at| Ok(&self::at::<4>(r, at)? == b"PK\x01\x02"))
        };
        let there = shift != 0 && (signed(r, place)? || !signed(r, start.into())?);
        // Else the directory is where the record says, and has another length.
        let longer = if there { 0 } else { -shift };
        let shift = if there { shift } else { 0 };
        self.shift = i64::try_from(shift).map_err(|_| bad("the end record is damaged"))?;
        self.start = u64::try_from(i128::from(start) + shift)
            .ok()
            .filter(|n| *n <= end)
            .ok_or_else(|| bad("the end record is damaged"))?;
        let bytes = shift.unsigned_abs().to_string();
        let bytes = bytes.as_bytes();
        let anyway = b"  (attempting to process anyway)\n";
        if shift > 0 {
            let what = b" extra bytes at beginning or within zipfile\n";
            self.note(1, &[b"warning [", name, b"]:  ", bytes, what, anyway]);
        } else if shift < 0 {
            let what = b" bytes in zipfile\n";
            self.note(2, &[b"error [", name, b"]:  missing ", bytes, what, anyway]);
        }
        if longer < 0 {
            let what = format!("]:  {} extra bytes at beginning or within zipfile\n", -longer);
            self.note(1, &[b"warning [", name, what.as_bytes(), anyway]);
        } else if longer > 0 {
            let what = format!("]:  missing {longer} bytes in zipfile\n");
            self.note(2, &[b"error [", name, what.as_bytes(), anyway]);
        }
        if longer != 0 {
            let text = format!(
                "]:  reported length of central directory is
  {longer} bytes too long (Atari STZip zipfile?  J.H.Holm ZIPSPLIT 1.1
  zipfile?).  Compensating...
"
            );
            self.note(2, &[b"error [", name, text.as_bytes()]);
        }
        if self.starts.len() == 1 && moved.is_some_and(|by| by != 0 && by != shift) {
            let text = b"]:  the Zip64 end record is not where its locator says\n";
            self.note(2, &[b"error [", name, text, anyway]);
        }
        Ok(Some((end, count)))
    }

    /// Read the directory, §4.3.12. Its signatures count, and not the number
    /// of members that the last record gives, which can be too low.
    fn central(
        &mut self,
        r: &mut (impl Read + Seek),
        work: &mut Work,
        (end, count): (u64, u16),
        o: &Options,
    ) -> Result<()> {
        let size = end - self.start;
        work.charge(size)?;
        r.seek(SeekFrom::Start(self.start))?;
        let mut data = Vec::new();
        r.take(size).read_to_end(&mut data)?;
        let mut rest = &data[..];
        while rest.starts_with(b"PK\x01\x02") {
            let number = self.entries.len() + 1;
            let Some(found) = member(&mut rest, number, &self.starts, o) else {
                break;
            };
            self.entries.push(found);
        }
        let listed = matches!(o.mode, Mode::List | Mode::Verbose | Mode::Info);
        if self.entries.len() as u16 != count {
            let text = format!(
                "error:  expected central file header signature not found (file #{}).
  (please check that you have transferred or created the zipfile in the
  appropriate BINARY mode and that you have compiled UnZip properly)
",
                self.entries.len() + 1
            );
            self.broken = Some(Note(text.into_bytes(), 3));
        } else if !rest.is_empty() {
            let mut text = b"
note:  didn't find end-of-central-dir signature at end of central dir.\n"
                .to_vec();
            if !listed {
                text.extend_from_slice(
                    b"  (please check that you have transferred or created the zipfile in the
  appropriate BINARY mode and that you have compiled UnZip properly)\n",
                );
            }
            self.unfinished = Some(Note(text, 1));
        }
        Ok(())
    }

    /// Find the data of each member behind its local header, §4.3.7. False: two
    /// parts of the archive share bytes. That is how a small file unpacks to
    /// an endless one, and no program writes such an archive. `terminal`: the
    /// notes go to one.
    pub fn locate(
        &mut self,
        r: &mut (impl Read + Seek),
        work: &mut Work,
        o: &Options,
        terminal: bool,
    ) -> Result<bool> {
        let eof = r.seek(SeekFrom::End(0))?;
        let mut order = Vec::new();
        for (i, f) in self.entries.iter_mut().enumerate() {
            let place = i128::from(f.entry.offset) + i128::from(self.shift);
            // A place in front of the file is as bad as one behind it.
            let place = u64::try_from(place).unwrap_or(eof);
            f.entry.offset = place;
            if place >= eof {
                // The reference seeks to a block of 8192 bytes.
                let text = format!(
                    "file #{}:  bad zipfile offset (lseek):  {}\n",
                    f.number,
                    place & !8191
                );
                f.flaw = Some(Note(text.into_bytes(), 3));
            } else {
                order.push(i);
            }
        }
        order.sort_unstable_by_key(|&i| self.entries[i].entry.offset);
        let mut boundary = self.start;
        for i in order.into_iter().rev() {
            let f = &mut self.entries[i];
            let offset = f.entry.offset;
            if !f.starts(r)? {
                continue;
            }
            let room = boundary.checked_sub(offset).is_some_and(|n| n >= 30);
            if !room || !f.open(r, boundary, work, o, terminal)? {
                return Ok(false);
            }
            boundary = offset;
        }
        Ok(true)
    }
}

impl Found {
    /// Is there a local header where the directory has it?
    fn starts(&mut self, r: &mut (impl Read + Seek)) -> Result<bool> {
        let place = self.entry.offset;
        r.seek(SeekFrom::Start(place))?;
        let mut mark = Vec::new();
        r.take(4).read_to_end(&mut mark)?;
        let good = mark == b"PK\x03\x04";
        if !good {
            let text = format!(
                "file #{}:  bad zipfile offset (local header sig):  {place}\n",
                self.number
            );
            self.flaw = Some(Note(text.into_bytes(), 2));
        }
        Ok(good)
    }

    /// Read the local header. Where it and the directory disagree, it is the one
    /// that counts, as in the reference. False: the data go past `boundary`.
    fn open(
        &mut self,
        r: &mut (impl Read + Seek),
        boundary: u64,
        work: &mut Work,
        o: &Options,
        terminal: bool,
    ) -> Result<bool> {
        let place = self.entry.offset;
        let h = at::<30>(r, place)?;
        let (len, extra_len) = (u64::from(short(&h, 26)), u64::from(short(&h, 28)));
        work.charge(30 + len + extra_len)?;
        let start = place + 30 + len + extra_len;
        if start > boundary {
            return Ok(false);
        }
        let name = bytes(r, len, u16::MAX.into())?;
        let extra = bytes(r, extra_len, u16::MAX.into())?;
        let mut fields = Fields::read(&extra);
        if let Some(note) = checked(fields.unicode, &name, o).err() {
            self.notes.push(note);
        }
        let e = &mut self.entry;
        if name != self.raw {
            let mut text = shown(&e.name, terminal);
            text.extend_from_slice(b":  mismatching \"local\" filename (");
            text.extend(shown(&name, terminal));
            text.extend_from_slice(
                b"),\n         continuing with \"central\" filename version\n",
            );
            self.notes.push(Note(text, 1));
        }
        let utf8 = e.flags & UTF8 != 0;
        if (short(&h, 6) & UTF8 != 0) != utf8 {
            let mut text = format!("file #{} (", self.number).into_bytes();
            text.extend(shown(&e.name, terminal));
            let flag = u8::from(utf8);
            text.extend(
                format!(
                    "):\n         mismatch between local and central GPF bit 11 (\"UTF-8\"),
         continuing with central flag (IsUTF8 = {flag})\n"
                )
                .bytes(),
            );
            self.notes.push(Note(text, 1));
        }
        // Whether the data are encrypted is for the directory to say.
        let sealed = crypt::ENCRYPTED;
        e.flags = short(&h, 6) & !sealed | e.flags & sealed;
        e.method = short(&h, 8);
        e.aes = fields.aes.take().filter(|_| e.method == crypt::AES && e.flags & sealed != 0);
        self.unsupported = self.unsupported.take().or_else(|| unsupported(e.packing()));
        self.fields = self.fields.take().or(fields.damage.take());
        // §4.4.4, bit 3: the real values follow the data, and only the
        // directory has them in time.
        if e.flags & DESCRIPTOR == 0 {
            e.crc = long(&h, 14);
            e.size = fields.expand(long(&h, 22));
            e.compressed = fields.expand(long(&h, 18));
        }
        let [modified, accessed] =
            [fields.modified, fields.accessed].map(|t| t.map(|t| extended(t, e.dos)));
        e.modified = e.modified.or(modified);
        self.accessed = self.accessed.or(accessed);
        self.owner = self.owner.or(fields.owner);
        e.offset = start;
        // Three numbers of four bytes, at least, follow the data then.
        let after = if e.flags & DESCRIPTOR == 0 { 0 } else { 12 };
        if e.compressed.saturating_add(after) > boundary - start {
            return Ok(false);
        }
        let packed = e.compressed.saturating_sub(e.overhead());
        if e.packing() == 0 && e.size != packed && self.unsupported.is_none() {
            let mut text = shown(&e.name, terminal);
            let sizes = format!(
                ":  ucsize {} <> csize {packed} for STORED entry\n         continuing with \"compressed\" size value\n",
                e.size
            );
            text.extend(sizes.bytes());
            self.notes.push(Note(text, 1));
            e.size = packed;
        }
        Ok(true)
    }
}
