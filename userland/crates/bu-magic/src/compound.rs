//! Compound files, which hold the older documents of Microsoft Office. [MS-CFB]
//! gives the container, and [MS-OLEPS] the properties of a document.
use crate::{date, hex, le16, le32, le64, say, Input, Match};

const SIGNATURE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
/// [MS-CFB] section 2.1: the numbers of no sector start here.
const SPECIAL: u32 = 0xffff_fffa;
/// The parts of a file that are read are small. These bound a damaged one.
const MOST_DIRECTORY: usize = 1 << 20;
const MOST_STREAM: usize = 1 << 16;

const STORAGE: &str = "application/x-ole-storage";

struct File<'a> {
    input: &'a Input<'a>,
    /// The length of a sector, 512 or 4096.
    sector: usize,
    /// The sectors that hold the table of chains.
    tables: Vec<u32>,
}

/// One entry of the directory: a name, a class, and the place of a stream.
struct Entry {
    name: String,
    stream: bool,
    class: [u8; 16],
    start: u32,
    size: u64,
}

impl File<'_> {
    fn read(&self, sector: u32) -> Option<Vec<u8>> {
        let offset = (u64::from(sector) + 1) * self.sector as u64;
        // The last sector can be short.
        let left = self.input.size.map_or(self.sector as u64, |size| {
            size.saturating_sub(offset).min(self.sector as u64)
        });
        let bytes = self.input.slice(offset, left as usize)?;
        (!bytes.is_empty()).then_some(bytes)
    }

    /// The bytes of a chain of sectors, up to a limit.
    fn chain(&self, mut sector: u32, most: usize) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut table = (u32::MAX, Vec::new());
        let entries = self.sector as u32 / 4;
        while sector < SPECIAL && bytes.len() < most {
            bytes.extend(self.read(sector)?);
            let index = sector / entries;
            if table.0 != index {
                table = (index, self.read(*self.tables.get(index as usize)?)?);
            }
            sector = le32(&table.1, 4 * (sector % entries) as usize)?;
        }
        Some(bytes)
    }
}

/// The sectors of the table: 109 are in the header, and others in a chain.
fn tables(input: &Input, sector: usize) -> Option<Vec<u32>> {
    let mut found: Vec<u32> = (0..109)
        .filter_map(|i| le32(input.head, 76 + 4 * i))
        .take_while(|&n| n < SPECIAL)
        .collect();
    let mut next = le32(input.head, 68)?;
    let mut left = le32(input.head, 72)?.min(1 << 12);
    while next < SPECIAL && left > 0 {
        let offset = (u64::from(next) + 1) * sector as u64;
        let more = input.slice(offset, sector)?;
        let last = sector / 4 - 1;
        found.extend(
            (0..last)
                .filter_map(|i| le32(&more, 4 * i))
                .take_while(|&n| n < SPECIAL),
        );
        next = le32(&more, 4 * last)?;
        left -= 1;
    }
    Some(found)
}

fn entries(bytes: &[u8]) -> Vec<Entry> {
    let entry = |entry: &[u8]| {
        let length = usize::from(le16(entry, 64)?).min(64);
        let name = (0..(length / 2).saturating_sub(1)).filter_map(|i| le16(entry, 2 * i));
        Some(Entry {
            name: char::decode_utf16(name)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
            stream: entry[66] == 2,
            class: *entry[80..].first_chunk()?,
            start: le32(entry, 116)?,
            size: le32(entry, 120)?.into(),
        })
    };
    bytes.chunks_exact(128).filter_map(entry).collect()
}

pub fn identify(input: &Input) -> Option<Match> {
    let head = input.head;
    if !head.starts_with(SIGNATURE) {
        return None;
    }
    let refuse = |why: &str| {
        let text = format!("Composite Document File V2 Document, {why}");
        Some(Match::new(text, STORAGE))
    };
    let shift = le16(head, 30).unwrap_or(0);
    let short = usize::from(le16(head, 32).unwrap_or(0));
    if head.len() < 512 || !matches!(shift, 9 | 12) || !(4..=9).contains(&short) {
        return refuse("Can't read SAT");
    }
    let mut file = File {
        input,
        sector: 1 << shift,
        tables: Vec::new(),
    };
    let Some(tables) = tables(input, file.sector) else {
        return refuse("Can't read SAT");
    };
    let whole = |&table: &u32| {
        file.read(table)
            .is_some_and(|bytes| bytes.len() == file.sector)
    };
    if !tables.iter().all(whole) {
        return refuse("Can't read SAT");
    }
    file.tables = tables;
    let Some(minor) = file.chain(le32(head, 60)?, MOST_DIRECTORY) else {
        return refuse("Can't read SSAT");
    };
    let directory = file.chain(le32(head, 48)?, MOST_DIRECTORY);
    let Some(directory) = directory.filter(|bytes| bytes.len() >= 128) else {
        return refuse("Can't read directory");
    };
    let entries = entries(&directory);
    let root = entries.first()?;
    let find = |name: &str| entries.iter().find(|e| e.stream && e.name == name);
    let stream = |name: &str| {
        let entry = find(name)?;
        let size = (entry.size as usize).min(MOST_STREAM);
        let mut bytes = Vec::new();
        if entry.size >= le32(head, 56)?.into() {
            bytes = file.chain(entry.start, size)?;
        } else {
            // Section 2.4: small streams are in sectors of 64 bytes, all in the
            // stream of the root, and have a table of their own.
            let shorts = file.chain(root.start, 1 << 22)?;
            let mut at = entry.start;
            while at < SPECIAL && bytes.len() < size {
                let start = (at as usize) << short;
                let end = (start + (1 << short)).min(shorts.len());
                // A chain past the end would add nothing, and could go on forever.
                bytes.extend(shorts.get(start..end).filter(|part| !part.is_empty())?);
                at = le32(&minor, 4 * at as usize)?;
            }
        }
        bytes.truncate(size);
        Some(bytes)
    };
    let class = class(&root.class);
    let extensions = match class {
        Some((_, extensions)) => extensions,
        None if find("Workbook").is_some() => "xls",
        None if find("MatOST").is_some() => "wps",
        None if find("FileHeader").is_some() => "hwp",
        None => "",
    };
    let msi = class.is_some_and(|(name, _)| name == "MSI Installer");
    let summary = stream("\u{5}SummaryInformation")
        .or_else(|| stream("\u{5}DocumentSummaryInformation"))
        .and_then(|bytes| properties(&bytes, msi));
    if let Some((text, application)) = summary {
        let mime = if msi {
            "application/x-msi"
        } else {
            by_application(&application)
                .or_else(|| entries.iter().find_map(|e| by_stream(&e.name)))
                .unwrap_or("application/vnd.ms-office")
        };
        return Some(Match::new(text, mime).extensions(extensions));
    }
    let hangul = || {
        stream("FileHeader")?
            .starts_with(b"HWP Document File")
            .then_some(())
    };
    let has = |name: &str| find(name).is_some();
    let (text, mime) = if hangul().is_some() {
        (
            "Hancom HWP (Hangul Word Processor) file, version 5.0",
            "application/x-hwp",
        )
    } else if has("EncryptedPackage") {
        ("CDFV2 Encrypted", "application/encrypted")
    } else if has("Workbook") || has("Book") {
        ("CDFV2 Microsoft Excel", "application/vnd.ms-excel")
    } else if has("WordDocument") {
        ("CDFV2 Microsoft Word", "application/msword")
    } else if has("__properties_version1.0") {
        (
            "CDFV2 Microsoft Outlook Message",
            "application/vnd.ms-outlook",
        )
    } else {
        (
            "Composite Document File V2 Document, Cannot read section info",
            STORAGE,
        )
    };
    Some(Match::new(text, mime).extensions(extensions))
}

/// The container alone: the numbers of [MS-CFB] section 2.2, and what the class
/// of the root says, or the names of the first entries after it.
pub fn container(input: &Input) -> Option<Match> {
    let head = input.head;
    if !head.starts_with(SIGNATURE) {
        return None;
    }
    let mut out = b"OLE 2 Compound Document".to_vec();
    if le16(head, 28)? != 0xfffe {
        out.extend(b", big-endian");
        return Some(Match::new(out, ""));
    }
    let word = |at| le32(head, at);
    let (minor, major, directory) = (le16(head, 24)?, le16(head, 26)?, word(48)?);
    say!(out, ", v{major}.{minor}, SecID {}", hex(directory));
    let tables = word(44)?;
    if tables > 1 {
        say!(out, ", {tables} FAT sectors");
    }
    let (shift, short) = (le16(head, 30)?, le16(head, 32)?);
    if short != 6 {
        say!(out, ", exponent of short stream {short}");
    }
    if word(60)? < SPECIAL {
        say!(out, ", Mini FAT start sector {}", hex(word(60)?));
    }
    match word(64)? {
        0 => out.extend(b", 0 Mini FAT sector"),
        1 => {}
        n => say!(out, ", {n} Mini FAT sectors"),
    }
    if word(68)? < SPECIAL {
        say!(out, ", DIFAT start sector {}", hex(word(68)?));
    }
    if word(72)? != 0 {
        say!(out, ", {} DIFAT sectors", word(72)?);
    }
    if shift == 12 {
        out.extend(b", blocksize 4096");
    }
    let place = (u64::from(directory) + 1) << shift.min(12);
    let bytes = input.slice(place, 4 * 128);
    let entries = bytes.map(|bytes| entries(&bytes)).unwrap_or_default();
    let Some(root) = entries.first().filter(|root| root.name == "Root Entry") else {
        return Some(Match::new(out, ""));
    };
    out.extend(b" : ");
    let empty = root.class == [0; 16];
    if let Some(&(_, words, mime)) = OWNERS
        .iter()
        .find(|(id, ..)| *id == identifier(&root.class))
    {
        out.extend(words.bytes());
        return Some(Match::new(out, mime));
    }
    let next = entries.get(1).map_or("", |entry| &entry.name);
    if empty && next == "Workbook" {
        out.extend(b"Microsoft Excel 97-2003 worksheet 0 clsid");
        return Some(Match::new(out, "application/vnd.ms-excel"));
    }
    if empty && next == "FileHeader" {
        out.extend(b"Hancom HWP (Hangul Word Processor) file, version 5.0");
        return Some(Match::new(out, "application/x-hwp"));
    }
    if empty && next == "MatOST" {
        out.extend(b"Microsoft Works 3.0 document");
        return Some(Match::new(out, "application/vnd.ms-works"));
    }
    out.extend(b"UNKNOWN");
    if !empty {
        out.extend(b", clsid 0x");
        for byte in root.class {
            say!(out, "{byte:02x}");
        }
        say!(out, " {{{}}}", identifier(&root.class));
    }
    out.extend(b" with names ");
    for i in 1..=5 {
        let name = entries.get(i).map_or("", |entry| &entry.name);
        // Twenty places, and an escape such as \005 takes four of them.
        let mut left = 20;
        for c in name.chars() {
            left -= if c.is_control() { 4 } else { 1 };
            if left < 0 {
                break;
            }
            say!(out, "{c}");
        }
        out.push(b' ');
    }
    Some(Match::new(out, STORAGE))
}

/// [MS-DTYP] section 2.3.4.3, the text form of a class.
fn identifier(id: &[u8; 16]) -> String {
    let first = u32::from_le_bytes([id[0], id[1], id[2], id[3]]);
    let (second, third) = (
        u16::from_le_bytes([id[4], id[5]]),
        u16::from_le_bytes([id[6], id[7]]),
    );
    let last: String = id[10..].iter().map(|b| format!("{b:02X}")).collect();
    let fourth = u16::from_be_bytes([id[8], id[9]]);
    format!("{first:08X}-{second:04X}-{third:04X}-{fourth:04X}-{last}")
}

/// The classes that [MS-DOC], [MS-XLS], [MS-PPT], and [MS-OXMSG] have for the
/// root, and those of the documentation of Windows Installer, Visio, Publisher,
/// Project, and Works.
const OWNERS: [(&str, &str, &str); 15] = [
    (
        "00020906-0000-0000-C000-000000000046",
        "Microsoft Word 97-2003 document or template",
        "application/msword",
    ),
    (
        "00020900-0000-0000-C000-000000000046",
        "Microsoft Word 6-95 document or template",
        "application/msword",
    ),
    (
        "00020820-0000-0000-C000-000000000046",
        "Microsoft Excel 97-2003 worksheet or template",
        "application/vnd.ms-excel",
    ),
    (
        "00020810-0000-0000-C000-000000000046",
        "Microsoft Excel 5-95 worksheet, addin or template",
        "application/vnd.ms-excel",
    ),
    (
        "64818D10-4F9B-11CF-86EA-00AA00B929E8",
        "Microsoft PowerPoint 97-2003 presentation or template",
        "application/vnd.ms-powerpoint",
    ),
    (
        "00020D0B-0000-0000-C000-000000000046",
        "Microsoft Outlook 97-2003 item",
        "application/x-ms-msg",
    ),
    (
        "0006F046-0000-0000-C000-000000000046",
        "Microsoft Outlook 97-2003 item template",
        "application/x-ms-oft",
    ),
    (
        "000C1084-0000-0000-C000-000000000046",
        "Microsoft Windows Installer Package or validation module",
        "application/x-msi",
    ),
    (
        "000C1086-0000-0000-C000-000000000046",
        "Microsoft Windows Installer Patch",
        "application/x-ms-msp",
    ),
    (
        "000C1082-0000-0000-C000-000000000046",
        "Microsoft Windows Installer transform script",
        "application/x-ms-mst",
    ),
    (
        "00021A14-0000-0000-C000-000000000046",
        "Microsoft Visio 2003-2010 Document, stencil or template",
        "application/vnd.visio",
    ),
    (
        "00021A13-0000-0000-C000-000000000046",
        "Microsoft Visio 2000-2002 Document, stencil or template",
        "application/vnd.visio",
    ),
    (
        "00021201-0000-0000-00C0-000000000046",
        "Microsoft Publisher 97-2013 (3.0-11.0)",
        "application/vnd.ms-publisher",
    ),
    (
        "74B78F3A-C8C8-11D1-BE11-00C04FB6FAF1",
        "Microsoft Project",
        "application/vnd.ms-project",
    ),
    (
        "28CDDBC2-0AE2-11CE-A29A-00AA004A1A72",
        "Microsoft Works 4 document",
        "application/vnd.ms-works",
    ),
];

/// The class of the root says which program owns the file. The first three fields
/// of a class are little-endian numbers ([MS-DTYP] section 2.3.4.2).
fn class(id: &[u8; 16]) -> Option<(&'static str, &'static str)> {
    const OFFICE: [u8; 12] = *b"\0\0\0\0\xc0\0\0\0\0\0\0\x46";
    let (first, rest) = (le32(id, 0)?, &id[4..]);
    if rest == OFFICE {
        // [MS-DOC], [MS-XLS], [MS-OXMSG] 2.4, and the Windows Installer's files.
        return Some(match first {
            0x0002_0906 => ("", "doc/dot/"),
            0x0002_0900 => ("", "doc/dot"),
            0x0002_0820 => ("", "xls/xlt"),
            0x0002_0810 => ("", "xls/xla/xlt/"),
            0x0002_0d0b => ("", "msg"),
            0x000c_1084 => ("MSI Installer", "msi/cub"),
            0x000c_1086 => ("", "msp"),
            0x000c_1082 => ("", "mst"),
            0x0002_1a13 | 0x0002_1a14 => ("", "vsd/vss/vst"),
            _ => return None,
        });
    }
    Some(match id {
        // {64818D10-4F9B-11CF-86EA-00AA00B929E8}: [MS-PPT] section 2.1.
        b"\x10\x8d\x81\x64\x9b\x4f\xcf\x11\x86\xea\0\xaa\0\xb9\x29\xe8" => ("", "ppt/pps/pot"),
        // {00021201-0000-0000-00C0-000000000046}: Publisher.
        b"\x01\x12\x02\0\0\0\0\0\0\xc0\0\0\0\0\0\x46" => ("", "pub"),
        // {74B78F3A-C8C8-11D1-BE11-00C04FB6FAF1}: Project.
        b"\x3a\x8f\xb7\x74\xc8\xc8\xd1\x11\xbe\x11\0\xc0\x4f\xb6\xfa\xf1" => ("", "mpp"),
        _ => return None,
    })
}

fn by_application(name: &str) -> Option<&'static str> {
    const NAMES: [(&str, &str); 9] = [
        ("word", "application/msword"),
        ("excel", "application/vnd.ms-excel"),
        ("powerpoint", "application/vnd.ms-powerpoint"),
        ("crystal reports", "application/x-rpt"),
        ("advanced installer", "application/vnd.ms-msi"),
        ("installshield", "application/vnd.ms-msi"),
        ("microsoft patch compiler", "application/vnd.ms-msi"),
        ("nant", "application/vnd.ms-msi"),
        ("windows installer", "application/vnd.ms-msi"),
    ];
    let name = name.to_ascii_lowercase();
    let found = NAMES.iter().find(|(word, _)| name.contains(word));
    found.map(|&(_, mime)| mime)
}

fn by_stream(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "worddocument" => "application/msword",
        "workbook" | "book" => "application/vnd.ms-excel",
        "powerpoint document" => "application/vnd.ms-powerpoint",
        "digitalsignature" => "application/vnd.ms-msi",
        _ => return None,
    })
}

/// [MS-OLEPS] section 2.21 (the stream), 2.20 (a set), and 2.15 (a value). The
/// names of the numbers are in section 2.25.1, and in the documentation of the
/// summary information property set. Also gives the name of the program.
fn properties(bytes: &[u8], msi: bool) -> Option<(Vec<u8>, String)> {
    if le16(bytes, 0)? != 0xfffe || le32(bytes, 24)? == 0 {
        return None;
    }
    let mut text = b"Composite Document File V2 Document, Little Endian".to_vec();
    // Section 2.21: the version of the system, and its kind.
    let (version, system) = (le16(bytes, 4)?, le16(bytes, 6)?);
    let (low, high) = (version & 255, version >> 8);
    match system {
        1 => say!(text, ", Os: MacOS, Version {high}.{low}"),
        2 => say!(text, ", Os: Windows, Version {low}.{high}"),
        _ => say!(text, ", Os {system}, Version: {low}.{high}"),
    }
    if msi {
        text.extend(b", MSI Installer");
    }
    let set = bytes.get(le32(bytes, 44)? as usize..)?;
    let count = le32(set, 4)?.min(512) as usize;
    let mut application = String::new();
    // A set that does not have what it promises says nothing.
    set.get(..8 + 8 * count).filter(|_| count > 0)?;
    // Each string has bytes of its own, so all of them fit in the set.
    let mut left = set.len();
    for i in 0..count {
        let (id, offset) = (le32(set, 8 + 8 * i)?, le32(set, 12 + 8 * i)? as usize);
        let kind = le32(set, offset)?;
        // Number 0 names other properties, and is none itself.
        let Some(value) = value(set, kind, offset + 4)?.filter(|_| id != 0) else {
            continue;
        };
        if matches!(kind, 30 | 31) {
            left = left.checked_sub(value.len())?;
        }
        text.extend(b", ");
        const NAMES: [&str; 19] = [
            "Code page",
            "Title",
            "Subject",
            "Author",
            "Keywords",
            "Comments",
            "Template",
            "Last Saved By",
            "Revision Number",
            "Total Editing Time",
            "Last Printed",
            "Create Time/Date",
            "Last Saved Time/Date",
            "Number of Pages",
            "Number of Words",
            "Number of Characters",
            "Thumbnail",
            "Name of Creating Application",
            "Security",
        ];
        match (id as usize).checked_sub(1).and_then(|i| NAMES.get(i)) {
            Some(name) => text.extend(name.bytes()),
            None => say!(text, "{id:#x}"),
        }
        say!(text, ": {value}");
        if id == 18 {
            application = value;
        }
    }
    Some((text, application))
}

/// The outer answer is about the bytes, and the inner about a value to show.
fn value(set: &[u8], kind: u32, at: usize) -> Option<Option<String>> {
    // The seconds from 1601, the start of a FILETIME, to 1970.
    const EPOCH: u64 = 11_644_473_600;
    let printable = |c: &char| matches!(c, ' '..='~');
    Some(match kind {
        2 => Some((le16(set, at)? as i16).to_string()),
        3 => Some((le32(set, at)? as i32).to_string()),
        18 => Some(le16(set, at)?.to_string()),
        19 => Some(le32(set, at)?.to_string()),
        30 | 31 => {
            let count = le32(set, at)? as usize;
            let rest = set.get(at + 4..)?;
            let wide =
                |i: usize| le16(rest, 2 * i).map(|n| char::from_u32(n.into()).unwrap_or(' '));
            let text: String = if kind == 30 {
                let bytes = rest.get(..count)?.iter();
                bytes
                    .map(|&b| char::from(b))
                    .take_while(|&c| c != '\0')
                    .collect()
            } else {
                rest.get(..count.checked_mul(2)?)?;
                (0..count)
                    .map_while(wide)
                    .take_while(|&c| c != '\0')
                    .collect()
            };
            Some(text.chars().filter(printable).collect()).filter(|text: &String| !text.is_empty())
        }
        64 => {
            let seconds = le64(set, at)? / 10_000_000;
            // The editing time is a span, in the form of a date.
            match seconds.checked_sub(EPOCH) {
                Some(time) => Some(date(u32::try_from(time).ok()?)),
                None if seconds == 0 => None,
                None => {
                    let (days, hours) = (seconds / 86400, seconds / 3600 % 24);
                    let (minutes, seconds) = (seconds / 60 % 60, seconds % 60);
                    let mut span = String::new();
                    if days != 0 {
                        span = format!("{days}d+");
                    }
                    if days != 0 || hours != 0 {
                        span += &format!("{hours:02}:");
                    }
                    Some(format!("{span}{minutes:02}:{seconds:02}"))
                }
            }
        }
        _ => None,
    })
}
