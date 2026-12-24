//! Compound files, which hold the older documents of Microsoft Office. [MS-CFB]
//! gives the container, and [MS-OLEPS] the properties of a document.
use crate::{date, le16, le32, le64, say, Input, Match};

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
                bytes.extend(shorts.get(start..end)?);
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
    for i in 0..count {
        let (id, offset) = (le32(set, 8 + 8 * i)?, le32(set, 12 + 8 * i)? as usize);
        let kind = le32(set, offset)?;
        // Number 0 names other properties, and is none itself.
        let Some(value) = value(set, kind, offset + 4)?.filter(|_| id != 0) else {
            continue;
        };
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
