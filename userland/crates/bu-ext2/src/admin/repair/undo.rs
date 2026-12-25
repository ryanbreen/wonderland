//! E2UNDO02 interoperability with the debugfs -z capture in the e2undo
//! fixture. Validate the complete record set before changing the image.
use super::*;
use std::collections::BTreeMap;
pub(super) type Changes = BTreeMap<usize, Vec<u8>>;
/// The bytes that a log can bring back. Growing 8 TiB to 16 takes about 190 MiB.
pub(super) const MOST: usize = 4 << 30;
const KEY_MAGIC: usize = 0xcade_cade;

fn crc(data: &[u8]) -> usize {
    crate::crc::crc32c(u32::MAX, data) as usize
}
fn wide(b: &[u8], i: usize) -> usize {
    long(b, i) | (long(b, i + 4) << 32)
}
fn invert(sb: &mut [u8]) {
    sb[56] ^= 255;
    sb[57] ^= 255;
}

/// Tell how to undo what comes, unless the file for it is there already.
pub(super) fn announce(log: &OsStr, disk: &OsStr, out: &mut impl Write) -> Result<()> {
    if std::fs::symlink_metadata(log).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    out.write_all(b"Overwriting existing filesystem; this can be undone using the command:\n")?;
    out.write_all(&command(log, disk))?;
    out.write_all(b"\n\n")
}
/// The command that brings the blocks in a log back to a disk.
fn command(log: &OsStr, disk: &OsStr) -> Vec<u8> {
    // A name must not pass for an option.
    let dashed = [log, disk].iter().any(|w| w.as_bytes().starts_with(b"-"));
    let end: &[u8] = if dashed { b"-- " } else { b"" };
    let words = [b"    e2undo ", end, &quoted(log), b" ", &quoted(disk)];
    words.concat()
}
/// A word as a shell takes it.
fn quoted(word: &OsStr) -> Vec<u8> {
    let word = word.as_bytes();
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"%+,-./:=@_".contains(b) || *b >= 128;
    if !word.is_empty() && word.iter().all(plain) {
        return word.to_vec();
    }
    let parts: Vec<_> = word.split(|&b| b == b'\'').collect();
    [b"'", &parts.join(&b"'\\''"[..])[..], b"'"].concat()
}
pub(super) fn save(
    path: &OsStr,
    f: &mut File,
    size: usize,
    changes: &Changes,
    after: &[u8],
) -> Result<()> {
    let sized = matches!(size, 1024 | 2048 | 4096);
    if !sized || changes.values().any(|v| v.len() != size) {
        return Err(bad());
    }
    if changes.len() > MOST / size {
        return Err(Error::other(
            "the changes are more than e2undo can bring back",
        ));
    }
    let mut hdr = vec![0; size];
    hdr[..8].copy_from_slice(b"E2UNDO02");
    for (off, v) in [
        (8, changes.len()),
        (16, 1),
        (24, 2),
        (32, size),
        (36, size),
        (40, crc(after)),
        (44, 1),
    ] {
        put32(&mut hdr, off, v)
    }
    let checksum = crc(&hdr[..508]);
    put32(&mut hdr, 508, checksum);
    let mut copy = after.to_vec();
    invert(&mut copy);
    let mut log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    write(&mut log, size, &copy)?;
    // Each block of keys comes before the blocks that it is about.
    let blocks: Vec<_> = changes.keys().copied().collect();
    let mut place = 2;
    for blocks in blocks.chunks(size / 16 - 1) {
        let mut keys = vec![0; size];
        put32(&mut keys, 0, KEY_MAGIC);
        for (i, &block) in blocks.iter().enumerate() {
            let data = read(f, block * size, size)?;
            let at = (i + 1) * 16;
            put32(&mut keys, at, block);
            put32(&mut keys, at + 4, block >> 32);
            put32(&mut keys, at + 8, crc(&data));
            put32(&mut keys, at + 12, size);
            write(&mut log, (place + 1 + i) * size, &data)?;
        }
        let checksum = crc(&keys);
        put32(&mut keys, 4, checksum);
        write(&mut log, place * size, &keys)?;
        place += 1 + blocks.len();
    }
    write(&mut log, 0, &hdr)?;
    log.sync_all()
}

pub(super) fn replay(p: &Parsed<'_>, out: &mut impl Write) -> Result<()> {
    let [log, path] = p.operands.as_slice() else {
        return Err(Error::other("expected undo log and image"));
    };
    let mut log = File::open(log)?;
    let mut image = bu_probe::image(Path::new(path), !flag(p, "n"))?;
    let offset = value(p, "o").map(number).transpose()?.unwrap_or(0);
    let hdr = read(&mut log, 0, 512)?;
    let size = long(&hdr, 32);
    let count = wide(&hdr, 8);
    if &hdr[..8] != b"E2UNDO02"
        || crc(&hdr[..508]) != long(&hdr, 508)
        || !matches!(size, 1024 | 2048 | 4096)
        || long(&hdr, 36) != size
        || wide(&hdr, 16) != 1
        || wide(&hdr, 24) != 2
        || long(&hdr, 44) != 1
        || long(&hdr, 48) != 0
        || long(&hdr, 52) != 0
        || long(&hdr, 56) != 0
        || count > MOST / 1024
    {
        return Err(bad());
    }
    let mut expected = read(&mut log, size, 1024)?;
    invert(&mut expected);
    let limit = (bu_probe::size(&image)? as usize)
        .checked_sub(offset)
        .ok_or_else(bad)?;
    if limit < 2048 || crc(&expected) != long(&hdr, 40) || word(&expected, 56) != 0xef53 {
        return Err(bad());
    }
    if !flag(p, "f") && read(&mut image, offset + 1024, 1024)? != expected {
        return Err(Error::other("filesystem does not match the undo log"));
    }
    let mut records = BTreeMap::new();
    let mut pos = 2;
    let mut remaining = count;
    let mut total = 0;
    while remaining > 0 {
        let mut keys = read(&mut log, pos * size, size)?;
        pos += 1;
        let checksum = long(&keys, 4);
        put32(&mut keys, 4, 0);
        if crc(&keys) != checksum || long(&keys, 0) != KEY_MAGIC {
            return Err(bad());
        }
        for key in keys[16..].chunks_exact(16).take(remaining) {
            let block = wide(key, 0);
            let n = long(key, 12);
            total += n;
            if block >= limit / size
                || n == 0
                || n % size != 0
                || n > limit - block * size
                || total > MOST
            {
                return Err(bad());
            }
            let data = read(&mut log, pos * size, n)?;
            if crc(&data) != long(key, 8) || records.insert(block, (pos, data)).is_some() {
                return Err(bad());
            }
            pos += n / size;
            remaining -= 1;
        }
    }
    let mut end = 0;
    let mut changes = Changes::new();
    for (&block, (source, data)) in &records {
        if block < end {
            return Err(bad());
        }
        end = block + data.len() / size;
        if flag(p, "v") {
            writeln!(
                out,
                "Replayed block of size {} from {} to {}",
                data.len(),
                source,
                block
            )?;
        }
        if value(p, "z").is_some() {
            for (i, chunk) in data.chunks_exact(size).enumerate() {
                changes.insert(block + i, chunk.to_vec());
            }
        }
    }
    if flag(p, "n") {
        return Ok(());
    }
    if let Some(path) = value(p, "z") {
        if offset != 0 {
            return Err(bad());
        }
        let at = 1024 % size;
        let after = match changes.get(&(1024 / size)) {
            Some(b) => b[at..at + 1024].to_vec(),
            None => read(&mut image, 1024, 1024)?,
        };
        save(path, &mut image, size, &changes, &after)?;
    }
    for (block, (_, data)) in records {
        write(&mut image, offset + block * size, &data)?
    }
    image.sync_all()
}

#[test]
fn a_shell_takes_the_command_as_it_was_meant() {
    let shown = |log: &str, disk: &str| {
        let line = command(OsStr::new(log), OsStr::new(disk));
        String::from_utf8(line).unwrap().trim_start().to_owned()
    };
    let plain = shown("/tmp/undo-1.e2undo", "disk");
    assert_eq!(plain, "e2undo /tmp/undo-1.e2undo disk");
    let odd = shown("it's;", "my disk");
    assert_eq!(odd, r"e2undo 'it'\''s;' 'my disk'");
    assert_eq!(shown("-log", "disk"), "e2undo -- -log disk");
}
