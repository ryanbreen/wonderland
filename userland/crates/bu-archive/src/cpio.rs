//! POSIX pax, cpio interchange format (odc). cpio(5), Old Binary,
//! New ASCII, and CRC formats. GNU cpio manual, Copy-out mode.
//! See the four fixed-metadata suite goldens for case, field padding,
//! inode numbering, the trailer link count, and block padding.
use super::*;
pub mod options;
pub mod pass;
pub mod ustar;

const END: &[u8] = b"TRAILER!!!";
const MAGIC: u16 = 0o70707;

#[cfg(all(test, not(target_os = "breenix")))]
#[test]
fn archive_device() {
    use std::os::unix::fs::MetadataExt;
    let raw = std::fs::metadata("/dev/null").unwrap().rdev();
    #[cfg(target_os = "linux")]
    let expected = (1, 3); // null(4)
    #[cfg(not(target_os = "linux"))]
    let expected = (bu_sys::device::major(raw), bu_sys::device::minor(raw));
    assert_eq!(parts(raw), expected);
    assert_eq!(dev(expected.0, expected.1), raw);
    // Numbers that Linux has and macOS does not.
    // The minor numbers of FreeBSD have no bits 8 to 15.
    let large = if cfg!(target_os = "freebsd") { 0xf00ff } else { 0xfffff };
    for pair in [(259, 3), (1, large), (200, 1)] {
        assert_eq!(parts(dev(pair.0, pair.1)), pair);
    }
}

#[cfg(target_os = "freebsd")]
pub use bu_sys::device::encode as dev;
#[cfg(target_os = "freebsd")]
pub fn parts(dev: u64) -> (u64, u64) {
    (bu_sys::device::major(dev), bu_sys::device::minor(dev))
}

/// Marks a number of another system that is too large for a dev_t of macOS,
/// which has 32 bits. It can be listed, and no device can be made with it.
#[cfg(target_os = "macos")]
const FOREIGN: u64 = 1 << 62;
#[cfg(target_os = "macos")]
pub fn dev(major: u64, minor: u64) -> u64 {
    use bu_sys::device::{encode, MAX_MAJOR, MAX_MINOR};
    if major <= MAX_MAJOR && minor <= MAX_MINOR {
        return encode(major, minor);
    }
    FOREIGN | (major & 0x3fff_ffff) << 32 | minor & 0xffff_ffff
}
#[cfg(target_os = "macos")]
pub fn parts(dev: u64) -> (u64, u64) {
    if dev >> 62 == 1 {
        return (dev >> 32 & 0x3fff_ffff, dev & 0xffff_ffff);
    }
    (bu_sys::device::major(dev), bu_sys::device::minor(dev))
}

// Breenix device encoding, shared with mknod. On Linux, archive_device
// compares the native stat(2) value with null(4).
#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub fn dev(major: u64, minor: u64) -> u64 {
    major << 8 | minor & 255 | (minor & !255) << 12
}
#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub fn parts(dev: u64) -> (u64, u64) {
    ((dev >> 8) & 4095, dev & 255 | ((dev >> 12) & !255))
}

/// A device number as the odc and bin formats hold it: the number that Linux has.
fn packed(rdev: u64) -> u64 {
    let (major, minor) = parts(rdev);
    major << 8 | minor & 255 | (minor & !255) << 12
}
fn unpacked(rdev: u64) -> u64 {
    dev(rdev >> 8 & 4095, rdev & 255 | rdev >> 12 & !255)
}

pub fn sum(mut r: impl Read) -> Result<u32> {
    let mut sum = 0u32;
    let mut buf = [0; 16384];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(sum);
        }
        sum = add(sum, &buf[..n]);
    }
}
pub fn add(sum: u32, data: &[u8]) -> u32 {
    data.iter().fold(sum, |s, &b| s.wrapping_add(b as u32))
}

/// Say something about the archive, behind the names that were listed before it.
fn warn(o: &Options, text: std::fmt::Arguments) -> Result<()> {
    o.show_lines(true)?;
    bu_sys::eprintln!("cpio: {text}");
    Ok(())
}

/// Whether a header in digits has something else in them, or its name does not end where
/// it says. Its member is lost, but not those behind it, which the search for the next
/// header finds.
fn damaged(
    o: &Options,
    r: &mut Input<impl BufRead>,
    f: Format,
    fields: &mut [u64; 13],
) -> Result<bool> {
    const ODC: [usize; 10] = [6, 6, 6, 6, 6, 6, 6, 11, 6, 11];
    let (widths, base, name): (&[usize], _, _) = match f {
        Format::Newc | Format::Crc => (&[8; 13], 16, 11),
        Format::Odc => (&ODC, 8, 8),
        _ => return Ok(false),
    };
    let len = 6 + widths.iter().sum::<usize>();
    let Some(h) = r.look(len)?.get(..len) else {
        return Ok(false);
    };
    let (mut at, mut bad) = (6, false);
    for (i, width) in widths.iter().enumerate() {
        let field = &h[at..at + width];
        match digits(field, base) {
            Ok(n) => fields[i] = n,
            Err(_) => {
                warn(o, format_args!("Malformed number {}", field.escape_ascii()))?;
                bad = true;
            }
        }
        at += width;
    }
    let size = usize::try_from(fields[name]).unwrap_or(usize::MAX);
    if !bad && (1..=PATH_LIMIT + 1).contains(&size) {
        let end = r.look(len + size)?.get(len + size - 1);
        bad = end.is_some_and(|&b| b != 0);
        if bad {
            let why = "malformed header: file name is not nul-terminated";
            warn(o, format_args!("{why}"))?;
        }
    }
    Ok(bad)
}

pub fn next(
    o: &Options,
    r: &mut Input<impl BufRead>,
    format: &mut Option<Format>,
) -> Result<Option<Entry>> {
    use Format::*;
    let mut h = [0; 110];
    let unknown = format.is_none();
    // HP-UX only stores devices differently, and either tar format reads the other.
    let expected = format.map(|f| match f {
        Hpodc => Odc,
        Hpbin => Bin,
        Ustar => V7,
        f => f,
    });
    // The first member settles the format, unless -H did. What is no
    // header of that format is junk, and the next header may start at
    // any byte (skips-junk captures).
    let mut junk = 0u64;
    let mut fields = [0; 13];
    let f = loop {
        let start = r.look(6)?;
        if start.len() < 6 {
            return Err(if unknown {
                bad("premature end of archive")
            } else {
                io::ErrorKind::UnexpectedEof.into()
            });
        }
        let found = match &start[..6] {
            b"070701" => Some(Newc),
            b"070702" => Some(Crc),
            b"070707" => Some(Odc),
            _ if start[..2] == MAGIC.to_le_bytes() || start[..2] == MAGIC.to_be_bytes() => {
                Some(Bin)
            }
            _ => None,
        };
        match found.filter(|f| expected.is_none_or(|old| old == *f)) {
            Some(f) if !damaged(o, r, f, &mut fields)? => break f,
            Some(_) => r.damaged = true,
            None => {}
        }
        let tar = expected.is_none_or(|old| old == V7);
        // Only tar ends with a block of zeros. In the other formats that is junk.
        let block = if tar { r.look(512)? } else { &[] };
        if let Some(h) = block.first_chunk::<512>() {
            if !unknown && junk == 0 && *h == [0; 512] {
                r.header = r.pos;
                skip(r, 512)?;
                return Ok(None);
            }
            if tar::valid(h) {
                break if h[257..262] == *b"ustar" { Ustar } else { V7 };
            }
            if !unknown && junk == 0 {
                warn(o, format_args!("invalid header: checksum error"))?;
            }
        }
        skip(r, 1)?;
        junk += 1;
    };
    r.header = r.pos;
    if junk != 0 {
        let s = if junk == 1 { "" } else { "s" };
        warn(o, format_args!("warning: skipped {junk} byte{s} of junk"))?;
    }
    if unknown {
        // A tar archive would show itself in this many bytes.
        r.reach = junk + 512;
    }
    format.get_or_insert(f);
    if f.is_tar() {
        return ustar::member(r).map(Some);
    }
    let len = match f {
        Bin => 26,
        Odc => 76,
        _ => 110,
    };
    r.read_exact(&mut h[..len])?;
    let mut e = Entry::default();
    let namesize;
    if matches!(f, Newc | Crc) {
        let a = fields;
        #[cfg(target_os = "breenix")]
        {
            e.id = (dev(a[7], a[8]), a[0]);
        }
        #[cfg(not(target_os = "breenix"))]
        {
            // The two newc device fields identify hard links within the
            // archive. Neither field is limited to the reader's dev_t.
            e.id = ((a[7] << 32) | a[8], a[0]);
        }
        e.mode = number(a[1])?;
        e.uid = number(a[2])?;
        e.gid = number(a[3])?;
        e.nlink = a[4];
        e.mtime.0 = a[5] as i64;
        e.size = a[6];
        e.rdev = dev(a[9], a[10]);
        namesize = a[11];
        if f == Crc && e.kind() == FILE {
            e.check = Some(a[12] as u32)
        }
    } else {
        let mut a = [0u64; 10];
        if f == Bin {
            let little = h[..2] == MAGIC.to_le_bytes();
            let word = |i: usize| {
                let pair = [h[2 * i], h[2 * i + 1]];
                u64::from(if little {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                })
            };
            for (i, v) in a[..7].iter_mut().enumerate() {
                *v = word(i + 1)
            }
            a[7] = word(8) << 16 | word(9);
            a[8] = word(10);
            a[9] = word(11) << 16 | word(12);
        } else {
            a.copy_from_slice(&fields[..10]);
        }
        e.id = (a[0], a[1]);
        e.mode = number(a[2])?;
        e.uid = number(a[3])?;
        e.gid = number(a[4])?;
        e.nlink = a[5];
        e.rdev = a[6];
        e.mtime.0 = a[7] as i64;
        namesize = a[8];
        e.size = a[9];
        // HP-UX has the device number where the size is, and says so here.
        if matches!(e.kind(), CHAR | BLOCK) && e.rdev == 1 && e.size != 0 {
            (e.rdev, e.size) = (e.size, 0);
        }
        e.rdev = unpacked(e.rdev);
    }
    e.name = bytes(r, namesize, PATH_LIMIT + 1)?;
    if e.name.pop() != Some(0) {
        return Err(bad("unterminated cpio name"));
    }
    leap(r, pad(len as u64 + namesize, f.align()))?;
    if e.name == END {
        if e.size != 0 {
            return Err(bad("invalid cpio trailer"));
        }
        return Ok(None);
    }
    if e.kind() == SYM {
        e.link = bytes(r, e.size, PATH_LIMIT)?;
        leap(r, pad(e.size, f.align()))?;
        e.size = 0;
    }
    e.stored = e.size;
    Ok(Some(e))
}

pub fn header(w: &mut impl Write, f: Format, e: &Entry) -> Result<()> {
    use Format::*;
    let n = e.name.len() as u64 + 1;
    let size = if e.kind() == SYM {
        e.link.len() as u64
    } else {
        e.stored
    };
    // HP-UX puts the number of a device where the size is.
    let hp = matches!(f, Hpodc | Hpbin) && matches!(e.kind(), CHAR | BLOCK | FIFO | SOCKET);
    let (rdev, size) = if hp {
        (1, packed(e.rdev))
    } else {
        (packed(e.rdev), size)
    };
    let (devno, ino) = if hp && f == Hpodc { (1, e.id.1) } else { e.id };
    let fields = [
        devno,
        ino,
        e.mode as u64,
        e.uid as u64,
        e.gid as u64,
        e.nlink,
        rdev,
    ];
    // A file outside the years of the format is stored all the same, with the nearest time.
    let latest = match f {
        Odc | Hpodc => 0o777_7777_7777,
        _ => i64::from(u32::MAX),
    };
    let time = e.mtime.0.clamp(0, latest);
    if time != e.mtime.0 {
        let limits = format!("out of allowed range 0..{latest}, stored as {time}");
        let why = format!(": value mtime {} {limits}\n", e.mtime.0);
        let name = reporting::named(&e.name);
        let _ = io::stderr().write_all(&[b"cpio: ", &name[..], why.as_bytes()].concat());
    }
    let time = time as u64;
    let mut h = Vec::new();
    match f {
        Newc | Crc => {
            h.extend_from_slice(if f == Crc { b"070702" } else { b"070701" });
            let (dm, dn) = parts(devno);
            let (rm, rn) = parts(e.rdev);
            for v in [
                ino,
                e.mode as u64,
                e.uid as u64,
                e.gid as u64,
                e.nlink,
                time,
                size,
                dm,
                dn,
                rm,
                rn,
                n,
                e.check.unwrap_or(0) as u64,
            ] {
                write!(h, "{:08X}", number::<u32>(v)?)?;
            }
        }
        Odc | Hpodc => {
            write!(h, "070707")?;
            for v in fields {
                write!(h, "{v:06o}")?
            }
            write!(h, "{time:011o}{n:06o}{size:011o}")?;
            if h.len() != 76 {
                return Err(bad("odc header overflow"));
            }
        }
        Bin | Hpbin => {
            h.extend_from_slice(&MAGIC.to_le_bytes());
            for v in fields {
                h.extend_from_slice(&number::<u16>(v)?.to_le_bytes())
            }
            for v in [time >> 16, time & 65535, n, size >> 16, size & 65535] {
                h.extend_from_slice(&number::<u16>(v)?.to_le_bytes())
            }
        }
        _ => return Err(bad("unsupported cpio format")),
    }
    w.write_all(&h)?;
    w.write_all(&e.name)?;
    w.write_all(&[0])?;
    zeros(w, pad(h.len() as u64 + n, f.align()))?;
    if e.kind() == SYM {
        w.write_all(&e.link)?;
        zeros(w, pad(size, f.align()))?
    }
    Ok(())
}
pub fn finish(w: &mut impl Write, f: Format) -> Result<()> {
    if f.is_tar() {
        return zeros(w, 1024);
    }
    header(
        w,
        f,
        &Entry {
            name: END.to_vec(),
            nlink: 1,
            ..Entry::default()
        },
    )
}

/// Standard input, read in whole blocks. The original stops behind the block with
/// the trailer, so another cpio can read the archive that follows, as in
/// `(cpio -id; zcat | cpio -id) <initrd` (the initramfs captures).
/// This is for a pipe or a device. A file is read further, and `Shared` goes back.
pub struct Blocks<R> {
    inner: R,
    size: u64,
    at: u64,
}
impl<R> Blocks<R> {
    pub fn new(inner: R, size: u64) -> Self {
        Self { inner, size, at: 0 }
    }
    pub fn buffer(&self) -> usize {
        self.size.min(crate::EXT_LIMIT as u64) as usize
    }
}
impl<R: Read> Read for Blocks<R> {
    /// A read that passes the end of a block stops at the last block it can fill.
    fn read(&mut self, data: &mut [u8]) -> Result<usize> {
        let end = self.at + data.len() as u64;
        let whole = end - end % self.size;
        let end = if whole > self.at { whole } else { end };
        let n = self.inner.read(&mut data[..(end - self.at) as usize])?;
        self.at += n as u64;
        Ok(n)
    }
}

/// The file that is standard input, whose offset is left as `Blocks` would leave it.
pub struct Shared<'a> {
    file: &'a std::fs::File,
    start: u64,
    size: u64,
}
impl<'a> Shared<'a> {
    pub fn new(file: &'a std::fs::File, size: u64) -> Result<Self> {
        use io::Seek;
        let start = (&*file).stream_position()?;
        Ok(Self { file, start, size })
    }
    /// UNREAD bytes were read and not used.
    pub fn leave(&self, unread: u64) -> Result<()> {
        use io::Seek;
        let mut file = self.file;
        let end = file.stream_position()?;
        let used = end.saturating_sub(unread).saturating_sub(self.start);
        let mut place = self.start + used.next_multiple_of(self.size);
        if place > end {
            // The last block can be longer than what was read, or than the file.
            place = place.min(file.metadata()?.len()).max(end);
        }
        if place != end {
            file.seek(io::SeekFrom::Start(place))?;
        }
        Ok(())
    }
}
