//! Files of home computers, game consoles, and old Macs, and of the programs for MS-DOS and
//! CP/M. "The wiki" is Archive Team's file format wiki, and "the list" is Wikipedia's "List of
//! file signatures".
use crate::{be16, be32, hex, le16, le32, say, signed, string, Input, Match, Sign};

const SIGNS: &[Sign] = &[
    // The wiki, "Amiga Hunk".
    (
        0,
        b"\0\0\x03\xf3",
        "AmigaOS loadseg()ble executable/binary",
        "",
        "",
    ),
    (0, b"\0\0\x03\xe7", "AmigaOS object/library data", "", ""),
    // The wiki, "DMS", and the list for the archives.
    (0, b"DMS!", "DMS archive data", "", ""),
    (0, b"HLSQZ", "Squeeze It archive data", "", ""),
    (
        0,
        b"RNC\x01",
        "PRO-PACK archive data (compression 1)",
        "",
        "",
    ),
    (
        0,
        b"RNC\x02",
        "PRO-PACK archive data (compression 2)",
        "",
        "",
    ),
    // The wiki, "LBR", "Identification".
    (0, b"\0           \0\0", "LBR archive data", "", ""),
    // The wiki, "NuFX", "Identification".
    (
        0,
        b"N\xf5F\xe9l\xe5",
        "NuFile archive (apple ][) data",
        "",
        "",
    ),
    // RFC 1740, "Magic number".
    (
        0,
        b"\0\x05\x16\0",
        "AppleSingle encoded Macintosh file",
        "",
        "",
    ),
    (
        0,
        b"\0\x05\x16\x07",
        "AppleDouble encoded Macintosh file",
        "",
        "",
    ),
    // The list, "macOS file Alias".
    (0, b"book\0\0\0\0mark\0\0\0\0", "MacOS Alias file", "", ""),
];

pub fn identify(input: &Input) -> Option<Match> {
    let head = input.head;
    signed(head, SIGNS)
        .or_else(|| packed(head))
        .or_else(|| archive(head))
        .or_else(|| disk(head, input.size))
        .or_else(|| zoo(head))
        .or_else(|| tape(head))
        .or_else(|| cartridge(head))
        .or_else(|| console(head))
        .or_else(|| game(head))
        .or_else(|| sheet(head))
        .or_else(|| works(head))
        .or_else(|| floppy(head, input.size))
        .or_else(|| binary(head, input.size))
        .or_else(|| resources(input))
        .or_else(|| screen(head, input.size))
        .or_else(|| table(head))
}

/// The wiki, "PowerPacker": the two versions. Four bytes of the efficiency follow, and the
/// names of its five settings are those that the reference answers.
fn packed(head: &[u8]) -> Option<Match> {
    let rest = head.strip_prefix(b"PP")?;
    let version = match rest.first_chunk()? {
        b"11" => "1.1",
        b"20" => "2.0",
        _ => return None,
    };
    let speed = match rest.get(2..6)? {
        [9, 9, 9, 9] => ", fast compression",
        [9, 10, 10, 10] => ", mediocre compression",
        [9, 10, 11, 11] => ", good compression",
        [9, 10, 12, 12] => ", very good compression",
        [9, 10, 12, 13] => ", best compression",
        _ => return None,
    };
    let speed = if version == "2.0" { speed } else { "" };
    Some(Match::new(
        format!("Power Packer {version} compressed data{speed}"),
        "",
    ))
}

/// The wiki, "ADF (Amiga)" and "Amiga double density disk": all of a disk, or of one with
/// twice as much. The fourth byte is the kind of its file system.
fn disk(head: &[u8], size: Option<u64>) -> Option<Match> {
    let &kind = head.strip_prefix(b"DOS")?.first()?;
    if kind > 5 || !matches!(size.unwrap_or(head.len() as u64), 901_120 | 1_802_240) {
        return None;
    }
    let found = Match::new("Amiga DOS disk", "application/x-amiga-disk-format");
    Some(found.extensions("adf"))
}

/// The wiki, "HA": the number of files, and in the next byte the way the first is packed. That
/// is little to go by, so a text is none, nor is one of very many files, as in the reference.
fn archive(head: &[u8]) -> Option<Match> {
    let rest = head.strip_prefix(b"HA")?;
    let (count, kind) = (le16(rest, 0)?, *rest.get(2)?);
    if !(1..=1024).contains(&count) || crate::readable(head) {
        return None;
    }
    let kind = match (kind >> 4, kind & 15) {
        (1 | 2, 0) => "CPY",
        (1 | 2, 1) => "ASC",
        (1 | 2, 2) => "HSC",
        (1 | 2, 14) => "DIR",
        (1 | 2, 15) => "SPECIAL",
        _ => return None,
    };
    let files = if count == 1 { "file" } else { "files" };
    let words = format!("HA archive data {count} {files}, first is type {kind}");
    Some(Match::new(words, ""))
}

/// Corion.net, "The ZOO Archive File Format": the archive header, and the entry of the first
/// file with its name at 26h.
fn zoo(head: &[u8]) -> Option<Match> {
    const TAG: u32 = 0xfdc4_a7dc;
    if le32(head, 20)? != TAG {
        return None;
    }
    let mut out = b"Zoo archive data".to_vec();
    if let Some(version) = head.strip_prefix(b"ZOO ").and_then(|rest| rest.get(..4)) {
        if version.iter().all(|&b| b.is_ascii_digit() || b == b'.') {
            out.extend([b", v", version].concat());
        }
    }
    let &[major, minor] = head.get(32..)?.first_chunk()?;
    say!(out, ", modify: v{major}.{minor}+");
    let at = le32(head, 24)?;
    let entry = head
        .get(at as usize..)
        .filter(|entry| le32(entry, 0) == Some(TAG));
    if let Some(entry) = entry {
        first_of_zoo(&mut out, at, entry);
    }
    Some(Match::new(out, "application/x-zoo").extensions("zoo/bak"))
}
fn first_of_zoo(out: &mut Vec<u8>, at: u32, entry: &[u8]) -> Option<()> {
    let kind = match entry.get(5)? {
        0 => "not-compressed",
        1 => "lzd",
        2 => "lzh",
        _ => "unknown",
    };
    let (next, crc) = (le32(entry, 6)?, le16(entry, 0x12)?);
    let (size, stored) = (le32(entry, 0x14)?, le32(entry, 0x18)?);
    let &[major, minor] = entry.get(0x1c..)?.first_chunk()?;
    say!(
        out,
        ", extract: v{major}.{minor}+; at {at} method={kind}, next entry at {next}"
    );
    say!(out, ", CRC {crc:#06x}, size {size} ({stored} compressed), ");
    out.extend(string(entry.get(0x26..)?, 13));
    let (day, time) = (le16(entry, 0x0e)?, le16(entry, 0x10)?);
    let month = usize::from(day >> 5 & 15)
        .checked_sub(1)
        .and_then(|at| MONTHS.get(at))?;
    let (date, year) = (day & 31, 1980 + (day >> 9));
    let (hour, minute, second) = (time >> 11, time >> 5 & 63, time % 32 * 2);
    say!(
        out,
        ", modified {month} {date:02} {year} {hour:02}:{minute:02}:{second:02}"
    );
    Some(())
}
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Peter Schepers, "T64 (Tape containers for C64s)" and "P00/S00/U00/R00"; the TZX
/// specification 1.20 of World of Spectrum.
fn tape(head: &[u8]) -> Option<Match> {
    if let Some(rest) = head.strip_prefix(b"ZXTape!\x1a") {
        let words = format!(
            "Spectrum .TZX data version {}.{}",
            rest.first()?,
            rest.get(1)?
        );
        return Some(Match::new(words, "application/x-spectrum-tzx").extensions("tzx/cdt"));
    }
    if let Some(name) = head.strip_prefix(b"C64File\0") {
        let mut out = b"PC64 Emulator file \"".to_vec();
        out.extend(string(name, 16));
        out.push(b'"');
        return Some(Match::new(out, ""));
    }
    let named = head.get(..32).is_some_and(|start| {
        start.starts_with(b"C64") && start.windows(4).any(|part| part == b"tape")
    });
    if !named || crate::readable(head) {
        return None;
    }
    let (version, most, used) = (le16(head, 32)?, le16(head, 34)?, le16(head, 36)?);
    let mut out = format!("Commodore Tape image Version:{version:#x}").into_bytes();
    say!(out, " Entries:{used} Name:");
    out.extend(head.get(40..64)?.trim_ascii_end());
    say!(out, " MaxFiles:{most}");
    let (kind, drive) = (*head.get(64)?, *head.get(65)?);
    if kind != 1 {
        say!(out, ", C64 file type {}", hex(kind));
    }
    let (start, end, at) = (le16(head, 66)?, le16(head, 68)?, le32(head, 72)?);
    if start != 0x801 {
        say!(out, ", load address {start:#06x}");
    }
    say!(out, ", end address {end:#06x}, at {} \"", hex(at));
    out.extend(head.get(80..96)?.trim_ascii_end());
    let kind = match drive & 0x8f {
        0 => "Scratched",
        0x81 => "SEQ",
        0x82 | 1 => "PRG",
        0x83 => "USR",
        0x84 => "REL",
        _ => "PRG",
    };
    say!(out, "\" {kind} type");
    Some(Match::new(out, "").extensions("t64"))
}

/// Peter Schepers, "CRT - CaRTridge Images".
fn cartridge(head: &[u8]) -> Option<Match> {
    const KINDS: [&str; 28] = [
        "Normal cartridge",
        "Action Replay",
        "KCS Power Cartridge",
        "Final Cartridge III",
        "Simons Basic",
        "Ocean type 1",
        "Expert Cartridge",
        "Fun Play, Power Play",
        "Super Games",
        "Atomic Power",
        "Epyx Fastload",
        "Westermann Learning",
        "Rex Utility",
        "Final Cartridge I",
        "Magic Formel",
        "C64 Game System, System 3",
        "WarpSpeed",
        "Dinamic",
        "Zaxxon, Super Zaxxon (SEGA)",
        "Magic Desk, Domark, HES Australia",
        "Super Snapshot 5",
        "Comal-80",
        "Structured Basic",
        "Ross",
        "Dela EP64",
        "Dela EP7x8",
        "Dela EP256",
        "Rex EP256",
    ];
    if !head.starts_with(b"C64 CARTRIDGE   ") {
        return None;
    }
    let mut out = b"Commodore 64 cartridge: \"".to_vec();
    out.extend(string(head.get(32..64)?, 32));
    out.extend(b"\", ");
    let kind = be16(head, 22)?;
    let lines = (*head.get(24)?, *head.get(25)?);
    match (kind, KINDS.get(usize::from(kind))) {
        // With its two lines active, which are 0, the cartridge has both halves of 16 KB.
        (0, _) => out.extend(match lines {
            (0, 0) => &b"16 KB game"[..],
            (0, _) => b"8 KB game",
            (_, 0) => b"UltiMax mode",
            _ => b"RAM/disabled",
        }),
        (_, Some(name)) => out.extend(name.bytes()),
        _ => say!(out, "unknown type {kind:#x}"),
    }
    let chip = head.get(64..).filter(|rest| rest.starts_with(b"CHIP"));
    if let Some(length) = chip.and_then(|chip| be32(chip, 4)) {
        say!(out, ", packet length {}", hex(length));
    }
    Some(Match::new(out, "application/x-commodore-crt").extensions("crt"))
}

fn console(head: &[u8]) -> Option<Match> {
    nes(head)
        .or_else(|| game_boy(head))
        .or_else(|| mega_drive(head))
}

/// NESdev Wiki, "iNES", "Flags 6", "Flags 7", and "NES 2.0".
fn nes(head: &[u8]) -> Option<Match> {
    let rest = head.strip_prefix(b"NES\x1a")?;
    let &[code, pictures, first, second] = rest.first_chunk()?;
    let new = second & 0x0c == 8;
    let mut out = b"NES ROM image (iNES)".to_vec();
    if new {
        out.extend(b" (NES 2.0)");
    }
    say!(out, ": {code}x16k PRG, {pictures}x8k CHR");
    out.extend(match first & 9 {
        0 => &b" [H-mirror]"[..],
        1 => b" [V-mirror]",
        _ => b" [4-Scr]",
    });
    let signs = [
        (first & 2 != 0, " [SRAM]"),
        (first & 4 != 0, " [Trainer]"),
        (second & 3 == 2, " [PC10]"),
        (second & 3 == 1, " [VS]"),
        (new && rest.get(8).is_some_and(|b| b & 3 == 0), " [NTSC]"),
        (new && rest.get(8).is_some_and(|b| b & 3 == 1), " [PAL]"),
    ];
    for (_, sign) in signs.iter().filter(|(is, _)| *is) {
        out.extend(sign.bytes());
    }
    Some(Match::new(out, "application/x-nes-rom"))
}

/// gbdev.io, "Pan Docs", "The Cartridge Header". The checksum at 14D covers 134 to 14C, and
/// stands here for the picture before them.
fn game_boy(head: &[u8]) -> Option<Match> {
    let header = head.get(0x134..0x150)?;
    let sum = header[..0x19]
        .iter()
        .fold(0u8, |sum, &b| sum.wrapping_sub(b).wrapping_sub(1));
    if sum != header[0x19] || head.get(0x104..0x108)? != [0xce, 0xed, 0x66, 0x66] {
        return None;
    }
    let color = header[0x0f];
    let title = string(header, if color & 0x80 != 0 { 15 } else { 16 });
    let (name, mime) = match color & 0x80 {
        0 => ("Game Boy", "application/x-gameboy-rom"),
        _ => ("Game Boy Color", "application/x-gameboy-color-rom"),
    };
    let mut out = format!("{name} ROM image: \"").into_bytes();
    out.extend(title);
    say!(out, "\" (Rev.{:02})", header[0x18]);
    if header[0x12] == 3 {
        out.extend(b" [SGB]");
    }
    out.extend(match color & 0xc0 {
        0x80 => &b" [CGB]"[..],
        0xc0 => b" [CGB ONLY]",
        _ => b"",
    });
    let kind = match header[0x13] {
        0 => "ROM ONLY",
        1 => "MBC1",
        2 => "MBC1+RAM",
        3 => "MBC1+RAM+BATT",
        5 => "MBC2",
        6 => "MBC2+BATT",
        8 => "ROM+RAM",
        9 => "ROM+RAM+BATT",
        0x0b => "MMM01",
        0x0c => "MMM01+SRAM",
        0x0d => "MMM01+SRAM+BATT",
        0x0f => "MBC3+TIMER+BATT",
        0x10 => "MBC3+TIMER+RAM+BATT",
        0x11 => "MBC3",
        0x12 => "MBC3+RAM",
        0x13 => "MBC3+RAM+BATT",
        0x19 => "MBC5",
        0x1a => "MBC5+RAM",
        0x1b => "MBC5+RAM+BATT",
        0x1c => "MBC5+RUMBLE",
        0x1d => "MBC5+RUMBLE+SRAM",
        0x1e => "MBC5+RUMBLE+SRAM+BATT",
        0xfc => "Pocket Camera",
        0xfd => "Bandai TAMA5",
        0xfe => "Hudson HuC-3",
        0xff => "Hudson HuC-1",
        _ => "",
    };
    if !kind.is_empty() {
        say!(out, " [{kind}]");
    }
    // 32 KiB, doubled as often as this says.
    if let Some(bits) = 256u32
        .checked_shl(header[0x14].into())
        .filter(|_| header[0x14] < 9)
    {
        match bits {
            ..1024 => say!(out, ", ROM: {bits}Kbit"),
            _ => say!(out, ", ROM: {}Mbit", bits / 1024),
        }
    }
    let ram = match header[0x15] {
        2 => ", RAM: 64Kbit",
        3 => ", RAM: 256Kbit",
        4 => ", RAM: 1Mbit",
        5 => ", RAM: 512Kbit",
        _ => "",
    };
    out.extend(ram.bytes());
    Some(Match::new(out, mime))
}

/// Plutiedev, "ROM header reference": 16 bytes of the system, 16 of the copyright, two names
/// of 48, and the serial number.
fn mega_drive(head: &[u8]) -> Option<Match> {
    let header = head.get(0x100..0x18e)?;
    let (system, mime) = match header {
        [b'S', b'E', b'G', b'A', b' ', rest @ ..] => match rest {
            [b'M' | b'G' | b'E' | b'S', ..] => {
                ("Mega Drive / Genesis", "application/x-genesis-rom")
            }
            [b'3', b'2', b'X', ..] => ("32X", "application/x-genesis-32x-rom"),
            [b'P', b'I', b'C', b'O', ..] => ("Pico", "application/x-sega-pico-rom"),
            _ => return None,
        },
        _ => return None,
    };
    // The vectors of the processor come before it, so this is no text about the system.
    if crate::readable(head) {
        return None;
    }
    let (here, abroad) = (&header[0x20..0x50], &header[0x50..0x80]);
    let name = if here.trim_ascii().is_empty() {
        abroad
    } else {
        here
    };
    let mut out = format!("Sega {system} ROM image: \"").into_bytes();
    out.extend(name[..16].iter());
    out.extend(b"\" (");
    out.extend(string(&header[0x80..], 14));
    out.extend(b", ");
    out.extend(header[0x10..0x20].trim_ascii_end());
    out.push(b')');
    Some(Match::new(out, mime))
}

/// The Doom Wiki, "WAD"; the wiki, "Quake PAK"; the Valve Developer Community, "VPK".
fn game(head: &[u8]) -> Option<Match> {
    let count = le32(head, 4)?;
    if let Some(words) = match &head[..4] {
        b"IWAD" => Some("doom main IWAD"),
        b"PWAD" => Some("doom patch PWAD"),
        _ => None,
    } {
        let at = le32(head, 8)?;
        let is_table = at >= 12 && (count > 0 || at == 12) && count < 1 << 24;
        let words = format!("{words} data containing {count} lumps");
        return is_table.then(|| Match::new(words, ""));
    }
    if let Some(rest) = head.strip_prefix(b"PACK") {
        let (at, size) = (le32(rest, 0)?, le32(rest, 4)?);
        if size == 0 || size % 64 != 0 || at < 12 || crate::readable(head) {
            return None;
        }
        let words = format!(
            "Quake I or II world or extension, {} files, offset {at:#x}",
            size / 64
        );
        return Some(Match::new(words, "application/x-dzip").extensions("pak"));
    }
    let rest = head.strip_prefix(&0x55aa_1234u32.to_le_bytes())?;
    let version = le32(rest, 0).filter(|n| (1..=2).contains(n))?;
    let mut out = format!("Valve Pak file, version {version}").into_bytes();
    say!(out, ", tree size {}", le32(rest, 4)?);
    if version == 2 {
        let of = |at| le32(rest, at).unwrap_or(0);
        say!(
            out,
            ", file data size {}, archive MD5 size {}",
            of(8),
            of(12)
        );
        say!(
            out,
            ", other MD5 size {}, signature size {}",
            of(16),
            of(20)
        );
    }
    Some(Match::new(out, "").extensions("vpk"))
}

/// The list, and the wiki's "Lotus 1-2-3": a first record of type 0 with the version, after
/// which another one gives the range of the cells.
fn sheet(head: &[u8]) -> Option<Match> {
    const MIME: &str = "application/vnd.lotus-1-2-3";
    let (name, extensions) = match (head.get(..4)?, le16(head, 4)?) {
        ([0, 0, 2, 0], 0x404) => ("Lotus 1-2-3 WorKSheet, version 1", "wks"),
        ([0, 0, 2, 0], 0x405) => ("Lotus Symphony WoRksheet, version 1.0", "wrk/wr1"),
        ([0, 0, 2, 0], 0x406) => ("Lotus 1-2-3/Symphony worksheet, version 2", "wk1/wr1"),
        ([0, 0, 0x1a, 0], 0x1000) => ("Lotus 1-2-3 worksheet, version 3", "wk3"),
        ([0, 0, 0x1a, 0], 0x1002) => ("Lotus 1-2-3 worksheet, version 4", "wk4"),
        ([0, 0, 0x1a, 0], 0x1003) => ("Lotus 1-2-3 worksheet, version 97", "123"),
        ([0, 0, 0x1a, 0], 0x1005) => ("Lotus 1-2-3 worksheet, version 9.8 Millennium", "123"),
        _ => return None,
    };
    let mut out = name.as_bytes().to_vec();
    if le32(head, 6) == Some(0x0008_0006) {
        let cell = |at| le16(head, at).unwrap_or(0);
        let (column, row) = (cell(14), cell(16));
        match (cell(10), cell(12)) {
            (0, 0) => say!(out, ", cell range{column},{row}"),
            (from, line) => say!(out, ", cell range{from},{line} - {column},{row}"),
        }
    }
    let found = Match::new(out, MIME).extensions(extensions);
    Some(found.apple("????L123"))
}

/// The list, "AppleWorks 5" and "6", and the wiki's "ClarisWorks" for the letters BOBO. The
/// height and the width of a page are at 1E.
fn works(head: &[u8]) -> Option<Match> {
    let version = *head.first()?;
    if head.get(4..8)? != b"BOBO" || !(1..=6).contains(&version) {
        return None;
    }
    let program = if version == 6 {
        "AppleWorks"
    } else {
        "AppleWorks/ClarisWorks"
    };
    let (height, width) = (be16(head, 30)?, be16(head, 32)?);
    let words = format!("{program} CWK Document, version {version}, {height}x{width}");
    Some(Match::new(words, "").extensions("cwk"))
}

/// The DiscFerret wiki, "Apple DiskCopy 4.2".
fn floppy(head: &[u8], size: Option<u64>) -> Option<Match> {
    let header = head.get(..84)?;
    let (data, tags) = (be32(header, 0x40)?, be32(header, 0x44)?);
    let kind = match (header[0x50], data) {
        (0, 409_600) => "GCR CLV ssdd (400k)",
        (1, 819_200) => "GCR CLV dsdd (800k)",
        (2, 737_280) => "MFM CAV dsdd (720k)",
        (3, 1_474_560) => "MFM CAV dshd (1440k)",
        _ => return None,
    };
    let whole = 84 + u64::from(data) + u64::from(tags);
    if header[0x52..] != [1, 0] || header[0] > 63 || size.is_some_and(|size| size < whole) {
        return None;
    }
    let mut out = b"Apple DiskCopy 4.2 image ".to_vec();
    out.extend(string(&header[1..64], header[0].into()));
    say!(out, ", {data} bytes");
    if tags > 0 {
        say!(out, ", {tags:#x} tag size");
    }
    say!(out, ", {kind}, {} format", hex(header[0x51]));
    let found = Match::new(out, "application/x-dc42-floppy-image");
    Some(found.extensions("image/dc42/img").apple("dCpydImg"))
}

/// The names that programs of the Mac have for four letters.
fn letters(code: &[u8], names: &[(&[u8; 4], &str)]) -> Vec<u8> {
    match names.iter().find(|(known, _)| code == *known) {
        Some((_, name)) => name.as_bytes().to_vec(),
        None => [b"'", string(code, 4), b"'"].concat(),
    }
}
const CREATORS: &[(&[u8; 4], &str)] = &[
    (b"8BIM", "Adobe Photoshop"),
    (b"BOBO", "Apple Works"),
    (b"CPCT", "Compact Pro"),
    (b"MACS", "Macintosh operating system"),
    (b"MPNT", "MacPaint"),
    (b"MSWD", "Microsoft Word"),
    (b"R*ch", "BBEdit"),
    (b"RSED", "Resource Editor"),
    (b"SIT!", "StuffIt"),
    (b"WILD", "HyperCard"),
    (b"XCEL", "Microsoft Excel"),
    (b"ttxt", "SimpleText"),
];
const TYPES: &[(&[u8; 4], &str)] = &[
    (b"APPL", "application"),
    (b"EPSF", "Encapsulated PostScript"),
    (b"FNDR", "Macintosh Finder"),
    (b"GIFf", "GIF image"),
    (b"INIT", "system extension"),
    (b"JPEG", "JPEG image"),
    (b"PACT", "Compact Pro archive"),
    (b"PDF ", "Portable Document Format"),
    (b"PICT", "picture"),
    (b"PNTG", "MacPaint picture"),
    (b"SITD", "StuffIt Deluxe"),
    (b"STAK", "HyperCard stack"),
    (b"TEXT", "ASCII"),
    (b"WDBN", "Microsoft Word word processor"),
    (b"ZSYS", "Pre-System 7 system file"),
    (b"cdev", "control panel"),
    (b"rsrc", "resource"),
];

/// "MacBinary II Standard", the header and "how to determine if a header is valid". The third
/// version has its name at 102.
fn binary(head: &[u8], size: Option<u64>) -> Option<Match> {
    let header = head.get(..128)?;
    let length = usize::from(header[1]);
    let (data, resources) = (be32(header, 83)?, be32(header, 87)?);
    if header[0] != 0 || header[74] != 0 || !(1..64).contains(&length) {
        return None;
    }
    if data > 0x7f_ffff || resources > 0x7f_ffff || header[2..2 + length].contains(&0) {
        return None;
    }
    let sum = header[..124].iter().fold(0u16, |mut sum, &b| {
        sum ^= u16::from(b) << 8;
        (0..8).for_each(|_| sum = sum << 1 ^ if sum & 0x8000 != 0 { 0x1021 } else { 0 });
        sum
    });
    let is_second = sum == be16(header, 124)? && header[122] >= 129;
    // The first version has no checksum, so all that it leaves blank has to be so.
    let is_first = header[101..126].iter().all(|&b| b == 0) && header[82] == 0;
    let up = |n: u32| u64::from(n).next_multiple_of(128);
    let whole = 128 + u64::from(data);
    if !is_second && (!is_first || data == 0 && resources == 0 || size.is_some_and(|n| n < whole)) {
        return None;
    }
    let version = match is_second {
        false => "",
        true if &header[102..106] == b"mBIN" => " III",
        true => " II",
    };
    let mut out = format!("MacBinary{version}").into_bytes();
    let flags = [
        (1, "inited"),
        (2, "changed"),
        (4, "busy"),
        (8, "bozo"),
        (16, "system"),
        (32, "bundle"),
        (64, "invisible"),
        (128, "locked"),
    ];
    for (_, name) in flags.iter().filter(|(bit, _)| header[73] & bit != 0) {
        say!(out, ", {name}");
    }
    if header[81] != 0 {
        say!(out, ", protected {:#x}", header[81]);
    }
    let comment = be16(header, 99)?;
    if comment != 0 {
        say!(out, ", comment length {comment}");
    }
    // Seconds since the start of 1904.
    let date = |at| Some(crate::date(be32(header, at)?.checked_sub(2_082_844_800)?));
    if let Some(created) = date(91) {
        say!(out, ", {created}");
    }
    if let Some(changed) = date(95) {
        say!(out, ", modified {changed}");
    }
    if header[69..73] != [0; 4] {
        out.extend(b", creator ");
        out.extend(letters(&header[69..73], CREATORS));
    }
    if header[65..69] != [0; 4] {
        out.extend(b", type ");
        out.extend(letters(&header[65..69], TYPES));
    }
    if data > 0 {
        say!(out, ", {data} bytes");
    }
    out.extend([b" \"", &header[2..2 + length], b"\""].concat());
    if resources > 0 {
        let at = 128 + up(be16(header, 120)?.into()) + up(data);
        let gap = if data > 0 { " " } else { "" };
        say!(out, "{gap}, at {at:#x} {resources} bytes resource");
    }
    Some(Match::new(out, ""))
}

/// The KSFL wiki, "Macintosh Resource File Format": where the data and the map are, and how
/// long. The map has the list of types, whose first one is here. A file with a font first is
/// what Mac OS X calls a datafork font.
fn resources(input: &Input) -> Option<Match> {
    let at = |at| be32(input.head, at);
    let (data, map, size, length) = (at(0)?, at(4)?, at(8)?, at(12)?);
    if !(16..=0x1_0000).contains(&data) || map != data.checked_add(size)? || length < 30 {
        return None;
    }
    let table = input.slice(map.into(), 40)?;
    let (attributes, list, names) = (be16(&table, 22)?, be16(&table, 24)?, be16(&table, 26)?);
    let list = usize::from(list);
    if !(28..=length as usize).contains(&list) || usize::from(names) > length as usize {
        return None;
    }
    let first = input.slice(u64::from(map) + list as u64, 10)?;
    let count = u32::from(be16(&first, 0)?.wrapping_add(1));
    if count == 0 || !(2..6).all(|at| (0x20..0x7f).contains(&first[at])) {
        return None;
    }
    let kind = &first[2..6];
    let is_font = matches!(kind, b"FOND" | b"NFNT" | b"FONT" | b"sfnt" | b"vers");
    let mut out = match (is_font, kind) {
        (true, b"sfnt") => b"Mac OSX datafork font, TrueType".to_vec(),
        (true, _) => [b"Mac OSX datafork font, '", kind, b"'"].concat(),
        _ => b"Apple HFS/HFS+ resource fork".to_vec(),
    };
    if data != 0x100 {
        say!(out, ", data offset {data:#x}");
    }
    say!(
        out,
        ", map offset {map:#x}, map length {length:#x}, data length {}",
        hex(size)
    );
    if attributes != 0 {
        say!(out, ", attributes {attributes:#x}");
    }
    say!(out, ", list offset {list:#x}, name offset {names:#x}");
    let types = if count == 1 { "type" } else { "types" };
    say!(out, ", {count} {types}, {:#x} '", be32(&first, 2)?);
    out.extend(kind);
    let (more, place) = (u32::from(be16(&first, 6)?) + 1, be16(&first, 8)?);
    say!(out, "' * {more} resource offset {place:#x}");
    let (mime, extensions) = match is_font {
        true => ("application/x-dfont", "dfont"),
        false => ("application/x-apple-rsr", "rsrc/rsr"),
    };
    Some(Match::new(out, mime).extensions(extensions))
}

/// The wiki, "DEGAS image": the resolution, sixteen colors of nine bits, or of twelve on a
/// later Atari, and 32,000 bytes. A packed one has any length.
fn screen(head: &[u8], size: Option<u64>) -> Option<Match> {
    let kind = be16(head, 0)?;
    let colors: Vec<u16> = (0..16).map_while(|i| be16(head, 2 + 2 * i)).collect();
    let is_whole = matches!(size.unwrap_or(head.len() as u64), 32_034 | 32_066);
    let is_packed = kind & 0x8000 != 0;
    let is_blank = colors.iter().all(|&color| color == 0);
    if colors.len() < 16 || is_blank || colors.iter().any(|color| color & 0xf000 != 0) {
        return None;
    }
    // Nothing else tells a packed one, so its picture is unpacked.
    if !is_whole && !(is_packed && unpacks(head.get(34..)?, kind & 0x7fff)) {
        return None;
    }
    let (shape, extension) = match (kind & 0x7fff, is_packed) {
        (0, false) => ("320 x 200 x 16", "pi1"),
        (1, false) => ("640 x 200 x 4", "pi2"),
        (2, false) => ("640 x 400 x 2", "pi3"),
        (0, true) => ("320 x 200 x 16", "pc1"),
        (1, true) => ("640 x 200 x 4", "pc2"),
        (2, true) => ("640 x 400 x 2", "pc3"),
        _ => return None,
    };
    let word = if is_packed {
        "compressed bitmap"
    } else {
        "bitmap"
    };
    let mut out = format!("Atari DEGAS Elite {word} {shape}, color palette").into_bytes();
    colors[..5]
        .iter()
        .for_each(|color| say!(out, " {color:04x}"));
    out.extend(b" ...");
    Some(Match::new(out, "image/x-atari-degas").extensions(extension))
}
/// Runs as in PackBits, each of which ends with its line: 40 bytes, or 80, for each plane.
fn unpacks(mut data: &[u8], kind: u16) -> bool {
    let line = if kind == 0 { 40 } else { 80 };
    let mut filled = 0;
    while filled < 32_000 {
        let Some((&code, rest)) = data.split_first() else {
            return false;
        };
        let (taken, count) = match code {
            0..=127 => (usize::from(code) + 1, usize::from(code) + 1),
            128 => (0, 0),
            _ => (1, 257 - usize::from(code)),
        };
        if filled % line + count > line || rest.len() < taken {
            return false;
        }
        filled += count;
        data = &rest[taken..];
    }
    true
}

/// Erik Bachmann, "Xbase Data file (*.dbf)": the version, the date, the number of records,
/// the lengths of the header and of a record, and the fields, after which is 0D.
fn table(head: &[u8]) -> Option<Match> {
    let name = match *head.first()? {
        2 => "FoxBase",
        3 => "FoxBase+/dBase III",
        4 => "dBase IV",
        5 => "dBase V",
        0x30 => "Visual FoxPro",
        0x31 => "Visual FoxPro, autoincrement",
        0x43 => "dBase IV, with SQL table",
        0x7b => "dBase IV, with memo",
        0x83 => "FoxBase+/dBase III, with memo .DBT",
        0x8b => "dBase IV, with memo .DBT",
        0x8e => "dBase IV, with SQL table",
        0xf5 => "FoxPro with memo",
        _ => return None,
    };
    let &[_, year, month, day, ..] = head else {
        return None;
    };
    let (records, start, length) = (le32(head, 4)?, le16(head, 8)?, le16(head, 10)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || length < 2 || start < 65 {
        return None;
    }
    // The fields make up a record, whose first byte says whether it is deleted.
    let mut width = 1;
    let mut fields = head.get(32..usize::from(start))?.chunks(32);
    loop {
        let field = fields.next()?;
        match field.first()? {
            0x0d => break,
            _ if field.len() < 32 || !field[11].is_ascii_alphabetic() && field[11] != b'@' => {
                return None;
            }
            _ => {
                width += u32::from(field[16])
                    + if field[11] == b'C' {
                        u32::from(field[17]) << 8
                    } else {
                        0
                    }
            }
        }
    }
    if width != u32::from(length) {
        return None;
    }
    let mut out = format!("{name} DBF").into_bytes();
    match records {
        0 => out.extend(b", no records"),
        1 => say!(out, ", 1 record * {length}"),
        _ => say!(out, ", {records} records * {length}"),
    }
    say!(out, ", update-date {year}-{month}-{day}");
    let first = head.get(usize::from(start)..).filter(|_| records > 0);
    if let Some(first) = first.and_then(|rest| rest.get(..length.into())) {
        say!(out, ", at offset {start} 1st record \"");
        out.extend(string(first, first.len()).trim_ascii());
        out.push(b'"');
    }
    Some(Match::new(out, "application/x-dbf").extensions("dbf"))
}

/// Bob Supnik, "SIMH Magtape Representation and Handling": records with their length before
/// and after them, and marks. The end of the file ends the tape too, inside a record as well,
/// and so does the end of the head.
pub fn reel(head: &[u8]) -> Option<Match> {
    let (mut at, mut records) = (0, 0);
    while records < 64 {
        let Some(first) = le32(head, at) else { break };
        at += 4;
        // The end of the medium, and a gap.
        if first == 0xffff_ffff {
            break;
        }
        let length = first & 0x0fff_ffff;
        if first == 0 || first == 0xffff_fffe {
            continue;
        }
        if !matches!(first >> 28, 0 | 8 | 14) || length == 0 {
            return None;
        }
        at += length.next_multiple_of(2) as usize;
        match le32(head, at) {
            Some(last) if last != first => return None,
            None => break,
            _ => (),
        }
        at += 4;
        records += 1;
    }
    (records > 0).then(|| Match::new("SIMH tape data", "application/SIMH-tape-data"))
}

/// RFC 804, which is CCITT's Recommendation T.4: the end of a line is eleven zeros or more and
/// a one. A page starts with it and with a blank line, which is a run of 1728 and one of 0.
pub fn fax(head: &[u8]) -> Option<Match> {
    let bits: u64 = head.first_chunk().map(|start| u64::from_be_bytes(*start))?;
    let of = |bits: u64| {
        let zeros = bits.leading_zeros();
        if !(11..=16).contains(&zeros) {
            return false;
        }
        // The two runs are 010011011 and 00110101.
        let line = bits << zeros << 1 >> 47;
        let next = bits << zeros << 18;
        line == 0b0_1001_1011_0011_0101 && next.leading_zeros() >= 11
    };
    // The bits of a byte come in either order.
    let turned = bits.swap_bytes().reverse_bits();
    let found = of(bits) || of(turned);
    found.then(|| Match::new("raw G3 (Group 3) FAX", "image/g3fax").extensions("g3"))
}
