//! Archives, packages, and compressed streams that `pack` does not have.
use crate::{be16, be32, hex, le16, le32, le64, pack, say, signed, string, Match, Sign};

const LZ4: &str = "application/x-lz4";
const STUFFIT: &str = "StuffIt Archive";
const DEBIAN: &str = "application/vnd.debian.binary-package";
const SIGNS: &[Sign] = &[
    // LZ4 Frame Format Description 1.6.4: the frame, and "Legacy frame". The
    // third number is that of the versions between the two.
    (
        0,
        b"\x04\x22\x4d\x18",
        "LZ4 compressed data (v1.4+)",
        LZ4,
        "lz4",
    ),
    (
        0,
        b"\x03\x21\x4c\x18",
        "LZ4 compressed data (v1.0-v1.3)",
        LZ4,
        "",
    ),
    (
        0,
        b"\x02\x21\x4c\x18",
        "LZ4 compressed data (v0.1-v0.9)",
        LZ4,
        "",
    ),
    // Snappy framing format description, section 4.1, "Stream identifier".
    (
        0,
        b"\xff\x06\0\0sNaPpY",
        "snappy framed data",
        "application/x-snappy-framed",
        "",
    ),
    // Archive Team's file format wiki, "StuffIt" and "StuffIt X", "Identification".
    (0, b"StuffIt (c)1997-", STUFFIT, "application/x-stuffit", ""),
    (0, b"StuffIt!", STUFFIT, "application/x-stuffit", ""),
    // The ZPAQ Open Standard Format for Highly Compressed Data, level 2,
    // section 3: the tag that can come first, and a block with its level.
    (0, b"7kSt", "ZPAQ file", "", ""),
    (0, b"zPQ\x01", "ZPAQ stream, level 1", "", ""),
    (0, b"zPQ\x02", "ZPAQ stream, level 2", "", ""),
    // Parity Volume Set Specification 2.0, "Packet Header".
    (0, b"PAR2\0PKT", "Parity Archive Volume Set", "", ""),
    // RFC 3284 section 4.1.
    (0, b"\xd6\xc3\xc4", "VCDIFF binary diff", "", ""),
    // gitformat-bundle(5).
    (0, b"# v2 git bundle\n", "Git bundle", "", ""),
    // BitTorrent BEP 3 and BEP 12: a dictionary with sorted keys.
    (
        0,
        b"d8:announce",
        "BitTorrent file",
        "application/x-bittorrent",
        "torrent",
    ),
    (
        0,
        b"d13:announce-list",
        "BitTorrent file",
        "application/x-bittorrent",
        "torrent",
    ),
    // The RAR archive format of releases before 1.50, in RAR's technical note.
    (
        0,
        b"RE\x7e\x5e",
        "RAR archive data (<v1.5)",
        "application/vnd.rar",
        "rar/cbr",
    ),
    // RAR 5.0 archive format, "RAR 5.0 signature".
    (
        0,
        b"Rar!\x1a\x07\x01\0",
        "RAR archive data, v5",
        "application/vnd.rar",
        "rar",
    ),
];

pub fn identify(head: &[u8]) -> Option<Match> {
    signed(head, SIGNS)
        .or_else(|| stream(head))
        .or_else(|| library(head))
        .or_else(|| rpm(head))
        .or_else(|| rar(head))
        .or_else(|| cabinet(head))
        .or_else(|| git(head))
        .or_else(|| imaging(head))
        .or_else(|| xar(head))
        .or_else(|| ace(head))
        .or_else(|| arj(head))
        .or_else(|| lha(head))
        .or_else(|| arc(head))
        .or_else(|| lzma(head))
        .or_else(|| stuffit(head))
}

/// The same wiki, on the first format: four letters, and four more after 10
/// bytes. The reference shows the type of the file from its third letter on.
fn stuffit(head: &[u8]) -> Option<Match> {
    (head.starts_with(b"SIT!") && head.get(10..14) == Some(b"rLau"))
        .then(|| Match::new("StuffIt Archive (data) : T!", "application/x-stuffit"))
}

/// Compressed streams, and files that hold only a version after their name.
fn stream(head: &[u8]) -> Option<Match> {
    let version = |i: usize| head.get(i).copied();
    let answer = |text: String, mime| Some(Match::new(text, mime));
    // 7z Format description, "SignatureHeader".
    if head.starts_with(b"7z\xbc\xaf\x27\x1c") {
        let text = format!(
            "7-zip archive data, version {}.{}",
            version(6)?,
            version(7)?
        );
        return answer(text, "application/x-7z-compressed").map(|m| m.extensions("7z/cb7"));
    }
    // The lzip manual, "File format".
    if head.starts_with(b"LZIP") {
        let text = format!("lzip compressed data, version: {}", version(4)?);
        return answer(text, "application/x-lzip").map(|m| m.extensions("lz"));
    }
    // ISO 28500, "The WARC record": the first line of a web archive is WARC/ and the version.
    if let Some(rest) = head.strip_prefix(b"WARC/") {
        let line = rest
            .iter()
            .take_while(|&&b| !matches!(b, b'\r' | b'\n' | 0));
        let mut text = b"WARC Archive version ".to_vec();
        text.extend(line);
        return Some(Match::new(text, "application/warc"));
    }
    // The header that compress writes: the low five bits give its -b option.
    if head.starts_with(b"\x1f\x9d") {
        let text = format!("compress'd data {} bits", version(2)? & 31);
        return answer(text, "application/x-compress").map(|m| m.extensions("Z"));
    }
    // lrzip's magic.header.txt, "Byte Content".
    if head.starts_with(b"LRZI") {
        let text = format!(
            "LRZIP compressed data - version {}.{}",
            version(4)?,
            version(5)?
        );
        return answer(text, "application/x-lrzip");
    }
    // Chrome for Developers, "CRX package format".
    if head.starts_with(b"Cr24") {
        let text = format!("Google Chrome extension, version {}", le32(head, 4)?);
        return answer(text, "application/x-chrome-extension");
    }
    // "SZDD and KWAJ compressed file formats", by Stuart Caie.
    if head.starts_with(b"SZDD\x88\xf0\x27\x33") {
        let mut text = b"MS Compress archive data, SZDD variant".to_vec();
        if let last @ 0x21..=0x7e = version(9)? {
            let last = char::from(last);
            say!(text, ", {last} is last character of original name");
        }
        say!(text, ", original size: {} bytes", le32(head, 10)?);
        return Some(Match::new(text, "application/x-ms-compress-szdd").extensions("??_"));
    }
    if head.starts_with(b"KWAJ\x88\xf0\x27\xd1") {
        let text = format!(
            "MS Compress archive data, KWAJ variant, {} method, {} offset",
            le16(head, 8)?,
            hex(le16(head, 10)?),
        );
        return answer(text, "application/x-ms-compress-kwaj").map(|m| m.extensions("??_"));
    }
    lzop(head)
}

/// The header that lzop writes. Its method and system come after the versions
/// of the program and the library, and a later program adds two bytes.
fn lzop(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"\x89LZO\0\r\n\x1a\n")?;
    let version = be16(header, 0)?;
    let mut text = b"lzop compressed data - version ".to_vec();
    say!(text, "{}.{:03x},", version >> 12, version & 0xfff);
    let (method, flags) = match version {
        0x940.. => (6, 8),
        _ => (4, 5),
    };
    match header.get(method)? {
        1 => say!(text, " LZO1X-1,"),
        2 => say!(text, " LZO1X-1(15),"),
        3 => say!(text, " LZO1X-999,"),
        _ => {}
    }
    match header.get(flags)? {
        0 => say!(text, " os: MS-DOS"),
        1 => say!(text, " os: Amiga"),
        2 => say!(text, " os: VMS"),
        3 => say!(text, " os: Unix"),
        5 => say!(text, " os: Atari"),
        6 => say!(text, " os: OS/2"),
        7 => say!(text, " os: MacOS"),
        10 => say!(text, " os: Tops/20"),
        11 => say!(text, " os: WinNT"),
        14 => say!(text, " os: Win32"),
        _ => {}
    }
    Some(Match::new(text, "application/x-lzop").extensions("lzo"))
}

/// LZMA specification (2015-06-14), "LZMA file format": the usual properties, a
/// dictionary, and the size, or all ones for a stream with an end mark.
fn lzma(head: &[u8]) -> Option<Match> {
    let [0x5d, 0, 0, a, b, ..] = head else {
        return None;
    };
    // Encoders use a power of two, or one and a half of one.
    let size = u32::from_le_bytes([0, 0, *a, *b]);
    if size.count_ones() != 1 && !(size.count_ones() == 2 && size & size >> 1 != 0) {
        return None;
    }
    let text = match le64(head, 5)? {
        u64::MAX => "LZMA compressed data, streamed".into(),
        size => format!("LZMA compressed data, non-streamed, size {size}"),
    };
    Some(Match::new(text, "application/x-lzma").extensions("lzma"))
}

/// RFC 1950 section 2.2: the method, the window, and a check on both. That is
/// little to go by, so it counts only for what is not text.
pub fn zlib(head: &[u8]) -> Option<Match> {
    let &[method, flags, _, _, _, _, _, _, ..] = head else {
        return None;
    };
    let sum = u16::from_be_bytes([method, flags]);
    (method & 15 == 8 && method >> 4 < 8 && sum % 31 == 0)
        .then(|| Match::new("zlib compressed data", "application/zlib"))
}

/// The System V ABI, "Archive File", for the headers, the BSD manual page ar(5)
/// for the other names, deb(5), and deb-split(5).
fn library(head: &[u8]) -> Option<Match> {
    if let Some(member) = head.strip_prefix(b"!<thin>\n") {
        let mut text = b"thin archive".to_vec();
        if member.starts_with(b"/ ") {
            let count = be32(member, 60)?;
            let entries = if count == 1 { "entry" } else { "entries" };
            say!(text, " with {count} symbol {entries}");
        }
        return Some(Match::new(text, ""));
    }
    let start = head.strip_prefix(b"!<arch>\n")?;
    if start.starts_with(b"debian-binary") {
        let version = string(start.get(60..)?, 32);
        let mut text = b"Debian binary package (format ".to_vec();
        text.extend(version);
        text.push(b')');
        if version.starts_with(b"2.") {
            if let Some((name, _)) = member(start, 1) {
                text.extend(b", with ");
                text.extend(&name[..15]);
            }
            let names = (1..16).map_while(|n| member(start, n));
            let data = names
                .map(|(name, _)| name.trim_ascii_end())
                .find_map(|name| name.strip_prefix(b"data.tar."));
            if let Some(kind) = data {
                text.extend(b", data compression ");
                text.extend(kind.strip_suffix(b"/").unwrap_or(kind));
            }
        }
        return Some(Match::new(text, DEBIAN).extensions("deb/udeb/ipk"));
    }
    if start.starts_with(b"debian-split") {
        let (_, part) = member(start, 0)?;
        let mut lines = part.split(|&b| b == b'\n');
        let mut line = || lines.next().unwrap_or_default();
        let mut text = b"part of multipart Debian package (format ".to_vec();
        for (words, line) in [
            ("", line()),
            ("), ", line()),
            (" ", line()),
            (", MD5 ", line()),
            (", unsplitted size ", line()),
            (", part length ", line()),
            (", part ", line()),
            (", ", line()),
        ] {
            text.extend(words.bytes());
            text.extend(line);
        }
        return Some(Match::new(text, DEBIAN).extensions("deb/udeb"));
    }
    // The name after a BSD header may be that of an index of 64-bit offsets, which is not told.
    let index = |name: &[u8]| name.starts_with(b"__.SYMDEF");
    let old = |name: &[u8]| index(name) && !name.starts_with(b"__.SYMDEF_64");
    let random = index(start)
        || start.starts_with(b"#1/") && member(start, 0).is_some_and(|(_, content)| old(content));
    let text = if random {
        "current ar archive random library"
    } else {
        "current ar archive"
    };
    Some(Match::new(text, "application/x-archive").extensions("a/lib/ar"))
}

/// The name, with its padding, and the content of a member of an archive.
fn member(mut rest: &[u8], number: usize) -> Option<(&[u8], &[u8])> {
    for left in (0..=number).rev() {
        let (header, after) = rest.split_at_checked(60)?;
        let size = std::str::from_utf8(header[48..58].trim_ascii()).ok()?;
        let size: usize = size.parse().ok()?;
        if left == 0 {
            return Some((&header[..16], &after[..size.min(after.len())]));
        }
        rest = after.get(size.checked_next_multiple_of(2)?..)?;
    }
    None
}

/// Linux Standard Base Core 5.0, "Package File Format", "Lead Section". The
/// numbers of the architectures are those of RPM's rpmrc.
fn rpm(head: &[u8]) -> Option<Match> {
    let lead = head.strip_prefix(b"\xed\xab\xee\xdb")?;
    let mut text = format!("RPM v{}.{}", lead.first()?, lead.get(1)?);
    let machine = match be16(lead, 4)? {
        1 => " i386/x86_64",
        2 => " Alpha/Sparc64",
        3 => " Sparc",
        4 => " MIPS",
        5 => " PowerPC",
        6 => " 68000",
        7 => " SGI",
        8 => " RS6000",
        9 => " IA64",
        10 => " Sparc64",
        11 => " MIPSel",
        12 => " ARM",
        13 => " MiNT",
        14 => " S/390",
        15 => " S/390x",
        16 => " PowerPC64",
        17 => " SuperH",
        18 => " Xtensa",
        19 => " AArch64",
        20 => " MIPSr6",
        21 => " MIPS64r6",
        22 => " RISC-V64",
        23 => " LoongArch64",
        255 => " noarch",
        _ => "",
    };
    match be16(lead, 2)? {
        0 => text += &[" bin", machine].concat(),
        1 => text += " src",
        _ => {}
    }
    Some(Match::new(text, "application/x-rpm"))
}

/// RAR's technical note for versions 1.50 to 4, "Archive header" and "File
/// header". The first file tells the system and the version to extract it.
fn rar(head: &[u8]) -> Option<Match> {
    let blocks = head.strip_prefix(b"Rar!\x1a\x07\0")?;
    let flags = le16(blocks, 3)?;
    let mut text = b"RAR archive data".to_vec();
    let first = le16(blocks, 5)
        .and_then(|n| blocks.get(usize::from(n)..))
        .filter(|block| flags & 0x80 == 0 && block.get(2) == Some(&0x74));
    let first = first.and_then(|block| Some((*block.get(15)?, *block.get(24)?)));
    match first {
        Some((_, version)) if version != 29 => {
            say!(text, ", v{}.{}", version / 10, version % 10);
        }
        _ => say!(text, ", v4"),
    }
    let system = first.and_then(|(system, _)| {
        ["MS-DOS", "OS/2", "Win32", "Unix", "Mac OS", "BeOS"].get(usize::from(system))
    });
    if let Some(system) = system {
        say!(text, ", os: {system}");
    }
    const FLAGS: [(u16, &str); 8] = [
        (1, "ArchiveVolume"),
        (2, "Commented"),
        (4, "Locked"),
        (8, "Solid"),
        (0x10, "NewVolumeNaming"),
        (0x40, "RecoveryRecordPresent"),
        (0x80, "EncryptedBlockHeader"),
        (0x100, "FirstVolume"),
    ];
    let mut names = FLAGS.iter().filter(|(bit, _)| flags & bit != 0).peekable();
    if names.peek().is_some() {
        say!(text, ", flags:");
    }
    for (i, (_, name)) in names.enumerate() {
        say!(text, "{} {name}", if i == 0 { "" } else { "," });
    }
    Some(Match::new(text, "application/vnd.rar").extensions("rar/cbr"))
}

/// [MS-CAB] sections 2.1 (CFHEADER), 2.2 (CFFOLDER), and 2.3 (CFFILE).
fn cabinet(head: &[u8]) -> Option<Match> {
    if !head.starts_with(b"MSCF\0\0\0\0") {
        return None;
    }
    let first = usize::try_from(le32(head, 16)?).ok()?;
    let version = be16(head, 24)?;
    let (folders, files) = (le16(head, 26)?, le16(head, 28)?);
    let (flags, id, number) = (le16(head, 30)?, le16(head, 32)?, le16(head, 34)?);
    let mut listed = Vec::new();
    let mut at = first;
    let mut name = &[][..];
    for i in 0..files.min(2) {
        let Some(time) = le16(head, at.checked_add(12)?) else {
            break;
        };
        let day = le16(head, at + 10)?;
        let bits = le16(head, at + 14)?;
        let this = string(head.get(at + 16..)?, 256);
        say!(listed, " last modified {}", pack::dos_date(day, time));
        // [MS-CAB] 2.3, attribs: read only, hidden, system, run after
        // extraction, archive, and a name in UTF-8.
        let marks = [
            (1, "R"),
            (2, "H"),
            (4, "S"),
            (0x20, "A"),
            (0x40, "X"),
            (0x80, "Utf"),
        ];
        let marks: String = marks
            .iter()
            .filter(|(bit, _)| bits & bit != 0)
            .map(|(_, mark)| *mark)
            .collect();
        if !marks.is_empty() {
            say!(listed, " +{marks}");
        }
        listed.extend(b" \"");
        listed.extend(this);
        listed.push(b'"');
        if i == 0 {
            name = this;
        }
        at += 17 + this.len();
    }
    let (kind, extensions) = match (flags, files) {
        _ if name.eq_ignore_ascii_case(b"wsusscan.cab") => ("Microsoft Standalone Update", "msu"),
        (0, 1) => ("Windows 2000/XP setup", "_/?_/??_"),
        (0, _) => ("many", "cab"),
        _ => ("single", "cab"),
    };
    let mut text = b"Microsoft Cabinet archive data".to_vec();
    say!(
        text,
        ", {kind}, {} bytes, {files} file{}, at {}",
        le32(head, 8)?,
        if files == 1 { "" } else { "s" },
        hex(le32(head, 16)?),
    );
    text.extend(listed);
    if version != 0x301 {
        say!(text, " version {}", hex(version));
    }
    if folders > 1 {
        say!(text, ", {folders} cffolders");
    }
    if flags != 0 {
        say!(text, ", flags {}", hex(flags));
    }
    if id != 0 {
        say!(text, ", ID {id}");
    }
    say!(text, ", number {}", u32::from(number) + 1);
    let mut at = Some(36);
    if flags & 4 != 0 {
        say!(text, ", extra bytes");
        at = None;
    }
    for (bit, word) in [(1, "previous"), (2, "next")] {
        if let Some(start) = at.filter(|_| flags & bit != 0) {
            let name = string(head.get(start..)?, 256);
            let disk = string(head.get(start + name.len() + 1..)?, 256);
            say!(text, ", {word} ");
            text.extend(name);
            text.extend(b" disk ");
            text.extend(disk);
            at = Some(start + name.len() + disk.len() + 2);
        }
    }
    if let Some(folder) = at.filter(|_| matches!(flags, 0 | 3)) {
        let blocks = le16(head, folder + 4)?;
        let words = if blocks > 1 { "blocks" } else { "block" };
        let method = hex(le16(head, folder + 6)?);
        say!(text, ", {blocks} data{words}, {method} compression");
    }
    Some(Match::new(text, "application/vnd.ms-cab-compressed").extensions(extensions))
}

/// gitformat-index(5) and gitformat-pack(5).
fn git(head: &[u8]) -> Option<Match> {
    let number = |offset| be32(head, offset);
    let text = match head.first_chunk()? {
        b"DIRC" if number(4)? < 16 => {
            format!("Git index, version {}, {} entries", number(4)?, number(8)?)
        }
        b"PACK" if number(4)? < 16 => {
            let text = format!("Git pack, version {}, {} objects", number(4)?, number(8)?);
            return Some(Match::new(text, "application/x-git").extensions("pack"));
        }
        b"\xfftOc" => format!("Git pack index, version {}", number(4)?),
        _ => return None,
    };
    Some(Match::new(text, ""))
}

/// Microsoft, "Windows Imaging File Format (WIM)" (2007), "Header".
fn imaging(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"MSWIM\0\0\0")?;
    let (version, flags) = (le32(header, 4)?, le32(header, 8)?);
    let (part, parts) = (le16(header, 32)?, le16(header, 34)?);
    let mut text = b"Windows imaging (".to_vec();
    let extensions = if flags & 8 != 0 {
        say!(text, "SWM {part} of {parts}");
        "swm"
    } else if version >> 8 & 0xff == 14 {
        say!(text, "ESD");
        "esd"
    } else {
        say!(text, "WIM");
        "wim/wim2"
    };
    say!(
        text,
        ") image v{}.{}",
        version >> 16 & 0xff,
        version >> 8 & 0xff
    );
    match le32(header, 36)? {
        0 => {}
        1 => say!(text, ", 1 image"),
        n => say!(text, ", {n} images"),
    }
    if flags & 2 != 0 {
        say!(
            text,
            "{} compressed",
            match flags >> 16 & 15 {
                2 => ", XPRESS",
                4 => ", LZX",
                8 => ", LZMS",
                _ => "",
            }
        );
    }
    for (bit, words) in [(4, ", read only"), (0x20, ", metadata only")] {
        if flags & bit != 0 {
            text.extend(words.bytes());
        }
    }
    Some(Match::new(text, "application/x-ms-wim").extensions(extensions))
}

/// The xar format page of the project, "The Header" and "The Heap", which has the
/// checksum of the table of contents first, and then the first file.
fn xar(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"xar!")?;
    let start = be16(header, 0)?;
    let size = u64::from_be_bytes(crate::field(header, 4)?);
    let number = be32(header, 20)?;
    let checks = [
        ("no", 0),
        ("SHA-1", 20),
        ("MD5", 16),
        ("SHA-256", 32),
        ("SHA-512", 64),
    ];
    let check = usize::try_from(number).ok().and_then(|n| checks.get(n));
    let mut text = b"xar archive".to_vec();
    if start != 28 {
        say!(text, ", header size {start}");
    }
    say!(text, " compressed TOC: {size}, ");
    match check {
        Some((name, _)) => say!(text, "{name} checksum"),
        None => say!(text, "unknown {number:#x} checksum"),
    }
    let file = check.and_then(|&(_, sum)| {
        let at = size.checked_add(u64::from(start) + sum)?;
        head.get(usize::try_from(at).ok()?..)
    });
    if let Some(file) = file {
        if let Some(found) = zlib(file) {
            say!(text, ", contains  ");
            text.extend(found.description);
        } else if let Some(found) = pack::bzip2(file).or_else(|| pack::xz(file)) {
            say!(text, ", contains \n- ");
            text.extend(found.description);
        }
    }
    Some(Match::new(text, "application/x-xar").extensions("xar/pkg/xip"))
}

/// "Technical information of the archiver ACE v1.2", "Archive header".
fn ace(head: &[u8]) -> Option<Match> {
    let header = head.get(7..)?.strip_prefix(b"**ACE**")?;
    let &[extract, made, system, ..] = header else {
        return None;
    };
    const SYSTEMS: [&str; 11] = [
        "MS-DOS", "OS/2", "Win/32", "Unix", "MacOS", "WinNT", "Primos", "AppleGS", "Atari",
        "Vax/VMS", "Amiga",
    ];
    let mut text = b"ACE archive data".to_vec();
    say!(text, " version {made}");
    if let Some(system) = SYSTEMS.get(usize::from(system)) {
        say!(text, ", from {system}");
    }
    say!(text, ", version {extract} to extract");
    let flags = le16(head, 5)?;
    for (bit, words) in [
        (2, "contains comment"),
        (0x200, "sfx"),
        (0x800, "multi-volume"),
        (0x1000, "contains AV-String"),
        (0x2000, "with recovery record"),
        (0x4000, "locked"),
        (0x8000, "solid"),
    ] {
        if flags & bit != 0 {
            say!(text, ", {words}");
        }
    }
    Some(Match::new(text, "application/x-ace-compressed").extensions("ace"))
}

/// Robert K. Jung, "ARJ Technical Information", "Structure of main header".
fn arj(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"\x60\xea")?;
    // The first part of the header is 30 bytes, or 34 with extra data, and the
    // seventh is the file type, which is 2 for the main header.
    let &[_, _, first @ 30..=48, version, _, system, flags, _, 2, ..] = header else {
        return None;
    };
    if le16(header, 0)? > 2600 {
        return None;
    }
    let mut text = b"ARJ archive data, ".to_vec();
    let name = string(header.get(2 + usize::from(first)..)?, 256);
    // The first part of an archive in several parts can be a program.
    let extensions = if name.is_empty() {
        say!(text, "SFX multi-volume, ");
        "e01/e02"
    } else {
        "arj"
    };
    say!(text, "v{version}");
    for (bit, words) in [
        (1, "password-protected"),
        (2, "ANSI codepage"),
        (4, "multi-volume"),
        (8, "recoverable"),
        (0x10, "slash-switched"),
        (0x20, "backup"),
        (0x40, "secured"),
        (0x80, "dual-name"),
    ] {
        if flags & bit != 0 {
            say!(text, ", {words}");
        }
    }
    // The date and time of MS-DOS.
    let day = le16(header, 12)?;
    const MONTHS: &str = "janfebmaraprmayjunjulaugsepoctnovdec";
    let month = usize::from(day >> 5 & 15).wrapping_sub(1).saturating_mul(3);
    if let Some(month) = MONTHS.get(month..month.saturating_add(3)) {
        say!(text, ", created {} {month} 1980+{}", day & 31, day >> 9);
    }
    text.extend(b", original name: ");
    text.extend(name);
    const SYSTEMS: [&str; 12] = [
        "MS-DOS",
        "PRIMOS",
        "Unix",
        "Amiga",
        "Macintosh",
        "OS/2",
        "Apple ][ GS",
        "Atari ST",
        "NeXT",
        "VAX/VMS",
        "WIN95",
        "WIN32",
    ];
    if let Some(system) = SYSTEMS.get(usize::from(system)) {
        say!(text, ", os: {system}");
    }
    Some(Match::new(text, "application/x-arj").extensions(extensions))
}

/// Haruyasu Yoshizaki's description of the LHarc format, with header levels 0
/// to 2: the method, the level at byte 20, and the name after it.
fn lha(head: &[u8]) -> Option<Match> {
    let [b'-', a, b, c, b'-'] = crate::field(head, 2)? else {
        return None;
    };
    let (kind, extensions) = match [a, b, c] {
        [b'l', b'h', b'0'] => ("  LHarc 1.x/ARX archive data ", "lha/lzh"),
        [b'l', b'h', b'1'] => ("  LHarc 1.x/ARX archive data ", "lha/lzh/ice"),
        [b'l', b'h', b'2' | b'3'] => ("  LHa 2.x? archive data ", "lha/lzh"),
        [b'l', b'h', b'd'] => ("  LHa 2.x? archive data ", "lha/lzh"),
        [b'l', b'h', b'5'] => ("  LHa (2.x) archive data ", "lha/lzh/rom/bin"),
        [b'l', b'h', b'4' | b'6'] => ("  LHa (2.x) archive data ", "lha/lzh"),
        [b'l', b'h', b'7'] => ("  LHa (2.x)/LHark archive data ", "lha/lzh"),
        [b'l', b'h', b'8'..=b'9'] => ("  LHa (Joe Jared) archive ", "lha/lzh"),
        [b'l', b'h', b'x'] => ("  LHa (UNLHA32) archive ", "lha/lzh"),
        [b'l', b'z', b's'] => ("   LHa/LZS archive data", "lzs"),
        [b'l', b'z', b'4' | b'5'] => ("   LHarc 1.x archive data", "lzs"),
        [b'p', b'm', b'0'..=b'2'] => ("  PMarc archive data", "pma"),
        _ => return None,
    };
    let level = *head.get(20)?;
    let length = usize::from(*head.get(21)?);
    let mut text = kind.as_bytes().to_vec();
    say!(
        text,
        " [{}{}{}]",
        char::from(a),
        char::from(b),
        char::from(c)
    );
    let name = (level < 2)
        .then(|| head.get(22..22 + length))
        .flatten()
        .filter(|name| !name.is_empty());
    // The system comes after a checksum of two bytes.
    let system = match level {
        0 => None,
        1 => head.get(24 + length),
        _ => head.get(23),
    };
    if let Some(&system) = system.filter(|b| b.is_ascii_graphic()) {
        say!(text, ", '{}' OS", char::from(system));
    }
    if let Some(name) = name {
        text.extend(b", with \"");
        text.extend(string(name, 256));
        text.push(b'"');
    }
    Some(Match::new(text, "application/x-lzh-compressed").extensions(extensions))
}

/// System Enhancement Associates, "ARC-FILE.INF" (1986): a mark, the method,
/// and a name of up to 12 characters and a NUL.
fn arc(head: &[u8]) -> Option<Match> {
    let &[0x1a, method, ref rest @ ..] = head else {
        return None;
    };
    let name = rest.get(..13)?;
    let end = name.iter().position(|&b| b == 0)?;
    if end == 0 || !name[..end].iter().all(u8::is_ascii_graphic) {
        return None;
    }
    let method = match method {
        2 => "uncompressed",
        3 => "packed",
        4 => "squeezed",
        6 => "crunched",
        8 => "dynamic LZW",
        9 => "squashed",
        _ => return None,
    };
    let text = format!("ARC archive data, {method}");
    Some(Match::new(text, "application/x-arc"))
}
