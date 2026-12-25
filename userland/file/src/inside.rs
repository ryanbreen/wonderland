//! Expand the start of a compressed file, for -z and -Z.
use std::{
    cell::Cell,
    io::{self, Write},
};

/// Several files have no one answer.
pub const SEVERAL: &str = "zip: has more than one entry";

/// Keeps the first bytes of the first member, and then fails to stop the decoder.
struct Start<'a> {
    bytes: Vec<u8>,
    limit: usize,
    ended: &'a Cell<bool>,
}
impl Write for Start<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let room = self.limit - self.bytes.len();
        if self.ended.get() || room == 0 && !data.is_empty() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        let taken = data.len().min(room);
        self.bytes.extend(&data[..taken]);
        Ok(taken)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The longest end of a ZIP file: its last record, with a comment (APPNOTE 4.3.16).
pub const ZIP_END: usize = 22 + 0xffff;

/// Whether the last record of a ZIP file counts more than one file. The files
/// themselves can be too far apart for `unpack` to meet the second one.
pub fn several(end: &[u8]) -> bool {
    let record = |r: &&[u8]| {
        r.starts_with(b"PK\x05\x06")
            && r.len() >= 22
            && r.len() - 22 == usize::from(u16::from_le_bytes([r[20], r[21]]))
    };
    let mut records = (0..end.len()).rev().map(|at| &end[at..]).filter(record);
    records.next().is_some_and(|r| r[10] > 1 || r[11] != 0)
}

/// Gives the contents if these bytes are compressed. A damaged file still gives
/// the part before the damage, and it fails only without one. Later members can
/// hold something else, so only the first one counts, as in the reference.
/// Zstandard and LZ4 are the exceptions to both.
pub fn unpack(head: &[u8], limit: usize) -> Option<Result<Vec<u8>, String>> {
    let ended = Cell::new(false);
    let mut out = Start {
        bytes: Vec::new(),
        limit,
        ended: &ended,
    };
    let reason = |e: io::Error| match e.kind() {
        io::ErrorKind::UnexpectedEof => "File too short".to_owned(),
        _ => e.to_string(),
    };
    let library;
    let (library, result) = match head {
        [0x1f, 0x8b, ..] => {
            let mut work = bu_flate::Work::default();
            let result = bu_flate::decode_member(&mut &head[..], &mut out, &mut work);
            ("zlib", result.map(drop).map_err(reason))
        }
        [b'B', b'Z', b'h', b'1'..=b'9', ..] => {
            let mut meter = Default::default();
            // Only the end of a member has no block number.
            let seen = |block: Option<u64>, _, _| ended.set(ended.get() || block.is_none());
            let result = bu_bzip2::decode_observed(head, &mut out, &mut meter, false, seen);
            let reason = |e| match e {
                bu_bzip2::DecodeError::Io(e) => reason(e),
                bu_bzip2::DecodeError::Truncated => "File too short".to_owned(),
                _ => "damaged data".to_owned(),
            };
            ("bzlib", result.map(drop).map_err(reason))
        }
        [0x1f, 0x9d, ..] => {
            let result = bu_lzw::decode(&mut &head[..], &mut out, |_| Ok(()));
            ("uncompress", result.map(drop).map_err(reason))
        }
        // RFC 1950 section 2.2: the method, the window, and a check of both.
        [0x08 | 0x18 | 0x28 | 0x38 | 0x48 | 0x58 | 0x68 | 0x78, flags, ..]
            if u16::from_be_bytes([head[0], *flags]).is_multiple_of(31) && flags & 0x20 == 0 =>
        {
            let mut work = bu_flate::Work::default();
            let format = bu_flate::Format::Zlib;
            let result = bu_flate::decode(&mut &head[..], &mut out, format, &mut work);
            // Text can start with these two bytes, as in "HKG" and "x^2". Then it is
            // compressed only if all of it is.
            if result.is_err() && out.bytes.len() < limit && bu_magic::readable(head) {
                return None;
            }
            ("zlib", result.map(drop).map_err(reason))
        }
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..]
        | [b'L', b'Z', b'I', b'P', 0 | 1, ..]
        | [0x5d, 0, 0, _, _, _, _, _, _, _, _, _, _, _, ..] => {
            let format = match head[0] {
                0xfd => bu_xz::Format::Xz,
                b'L' => bu_xz::Format::Lzip,
                _ => bu_xz::Format::Lzma,
            };
            library = if head[0] == b'L' { "lzip" } else { "xzlib" };
            let options = bu_xz::Options {
                format,
                memory: 128 * bu_xz::MIB,
                single: true,
                ..Default::default()
            };
            let result = bu_xz::decode(head, &mut out, options, &mut Default::default());
            (library, result.map_err(reason))
        }
        [b'P', b'K', 3, 4, ..] => {
            let mut work = bu_flate::Work::default();
            match bu_flate::unzip(&mut &head[..], &mut out, &mut work) {
                // Some methods have no decoder.
                Ok((_, bu_flate::Rest::Entries)) => {
                    return Some(Err(SEVERAL.into()));
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    let reason = e.to_string();
                    let reason = reason.split(" -- ").next().unwrap_or_default();
                    return Some(Err(format!("zip: {reason}")));
                }
                result => ("zip", result.map(drop).map_err(reason)),
            }
        }
        [0x28, 0xb5, 0x2f, 0xfd, ..] | [0x04, 0x22, 0x4d, 0x18, ..] => {
            // Unlike the others, the reference gives no part of a damaged file,
            // and it reads the later frames too.
            let lz4 = head[0] == 4;
            let result = match lz4 {
                true => bu_lz4::decode_all(&mut &head[..], &mut out),
                false => bu_zstd::decode(head, &mut out),
            };
            // A file longer than the limit arrives here without its end. The
            // cut can fall into the mark of the next frame, too.
            let marked = (1..4).any(|n| head.ends_with(&head[..n]));
            let ends = |e| match (bu_zstd::fault_of(e), bu_lz4::fault_of(e)) {
                (Some(bu_zstd::Fault::Trailing), _) | (_, Some(bu_lz4::Fault::Foreign)) => marked,
                (Some(bu_zstd::Fault::Truncated), _) => true,
                (_, Some(bu_lz4::Fault::Truncated | bu_lz4::Fault::Skipped)) => true,
                _ => false,
            };
            let cut = head.len() >= limit && !out.bytes.is_empty();
            return Some(match result {
                Err(e) if out.bytes.len() < limit && !(cut && ends(&e)) => {
                    Err(format!("{}: {e}", if lz4 { "lz4" } else { "zstd" }))
                }
                _ => Ok(out.bytes),
            });
        }
        _ => return None,
    };
    Some(match result {
        Err(reason) if out.bytes.is_empty() && !ended.get() => Err(format!("{library}: {reason}")),
        _ => Ok(out.bytes),
    })
}

#[test]
fn the_end_of_a_zip_file_counts_its_files() {
    let end = |files: u16, comment: &[u8]| {
        let mut end = b"PK\x05\x06\0\0\0\0".to_vec();
        end.extend([files.to_le_bytes(), files.to_le_bytes()].concat());
        end.extend([0; 8]);
        end.extend((comment.len() as u16).to_le_bytes());
        end.extend(comment);
        end
    };
    assert!(!several(&end(1, b"")) && !several(b"PK\x03\x04"));
    assert!(several(&end(2, b"")) && several(&end(256, b"")));
    // A comment can look like a record that ends too early.
    assert!(!several(&end(1, &end(2, b"more")[..25])));
}

#[test]
fn a_damaged_file_gives_the_part_before_the_damage() {
    let mut packed = Vec::new();
    let options = bu_xz::Options::default();
    bu_xz::encode(&b"words\n"[..], &mut packed, options).unwrap();
    assert_eq!(unpack(&packed, 3), Some(Ok(b"wor".to_vec())));
    assert_eq!(
        unpack(&packed[..8], 64),
        Some(Err("xzlib: Unexpected end of input".into()))
    );
    assert_eq!(unpack(b"words\n", 64), None);
}

#[test]
fn text_that_starts_like_zlib_is_text() {
    for text in [
        &b"HKG,LHR,12\nLHR,HKG,13\n"[..],
        b"x^2 + y^2 = z^2\n",
        b"HKJ\n",
        b"BZhello\n",
    ] {
        assert_eq!(unpack(text, 64), None);
    }
    // Damage in something else is still an error.
    assert!(unpack(b"HK\x07\0\x01\x02", 64).unwrap().is_err());
}

/// The reference runs lz4 for this, and takes no part of a damaged file either.
#[test]
fn an_lz4_file_is_whole_or_an_error() {
    // Made by lz4 1.10.0 from "words\n".
    let packed = b"\x04\x22\x4d\x18\x64\x40\xa7\x06\0\0\x80words\n\0\0\0\0\x22\x21\x54\xb2";
    assert_eq!(unpack(packed, 64), Some(Ok(b"words\n".to_vec())));
    let short = &packed[..packed.len() - 1];
    assert_eq!(unpack(short, 64), Some(Err("lz4: unfinished stream".into())));
    assert_eq!(unpack(short, short.len()), Some(Ok(b"words\n".to_vec())));
}

#[test]
fn a_zstandard_file_is_whole_or_an_error() {
    let mut packed = Vec::new();
    bu_zstd::encode(&b"words\n"[..], &mut packed, 3, true).unwrap();
    assert_eq!(unpack(&packed, 64), Some(Ok(b"words\n".to_vec())));
    assert_eq!(unpack(&packed, 3), Some(Ok(b"wor".to_vec())));
    let short = &packed[..packed.len() - 1];
    assert_eq!(
        unpack(short, 64),
        Some(Err("zstd: invalid Zstandard frame".into()))
    );
    // The end is missing because of the limit, not because of damage. These bytes
    // do not get smaller, so the contents stay under the limit too.
    let step = |n: &mut u32| {
        *n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Some((*n >> 24) as u8)
    };
    let noise: Vec<u8> = (0..400_000).scan(1, |n, _: u32| step(n)).collect();
    packed.clear();
    bu_zstd::encode(&noise[..], &mut packed, 3, true).unwrap();
    let start = &packed[..300_000];
    let contents = unpack(start, start.len()).unwrap().unwrap();
    assert!(!contents.is_empty() && noise.starts_with(&contents));
    assert!(unpack(start, 1 << 20).unwrap().is_err());
    // Damage is not a missing end: here the second block has a type that does
    // not exist. The first one's header is behind six bytes.
    let mut damaged = start.to_vec();
    let first = u32::from_le_bytes([start[6], start[7], start[8], 0]) >> 3;
    damaged[9 + first as usize] |= 6;
    assert!(unpack(&damaged, damaged.len()).unwrap().is_err());
    // A cut can leave a part of the next frame's mark, but not other bytes.
    packed.clear();
    bu_zstd::encode(&b"words\n"[..], &mut packed, 3, true).unwrap();
    for (more, good) in [(&b"\x28\xb5"[..], true), (b"no", false)] {
        let head = [&packed, more].concat();
        assert_eq!(unpack(&head, head.len()).unwrap().is_ok(), good);
    }
}
