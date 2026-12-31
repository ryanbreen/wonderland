//! Files that Windows and its programs keep. "The list" is Wikipedia's "List of file
//! signatures", and the libyal project is Joachim Metz's, whose documents describe formats of
//! Windows from its files.
use crate::{date, le16, le32, le64, say, signed, string, Input, Match, Sign};

const SIGNS: &[Sign] = &[
    // The list, "Windows 3.x Program Manager Program Group file".
    (0, b"PMCC", "Windows 3.x .GRP file", "", ""),
    // The list, "Windows customized database", and the tag of the indexes, which come first.
    (
        8,
        b"sdbf\x02x",
        "Windows application compatibility Shim DataBase",
        "application/x-ms-sdb",
        "sdb",
    ),
    // The wiki of Archive Team, "Windows Registry", and libyal, "Windows 9x/Me Registry File".
    (
        0,
        b"CREG\0\0\x01\0",
        "MS Windows 95/98/ME registry file",
        "",
        "",
    ),
    // The wiki of Archive Team, "NTBackup".
    (0, b"TAPE\0\0", "Windows NTbackup archive", "", "bkf"),
];

pub fn identify(input: &Input) -> Option<Match> {
    let head = input.head;
    if head.starts_with(b"ISc(") {
        return cabinet(head);
    }
    signed(head, SIGNS)
        .or_else(|| hive(head))
        .or_else(|| events(head))
        .or_else(|| dump(head))
        .or_else(|| image(head))
        .or_else(|| help(input))
}

/// The wiki of Archive Team, "InstallShield CAB". The numbers of the version are from the
/// files of installers.
fn cabinet(head: &[u8]) -> Option<Match> {
    let version = match le32(head, 4)? >> 12 & 15 {
        major @ 6.. => format!("{major}"),
        _ => "4/5".into(),
    };
    let words = format!("InstallShield Cabinet archive data version {version}");
    Some(Match::new(words, ""))
}

/// libyal, "Windows NT Registry File (REGF) format": a major version of 1.
fn hive(head: &[u8]) -> Option<Match> {
    if !head.starts_with(b"regf") || le32(head, 20)? != 1 {
        return None;
    }
    let words = "MS Windows registry file, NT/2000 or above";
    Some(Match::new(words, ""))
}

/// libyal, "Windows XML Event Log (EVTX) format" and "Windows Event Log (EVT) format".
fn events(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"\x30\0\0\0LfLe") && le32(head, 8)? == 1 {
        let words = "MS Windows 3.x-XP Event Log";
        return Some(Match::new(words, "").extensions("evt"));
    }
    let rest = head.strip_prefix(b"ElfFile\0")?;
    let (minor, major) = (le16(rest, 28)?, le16(rest, 30)?);
    let mut out = match (major, minor) {
        (3, 1) => "MS Windows Vista-8.1 Event Log".to_owned(),
        _ => format!("MS Windows 10-11 Event Log, version  {major}.{minor}"),
    }
    .into_bytes();
    let (chunks, last, next) = (le16(rest, 34)?, le64(rest, 8)?, le64(rest, 16)?);
    say!(
        out,
        ", {chunks} chunks (no. {last} in use), next record no. {next}"
    );
    let flags = le32(rest, 112)?;
    for (_, name) in [(1, "DIRTY"), (2, "FULL")]
        .iter()
        .filter(|(bit, _)| flags & bit != 0)
    {
        say!(out, ", {name}");
    }
    Some(Match::new(out, "application/x-ms-evtx").extensions("evtx"))
}

/// The list for the dumps of a whole system, and libyal, "Minidump (MDMP) format".
fn dump(head: &[u8]) -> Option<Match> {
    if let Some(rest) = head.strip_prefix(b"MDMP") {
        let (streams, time, kind) = (le32(rest, 4)?, le32(rest, 16)?, le64(rest, 20)?);
        let mut out = format!("Mini DuMP crash report, {streams} streams").into_bytes();
        say!(out, ", {}, {} type", date(time), crate::hex(kind));
        return Some(Match::new(out, "application/x-dmp").extensions("dmp/mdmp"));
    }
    let (bits, rest) = match head.first_chunk()? {
        b"PAGEDUMP" => (32, &head[8..]),
        b"PAGEDU64" => (64, &head[8..]),
        _ => return None,
    };
    let (major, minor) = (le32(rest, 0)?, le32(rest, 4)?);
    let words = format!("MS Windows {bits}bit crash dump, version {major}.{minor}");
    Some(Match::new(words, "application/x-ms-dmp").extensions("dmp"))
}

/// The list, "System Deployment Image". The type of the boot code and its place follow the
/// signature, as the reference answers for them.
fn image(head: &[u8]) -> Option<Match> {
    let rest = head.strip_prefix(b"$SDI0001")?;
    let mut out = b"System Deployment Image".to_vec();
    if let Some(at @ 1..) = le64(rest, 8) {
        say!(out, ", BootCodeOffset {at:#x}");
    }
    Some(Match::new(out, "application/x-ms-sdi").extensions("sdi"))
}

/// M. Winterhoff, "Windows Help File Format": the magic number, the place of the directory
/// of the files inside, and the size. The file |SYSTEM has the version, the time, and the title.
fn help(input: &Input) -> Option<Match> {
    let head = input.head;
    if le32(head, 0)? != 0x0003_5f3f {
        return None;
    }
    let (directory, size) = (le32(head, 4)?, le32(head, 12).filter(|&size| size > 0)?);
    let system = system_file(input, directory);
    let minor = system.as_ref().and_then(|system| le16(system, 2));
    let (name, extension) = match minor {
        None => ("help", "hlp"),
        Some(15) => ("3.0 help", "hlp"),
        Some(21) => ("3.1 help", "hlp"),
        Some(27) => ("Multimedia Viewer Book", "mvb"),
        Some(33) => ("95 help", "hlp"),
        Some(_) => ("help of an unknown version", "hlp"),
    };
    let mut out = format!("MS Windows {name}").into_bytes();
    if let Some(system) = system {
        details(&mut out, &system);
    }
    say!(out, ", {size} bytes");
    Some(Match::new(out, "application/x-winhelp").extensions(extension))
}
fn details(out: &mut Vec<u8>, system: &[u8]) -> Option<()> {
    let time = le32(system, 6)?;
    if time != 0 {
        say!(out, ", {}", date(time));
    }
    // Later versions have records with a type and a size, and the title is type 1.
    let mut rest = system.get(12..)?;
    let title = if le16(system, 2)? <= 16 {
        string(rest, 64)
    } else {
        loop {
            let (kind, size) = (le16(rest, 0)?, usize::from(le16(rest, 2)?));
            let data = rest.get(4..4 + size)?;
            if kind == 1 {
                break string(data, 64);
            }
            rest = &rest[4 + size..];
        }
    };
    if !title.is_empty() {
        out.extend([b", title \"", title, b"\""].concat());
    }
    Some(())
}
/// Finds a file in the directory, which is a tree with one page for each step.
fn system_file(input: &Input, directory: u32) -> Option<Vec<u8>> {
    const NAME: &[u8] = b"|SYSTEM";
    let tree = u64::from(directory) + 9;
    let header = input.slice(tree, 38)?;
    if le16(&header, 0)? != 0x293b {
        return None;
    }
    let size = usize::from(le16(&header, 4)?);
    let (mut page, levels) = (le16(&header, 26)?, le16(&header, 32)?);
    if size < 16 || levels == 0 || levels > 8 {
        return None;
    }
    let read = |page: u16| input.slice(tree + 38 + u64::from(page) * size as u64, size);
    for _ in 1..levels {
        let bytes = read(page)?;
        let count = le16(&bytes, 2)?;
        page = le16(&bytes, 4)?;
        let mut rest = &bytes[6..];
        for _ in 0..count {
            let end = rest.iter().position(|&b| b == 0)?;
            if &rest[..end] > NAME {
                break;
            }
            page = le16(rest, end + 1)?;
            rest = rest.get(end + 3..)?;
        }
    }
    let bytes = read(page)?;
    let mut rest = &bytes[8..];
    for _ in 0..le16(&bytes, 2)? {
        let end = rest.iter().position(|&b| b == 0)?;
        let at = le32(rest, end + 1)?;
        if &rest[..end] == NAME {
            // A file starts with the size that it has, the size that it uses, and its flags.
            let used = le32(&input.slice(at.into(), 9)?, 4)?;
            let system = input.slice(u64::from(at) + 9, used.min(1 << 16) as usize)?;
            return (le16(&system, 0)? == 0x036c).then_some(system);
        }
        rest = rest.get(end + 5..)?;
    }
    None
}
