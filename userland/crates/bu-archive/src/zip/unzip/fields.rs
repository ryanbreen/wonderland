//! zipinfo -v: every field of the last record and of the directory, with the
//! names that APPNOTE gives them. The words come from captures of archives
//! that have each value of a field once.
use super::info::permissions;
use super::*;
use crate::zip::directory::{long, short};

/// The extra field with times that older versions of zip wrote.
const OLD_TIMES: u16 = 0x5855;
const UNIVERSAL_TIME: u16 = 0x5455;

fn label(name: &str, value: impl std::fmt::Display) -> Vec<u8> {
    format!("  {name:<48}{value}\n").into_bytes()
}

fn remarks(talk: &mut Talk, mark: &str, dashes: [usize; 4], text: &[u8]) -> Result<()> {
    let [a, b, c, d] = dashes.map(|n| if mark == "zipfile" { "=" } else { "-" }.repeat(n));
    let text = remark(
        text.split(|&b| b == 0).next().unwrap_or_default(),
        io::stdout().is_terminal(),
    );
    talk.say(&[format!("{a} {mark} comment begins {b}\n").as_bytes()])?;
    line(&mut talk.out, text.strip_suffix(b"\n").unwrap_or(&text))?;
    talk.say(&[format!("{c} {mark} comment ends {d}\n").as_bytes()])
}

/// What the end of the archive says about the whole.
pub(super) fn head(talk: &mut Talk, s: &Survey, size: u64) -> Result<()> {
    if s.comment.is_empty() {
        talk.say(&[b"There is no zipfile comment.\n"])?;
    } else {
        let n = s.comment.len();
        writeln!(
            talk.out,
            "The zipfile comment is {n} bytes long and contains the following text:"
        )?;
        remarks(talk, "zipfile", [24, 26, 25, 27], &s.comment)?;
    }
    let end = &s.record;
    let expected = end.start.saturating_add(end.size);
    let (count, volumes) = (s.count, s.volumes);
    let entries = |n: u64| if n == 1 { "entry" } else { "entries" };
    write!(
        talk.out,
        "
End-of-central-directory record:
-------------------------------

  Zip archive file size:               {size:>11} ({size:016X}h)
  Actual end-cent-dir record offset:   {actual:>11} ({actual:016X}h)
  Expected end-cent-dir record offset: {expected:>11} ({expected:016X}h)
  (based on the length of the central directory and its expected offset)

",
        actual = end.place,
    )?;
    if volumes.0 == 0 {
        writeln!(
            talk.out,
            "  This zipfile constitutes the sole disk of a single-part archive; its
  central directory contains {count} {}.
  The central directory is {} ({:016X}h) bytes long,
  and its (expected) offset in bytes from the beginning of the zipfile
  is {} ({:016X}h).
",
            entries(count),
            end.size,
            end.size,
            end.start,
            end.start,
        )
    } else {
        writeln!(
            talk.out,
            "  This zipfile constitutes disk {} of a multi-part archive.  The central
  directory starts on disk {} at an offset within that archive part
  of {} ({:016X}h) bytes.  The entire
  central directory is {} ({:016X}h) bytes long.
  {} of the archive entries {} contained within this zipfile volume,
  out of a total of {count} {}.
",
            u64::from(volumes.0) + 1,
            u64::from(volumes.1) + 1,
            end.start,
            end.start,
            end.size,
            end.size,
            end.here,
            if end.here == 1 { "is" } else { "are" },
            entries(count),
        )
    }
}

fn system(n: u16) -> String {
    let name = match n {
        0 => "MS-DOS, OS/2 or NT FAT",
        1 => "Amiga",
        2 => "VMS",
        3 => "Unix",
        4 => "VM/CMS",
        5 => "Atari ST",
        6 => "OS/2 or NT HPFS",
        7 => "Macintosh HFS",
        8 => "Z-System",
        9 => "CP/M",
        10 => "TOPS-20",
        11 => "NTFS",
        12 => "SMS/QDOS",
        13 => "Acorn RISC OS",
        14 => "Win32 VFAT",
        15 => "MVS",
        16 => "BeOS",
        17 => "Tandem NSK",
        18 => "Theos",
        19 => "Mac OS/X (Darwin)",
        30 => "AtheOS",
        _ => return format!("unknown ({n})"),
    };
    name.into()
}

fn method(n: u16) -> String {
    let name = match n {
        0 => "none (stored)",
        1 => "shrunk",
        2..=5 => return format!("reduced (factor {})", n - 1),
        6 => "imploded",
        7 => "tokenized",
        8 => "deflated",
        9 => "deflated (enhanced-64k)",
        10 => "imploded (PK DCL)",
        12 => "bzipped",
        14 => "LZMA-ed",
        18 => "tersed (IBM)",
        19 => "LZ77-compressed (IBM)",
        97 => "WavPacked",
        98 => "PPMd-ed",
        _ => return format!("unknown ({n})"),
    };
    name.into()
}

/// Members follow one another, as a rule. This looks for the exceptions.
#[derive(Default)]
pub(super) struct Places {
    /// Where the next member should start, if that is known.
    next: Option<i128>,
}

impl Places {
    /// The bytes in front of a member that belong to none.
    fn step(&mut self, f: &Found) -> i128 {
        let e = &f.entry;
        let offset = i128::from(f.offset);
        let gap = self.next.map_or(0, |next| offset - next);
        // The local extra field has more than the central one: other times, or
        // data of a length that is only known if they are not compressed.
        let mut local = Some(e.extra.len() as i128);
        for (id, _, data) in blocks(&e.extra) {
            let more = match (id, data.len()) {
                (UNIVERSAL_TIME, 1..) => {
                    Some(4 * i128::from((data[0] >> 1 & 1) + (data[0] >> 2 & 1)))
                }
                (0x7855 | OLD_TIMES, _) => Some(4),
                (0x0009 | 0x4453 | 0x4c41, 4..) => None,
                (0x6542 | 0x7441, 5..) => (data[4] & 1 != 0).then(|| long(data, 0).into()),
                (0x334d, 14..) => (data[4] & 4 != 0).then(|| long(data, 0).into()),
                _ => Some(0),
            };
            local = local.zip(more).map(|(a, b)| a + b);
        }
        if let Some((n, false)) = marked(e) {
            local = local.map(|len| len + n);
        }
        let fixed = offset + 30 + f.raw.len() as i128 + i128::from(e.compressed);
        self.next = local.map(|len| fixed + len);
        gap
    }
}

/// A bit from before the system numbers meant that times are in a local
/// field. How many bytes it has, and whether that is only a guess.
fn marked(e: &Member) -> Option<(i128, bool)> {
    let system = e.creator >> 8;
    let owner = e.external & 0x4000 != 0;
    match system {
        _ if e.external & 0x8000 == 0 => None,
        0 if !owner => Some((8, true)),
        3 | 6 | 11 => Some((if owner { 12 } else { 8 }, false)),
        _ => None,
    }
}

/// The parts of an extra field: the ID, the length that it gives, and the data,
/// which can be shorter.
fn blocks(mut data: &[u8]) -> impl Iterator<Item = (u16, usize, &[u8])> {
    std::iter::from_fn(move || {
        if data.len() < 4 {
            return None;
        }
        let (id, len) = (short(data, 0), usize::from(short(data, 2)));
        let rest = &data[4..];
        let (block, next) = rest.split_at(len.min(rest.len()));
        data = next;
        Some((id, len, block))
    })
}

/// All about one member. `show` is false for one that is left out.
pub(super) fn member(talk: &mut Talk, places: &mut Places, f: &Found, show: bool) -> Result<()> {
    let gap = places.step(f);
    if !show {
        return Ok(());
    }
    let e = &f.entry;
    let title = format!("Central directory entry #{}:", f.number);
    writeln!(talk.out, "\n{title}\n---------------------------\n")?;
    if gap != 0 {
        writeln!(
            talk.out,
            "  There are an extra {gap} bytes preceding this file.\n"
        )?;
    }
    talk.say(&[b"  ", &shown(&e.name, io::stdout().is_terminal()), b"\n\n"])?;
    talk.say(&[&values(f)])?;
    if !e.extra.is_empty() {
        talk.say(&[b"\n  The central-directory extra field contains:"])?;
        for (id, len, data) in blocks(&e.extra) {
            talk.say(&[&block(id, len, data)])?;
        }
        talk.say(&[b"\n"])?;
    }
    if let Some((n, guess)) = marked(e) {
        let start = if guess { "may be" } else { "is" };
        let what = if n == 12 {
            "GMT modification/access times and Unix UID/GID"
        } else {
            "GMT modification/access times only"
        };
        writeln!(
            talk.out,
            "\n  There {start} a local extra field with ID 0x5855 (old Info-ZIP Unix/OS2/NT) and
  {n} data bytes ({what})."
        )?;
    }
    if e.comment.is_empty() {
        return talk.say(&[b"\n  There is no file comment.\n"]);
    }
    talk.say(&[b"\n"])?;
    remarks(talk, "file", [25, 28, 26, 29], &e.comment)
}

/// The fields of fixed length.
fn values(f: &Found) -> Vec<u8> {
    let e = &f.entry;
    let mut out = Vec::new();
    let mut add = |name: &str, value: String| out.extend(label(name, value));
    add(
        "offset of local header from start of archive:",
        f.offset.to_string(),
    );
    add("", format!("({:016X}h) bytes", f.offset));
    let version = |v: u16| format!("{}.{}", (v & 255) / 10, (v & 255) % 10);
    add(
        "file system or operating system of origin:",
        system(e.creator >> 8),
    );
    add("version of encoding software:", version(e.creator));
    add(
        "minimum file system compatibility required:",
        system(e.needed >> 8),
    );
    add(
        "minimum software version required to extract:",
        version(e.needed),
    );
    add("compression method:", method(e.method));
    let effort = usize::from(e.flags >> 1 & 3);
    if e.method == 6 {
        let window = if effort & 1 != 0 { "8K" } else { "4K" };
        let trees = if effort & 2 != 0 { "3" } else { "2" };
        add("size of sliding dictionary (implosion):", window.into());
        add("number of Shannon-Fano trees (implosion):", trees.into());
    }
    if matches!(e.method, 8 | 9) {
        let name = ["normal", "maximum", "fast", "superfast"][effort];
        add("compression sub-type (deflation):", name.into());
    }
    let sealed = e.flags & crypt::ENCRYPTED != 0;
    add(
        "file security status:",
        if sealed { "encrypted" } else { "not encrypted" }.into(),
    );
    let described = e.flags & directory::DESCRIPTOR != 0;
    add(
        "extended local header:",
        if described { "yes" } else { "no" }.into(),
    );
    let d = e.dos;
    let month = (d >> 21 & 15) as usize;
    let names = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = month
        .checked_sub(1)
        .and_then(|m| names.get(m))
        .map_or(format!("{month:03}"), |m| m.to_string());
    let (year, day) = (1980 + (d >> 25), d >> 16 & 31);
    let (hour, minute, second) = (d >> 11 & 31, d >> 5 & 63, (d & 31) * 2);
    add(
        "file last modified on (DOS date/time):",
        format!("{year} {month} {day} {hour:02}:{minute:02}:{second:02}"),
    );
    if let Some(time) = modified(e) {
        for (zone, name) in [(zone(), "local"), (&Zone::utc(), "UTC")] {
            if let Ok(text) = zone.format(time, "%Y %b %-d %H:%M:%S") {
                add(
                    "file last modified on (UT extra field modtime):",
                    format!("{text} {name}"),
                );
            }
        }
    }
    add("32-bit CRC value (hex):", format!("{:08x}", e.crc));
    add("compressed size:", format!("{} bytes", e.compressed));
    add("uncompressed size:", format!("{} bytes", e.size));
    add("length of filename:", format!("{} characters", f.raw.len()));
    add("length of extra field:", format!("{} bytes", e.extra.len()));
    add(
        "length of file comment:",
        format!("{} characters", f.comment),
    );
    add(
        "disk number on which file begins:",
        format!("disk {}", u32::from(f.volume) + 1),
    );
    let text = match e.attr & 3 {
        0 => "binary",
        2 => "ebcdic",
        _ => "text",
    };
    add("apparent file type:", text.into());
    let mode = e.external >> 16;
    let unix = |system: &str| format!("{system} file attributes ({mode:06o} octal):");
    match e.creator >> 8 {
        0 | 4 | 6 | 11 | 13 | 14 | 15 => add(
            "non-MSDOS external file attributes:",
            format!("{:06X} hex", e.external >> 8),
        ),
        1 => add(&unix("Amiga"), permissions(e)),
        2 => {
            // The system has the rights of the owner.
            let rights = permissions(e);
            let owner = rights.split(',').next().unwrap_or_default();
            add(&unix("VMS"), format!("({owner},{rights})"));
        }
        18 => add("Theos file attributes:", format!("{mode:04X} hex")),
        _ => {
            let mut rights = permissions(e);
            // An l says that no other program may write to a locked file.
            if rights.get(6..7) == Some("S") {
                rights.replace_range(6..7, "l");
            }
            add(&unix("Unix"), rights);
        }
    }
    let attr = e.external & 255;
    let words = match attr {
        0 => "none".into(),
        1 => "read-only".into(),
        _ => [
            "rdo ", "hid ", "sys ", "lab ", "dir ", "arc ", "lnk ", "exe",
        ]
        .iter()
        .enumerate()
        .filter(|(i, _)| attr >> i & 1 != 0)
        .map(|(_, word)| *word)
        .collect::<String>(),
    };
    add(&format!("MS-DOS file attributes ({attr:02X} hex):"), words);
    out
}

/// The time of the last change, if it is not from before 1970.
fn modified(e: &Member) -> Option<Timestamp> {
    let time = blocks(&e.extra).find_map(|(id, _, data)| match (id, data.len()) {
        (UNIVERSAL_TIME, 5..) if data[0] & 1 != 0 => Some(long(data, 1)),
        (OLD_TIMES | 0x000d, 8..) => Some(long(data, 4)),
        _ => None,
    })?;
    let time = extended((time as i32).into(), e.dos);
    Timestamp::new(time, 0).ok().filter(|_| time >= 0)
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!(" {b:02x}")).collect()
}

/// The type and the creator of a Macintosh file, as text if they are.
fn codes(data: &[u8]) -> String {
    let printable = data[..8].iter().all(|b| (b' '..0x7f).contains(b));
    let [kind, creator] = [&data[..4], &data[4..8]].map(|code| {
        if printable {
            String::from_utf8_lossy(code).into_owned()
        } else {
            format!(
                "0x{:X}",
                u32::from_be_bytes(code.try_into().expect("a code has four bytes"))
            )
        }
    });
    format!("    The associated file has type code `{kind}' and creator code `{creator}'")
}

/// One part of an extra field, without the last line end.
fn block(id: u16, len: usize, data: &[u8]) -> Vec<u8> {
    let name = match id {
        0x0001 => "PKWARE 64-bit sizes",
        0x0007 => "PKWARE AV",
        0x0009 => "OS/2",
        0x000a => "PKWARE Win32",
        0x000c => "PKWARE VMS",
        0x000d => "PKWARE Unix",
        0x07c8 => "old Info-ZIP Macintosh",
        0x2605 => "ZipIt Macintosh",
        0x2705 => "ZipIt Macintosh (short)",
        0x334d => "new Info-ZIP Macintosh",
        0x4154 => "Tandem NSK",
        0x4341 => "Acorn SparkFS",
        0x4453 => "Security Descriptor",
        0x4704 => "VM/CMS",
        0x470f => "MVS",
        0x4b46 => "Fred Kantor MD5",
        0x4c41 => "OS/2 ACL",
        0x4d49 => "Info-ZIP VMS",
        0x4d63 => "SmartZip Macintosh",
        0x5356 => "AOS/VS",
        UNIVERSAL_TIME => "universal time",
        OLD_TIMES => "old Info-ZIP Unix/OS2/NT",
        0x6375 => "UTF8 entry comment",
        0x6542 => "BeOS",
        0x7075 => "UTF8 path name",
        0x7441 => "AtheOS",
        0x756e => "ASi Unix",
        0x7855 => "Unix UID/GID (16-bit)",
        0x7875 => "Unix UID/GID (any size)",
        0xfb4a => "SMS/QDOS",
        _ => "unknown",
    };
    let mut out = String::new();
    if len > data.len() {
        out = format!(
            "\n\n  error: EF data block (type 0x{id:04x}) size {len} exceeds remaining extra field
         space {}; block length has been truncated.\n",
            data.len()
        );
    }
    let n = data.len();
    out += &format!("\n  - A subfield with ID 0x{id:04x} ({name}) and {n} data bytes");
    let marks = |clear: &str, word: &str| if data[4] & 1 != 0 { word } else { clear }.to_string();
    let details = match (id, n) {
        (UNIVERSAL_TIME, _) => {
            let flags = data.first().map_or(0, |b| b & 7);
            let names = ["modification", "access", "creation"];
            let names: Vec<_> = (0..3)
                .filter(|i| flags >> i & 1 != 0)
                .map(|i| names[i])
                .collect();
            let times = if names.len() == 1 { "time" } else { "times" };
            match names.is_empty() {
                true => String::new(),
                false => format!(
                    "\n    The local extra field has UTC/GMT {} {times}",
                    names.join("/")
                ),
            }
        }
        (0x0009, 4..) => format!(
            "\n    The local extra field has {} bytes of OS/2 extended attributes.
    (May not match OS/2 \"dir\" amount due to storage method)",
            long(data, 0)
        ),
        (0x4c41, 4..) => format!(
            "\n    The local extra field has {} bytes of access control list information",
            long(data, 0)
        ),
        (0x4453, 4..) => format!(
            "\n    The local extra field has {} bytes of NT security descriptor data",
            long(data, 0)
        ),
        (0x6542 | 0x7441, 5..) => format!(
            "\n    The local extra field has {} bytes of {} {name} file attributes",
            long(data, 0),
            marks("compressed", "uncompressed")
        ),
        (0x334d, 14..) => format!(
            "\n    The local extra field has {} bytes of {} Macintosh
    finder attributes.
    File is marked as {}-fork, File Dates are in {} Bit.\n{}",
            long(data, 0),
            if data[4] & 4 != 0 {
                "uncompressed"
            } else {
                "compressed"
            },
            marks("Resource", "Data"),
            if data[4] & 8 != 0 { 64 } else { 32 },
            codes(&data[6..])
        ),
        (0x07c8, 40..) if data.starts_with(b"JLEE") => {
            let fork = if data[28] & 1 != 0 {
                "Data"
            } else {
                "Resource"
            };
            format!(
                "\n{}.\n    File is marked as {fork}-fork",
                codes(&data[4..])
            )
        }
        (0x2705, 12..) if data.starts_with(b"ZPIT") => format!("\n{}", codes(&data[4..])),
        (0x2605 | 0x2705, 4..) if data.starts_with(b"ZPIT") => String::new(),
        (0xfb4a, 4..) => {
            let kind = String::from_utf8_lossy(&shown(&data[..4], true)).into_owned();
            format!("\n    The QDOS extra field subtype is `{kind}'")
        }
        (0x7075 | 0x6375, 5..) => {
            let text = &data[5..];
            let what = format!(
                "(V{}, ASCII name CRC `{:08x}') are:\n   {}",
                u16::from(data[0]),
                long(data, 1),
                hex(&text[..text.len().min(24)])
            );
            // Where the reference shows not all of it, it has one space less.
            if text.len() > 24 {
                return format!("{out}. The first\n    24 UTF8 bytes in the extra field {what}.")
                    .into_bytes();
            }
            format!("\n    The UTF8 data of the extra field {what}")
        }
        (_, 0) => String::new(),
        (_, 1..=24) => return format!("{out}:\n   {}.", hex(data)).into_bytes(),
        _ => return format!("{out}.  The first\n    20 are:  {}.", hex(&data[..20])).into_bytes(),
    };
    let end = if details.is_empty() {
        "."
    } else {
        &format!(".{details}.")
    };
    format!("{out}{end}").into_bytes()
}

/// The size and the place of the directory, as the last record has them.
#[derive(Default)]
pub(super) struct Record {
    pub place: u64,
    pub start: u64,
    pub size: u64,
    /// The members that start in this volume.
    pub here: u64,
}
