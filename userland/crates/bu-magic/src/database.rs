//! Databases, tables of numbers, captured traffic, and compiled system data.
use crate::{be16, be32, date, field, hex, le16, le32, say, signed, string, Match, Sign};

const GDBM: &str = "application/x-gdbm";
const NETCDF: &str = "application/x-netcdf";
const SIGNS: &[Sign] = &[
    // "The SQLite Database File Format" of SQLite 2, by its first line, and
    // SQLite's "Database File Format", section 3, "The Rollback Journal".
    (
        0,
        b"** This file contains an SQLite 2.1 database **\0",
        "SQLite 2.x database",
        "application/x-sqlite2",
        "sqlite/sqlite2/db",
    ),
    (
        0,
        b"\xd9\xd5\x05\xf9\x20\xa1\x63\xd7",
        "SQLite Rollback Journal",
        "",
        "",
    ),
    // The GDBM manual, "Database format": the numbers for files with offsets
    // of 32 and 64 bits, and the first one.
    (
        0,
        b"\xcd\x9a\x57\x13",
        "GNU dbm 1.x or ndbm database, little endian, 32-bit",
        GDBM,
        "",
    ),
    (
        0,
        b"\x13\x57\x9a\xcd",
        "GNU dbm 1.x or ndbm database, big endian, 32-bit",
        GDBM,
        "",
    ),
    (
        0,
        b"\xcf\x9a\x57\x13",
        "GNU dbm 1.x or ndbm database, little endian, 64-bit",
        GDBM,
        "",
    ),
    (
        0,
        b"\x13\x57\x9a\xcf",
        "GNU dbm 1.x or ndbm database, big endian, 64-bit",
        GDBM,
        "",
    ),
    (
        0,
        b"\xce\x9a\x57\x13",
        "GNU dbm 1.x or ndbm database, little endian, old",
        GDBM,
        "",
    ),
    (
        0,
        b"\x13\x57\x9a\xce",
        "GNU dbm 1.x or ndbm database, big endian, old",
        GDBM,
        "",
    ),
    // HDF5 File Format Specification 3.0, section II.A, and "HDF Specification
    // and Developer's Guide" 4.2, section 1.2.
    (
        0,
        b"\x89HDF\r\n\x1a\n",
        "Hierarchical Data Format (version 5) data",
        "application/x-hdf5",
        "h5/hdf5/hdf/he5",
    ),
    (
        0,
        b"\x0e\x03\x13\x01",
        "Hierarchical Data Format (version 4) data",
        "application/x-hdf",
        "hdf/hdf4/h4",
    ),
    // "NetCDF Classic Format Specifications".
    (0, b"CDF\x01", "NetCDF Data Format data", NETCDF, "nc"),
    (
        0,
        b"CDF\x02",
        "NetCDF Data Format data (64-bit offset)",
        NETCDF,
        "nc",
    ),
    // Apache Parquet, "File Format", and Apache ORC Specification v1.
    (0, b"PAR1", "Apache Parquet", "", ""),
    (0, b"ORC", "Apache ORC", "", ""),
    // The binary property lists of Apple's CFPropertyList.
    (
        0,
        b"bplist00",
        "Apple binary property list",
        "application/x-bplist",
        "",
    ),
    // RFC 8949 section 3.4.6 has a tag that marks a file, before a map or not.
    (
        0,
        b"\xd9\xd9\xf7",
        "Concise Binary Object Representation (CBOR) container",
        "application/cbor",
        "",
    ),
];

pub fn identify(head: &[u8]) -> Option<Match> {
    sqlite(head)
        .or_else(|| signed(head, SIGNS))
        .or_else(|| berkeley(head))
        .or_else(|| matlab(head))
        .or_else(|| matrix(head))
        .or_else(|| capture(head))
        .or_else(|| numbers(head))
        .or_else(|| messages(head))
        .or_else(|| zone(head))
        .or_else(|| keyring(head))
        .or_else(|| terminal(head))
        .or_else(|| shared(head))
        .or_else(|| mysql(head))
        .or_else(|| table(head))
        .or_else(|| swap(head))
}

/// SQLite's "WAL-mode File Format", section 2.1, "The WAL-Index Header". The
/// numbers have the byte order of the machine.
fn shared(head: &[u8]) -> Option<Match> {
    const VERSION: u32 = 3_007_000;
    let little = le32(head, 0)? == VERSION;
    if !little && be32(head, 0)? != VERSION {
        return None;
    }
    let bytes = head.get(..136)?;
    let word = |at| {
        let value = if little {
            le32(bytes, at)
        } else {
            be32(bytes, at)
        };
        value.unwrap_or(0)
    };
    let wide = |at| {
        let (one, two) = (u64::from(word(at)), u64::from(word(at + 4)));
        if little {
            two << 32 | one
        } else {
            one << 32 | two
        }
    };
    let mut out = b"SQLite Write-Ahead Log shared memory".to_vec();
    if word(4) != 0 {
        say!(out, ", unused {}", word(4));
    }
    say!(out, ", counter {}", word(8));
    let (ready, order) = (bytes[12], bytes[13]);
    if ready != 1 {
        say!(out, ", not initialized {ready}");
    }
    if order != 0 {
        say!(out, ", checksum type {order}");
    }
    // The largest page does not fit, so it has the number 1.
    let page = if little {
        word(12) >> 16
    } else {
        word(12) & 0xffff
    };
    let page = if page == 1 { 65536 } else { page };
    say!(
        out,
        ", page size {page}, {} frames, {} pages",
        word(16),
        word(20)
    );
    say!(out, ", frame checksum {}", hex(word(24)));
    say!(
        out,
        ", salt {}, header checksum {}",
        hex(wide(32)),
        hex(word(40))
    );
    // The header stands here twice.
    if word(48) != VERSION {
        say!(out, ", iversion {}", word(48));
    }
    if word(96) != 0 {
        say!(out, ", {} backfilled ({} attempts)", word(96), word(128));
    }
    for (i, unused) in [Some(0), None, Some(!0), Some(!0), Some(!0)]
        .into_iter()
        .enumerate()
    {
        let mark = word(100 + 4 * i);
        if Some(mark) != unused {
            say!(out, ", read-mark[{i}] {}", hex(mark));
        }
    }
    for (value, name) in [(wide(120), "space"), (word(132).into(), "reserved")] {
        if value != 0 {
            say!(out, ", {name} {}", hex(value));
        }
    }
    let answer = Match::new(out, "application/vnd.sqlite3");
    Some(answer.extensions("sqlite-shm/db-shm/db3-shm/dbx-shm/aup3-shm/srd-shm"))
}

/// Tables, indexes, and logs that MariaDB 11.8 wrote, and its manual, "Binlog
/// Event Header". What older logs and ISAM files are called comes from runs of
/// the reference.
fn mysql(head: &[u8]) -> Option<Match> {
    let mut out = Vec::new();
    if let Some(event) = head.strip_prefix(b"\xfebin") {
        out.extend(b"MySQL replication log,");
        say!(out, " server id {}", le32(event, 5)?);
        // The first event has the version of the log and that of the server. Its
        // header had only 13 bytes before version 3 of the log.
        let (kind, size) = (event[4], le32(event, 9)?);
        let (words, version) = match kind {
            1 if size < 75 => (", MySQL V3.2.3", 15),
            1 => (", MySQL V4.0.2-V4.1", 21),
            15 => (" MySQL V5+", 21),
            _ => return Some(Match::new(out, "")),
        };
        out.extend(words.bytes());
        out.extend(b", server version ");
        out.extend(string(event.get(version..)?, 50));
        return Some(Match::new(out, ""));
    }
    let version = *head.get(3)?;
    let name = match (head.starts_with(b"\xfe\xfe"), head[2]) {
        (true, 5) => "ISAM index",
        (true, 6) => "ISAM compressed data",
        (true, 7) => "MyISAM index",
        (true, 8) => "MyISAM compressed data",
        (true, 9) => "Maria index",
        (true, 10) => "Maria compressed data",
        _ => return None,
    };
    say!(out, "MySQL {name} file Version {version}");
    if head[2] == 7 {
        let (parts, unique, keys) = (be16(head, 14)?, be16(head, 16)?, *head.get(18)?);
        let [records, deleted] = [28, 36].map(|at| field(head, at).map(u64::from_be_bytes));
        say!(
            out,
            ", {parts} key parts, {unique} unique key parts, {keys} keys"
        );
        say!(out, ", {} records, {} deleted records", records?, deleted?);
    }
    Some(Match::new(out, ""))
}

/// The files with which MariaDB 11.8 defines tables.
fn table(head: &[u8]) -> Option<Match> {
    let header = head.strip_prefix(b"\xfe\x01")?;
    let version = *header
        .first()
        .filter(|version| (6..=12).contains(*version))?;
    // The reference's answer for each number of a storage engine.
    const ENGINES: [&str; 28] = [
        "UNKNOWN",
        "DIAM_ISAM",
        "HASH",
        "MISAM",
        "PISAM",
        "RMS_ISAM",
        "HEAP",
        "ISAM",
        "MRG_ISAM",
        "MYISAM",
        "MRG_MYISAM",
        "BERKELEY_DB",
        "INNODB",
        "GEMINI",
        "NDBCLUSTER",
        "EXAMPLE_DB",
        "CSV_DB",
        "FEDERATED_DB",
        "BLACKHOLE_DB",
        "PARTITION_DB",
        "BINLOG",
        "SOLID",
        "PBXT",
        "TABLE_FUNCTION",
        "MEMCACHE",
        "FALCON",
        "MARIA",
        "PERFORMANCE_SCHEMA",
    ];
    let mut out = format!("MySQL table definition file Version {version}").into_bytes();
    if let Some(engine) = ENGINES.get(usize::from(*header.get(1)?)) {
        say!(out, ", type {engine}");
    }
    say!(out, ", MySQL version {}", le32(head, 51)?);
    Some(Match::new(out, ""))
}

/// What Vim writes: text that `:X` encrypts, and from swap files that it wrote, its version, the size of a page,
/// two numbers of the file, its process, and three names.
fn swap(head: &[u8]) -> Option<Match> {
    if let Some(number) = head.strip_prefix(b"VimCrypt~") {
        // Files that Vim wrote with each value of 'cryptmethod'.
        let method = match number.get(..3)? {
            b"01!" => " with zip cryptmethod",
            b"02!" => " with blowfish cryptmethod",
            b"03!" => " with blowfish2 cryptmethod",
            [b'0'..=b'9', b'0'..=b'9', b'!'] => "",
            _ => return None,
        };
        return Some(Match::new(format!("Vim encrypted file data{method}"), ""));
    }
    let version = head.strip_prefix(b"b0VIM ")?.first_chunk::<6>()?;
    let version = string(version, 6);
    // The field has at least one byte left over.
    if version.len() == 6 {
        return None;
    }
    let process = le32(head, 24)?;
    let mut out = b"Vim swap file, version ".to_vec();
    out.extend(version);
    say!(out, ", pid {process}");
    for (at, most, name) in [(28, 40, "user"), (68, 40, "host"), (108, 898, "file")] {
        let value = string(head.get(at..)?, most);
        if !value.is_empty() {
            say!(out, ", {name} ");
            out.extend(value);
        }
    }
    if head.get(1007) == Some(&b'U') {
        out.extend(b", modified");
    }
    Some(Match::new(out, ""))
}

/// SQLite's "Database File Format", sections 1.3, "The Database Header", and
/// 4.1, "WAL File Format".
fn sqlite(head: &[u8]) -> Option<Match> {
    const EXTENSIONS: &str =
        "/sqlite/sqlite3/db/db3/dbe/sdb/help/ide/localstorage/sqlar/xowa/mbtiles";
    if matches!(be32(head, 0)?, 0x377f_0682 | 0x377f_0683) {
        let version = be32(head, 4)?;
        let text = format!("SQLite Write-Ahead Log, version {version}");
        return Some(Match::new(text, "").extensions("sqlite-wal/db-wal"));
    }
    let header = head
        .strip_prefix(b"SQLite format 3\0")
        .and(head.get(..100))?;
    let word = |at| be32(header, at);
    let mut out = b"SQLite 3.x database".to_vec();
    let mut kind = ("application/vnd.sqlite3", EXTENSIONS);
    // Section 1.3.17, "Application ID". The OGC GeoPackage Encoding Standard,
    // clause 1.1.1.1.1, and the MBTiles Specification 1.3 assign theirs, and
    // Fossil and Esri write the others.
    match word(68)? {
        0 => {}
        0x0f05_5111 => {
            out.extend(b" (Fossil repository)");
            kind.1 = "fossil/fsl";
        }
        0x0f05_5112 => {
            out.extend(b" (Fossil checkout)");
            kind.1 = "/fslckout";
        }
        0x4573_7269 => out.extend(b" (Esri Spatially-Enabled Database)"),
        0x4d50_4258 => {
            out.extend(b" (MBTiles tileset)");
            kind.1 = "mbtiles";
        }
        id @ (0x4750_3130 | 0x4750_4b47) => {
            let version = if id == 0x4750_3130 {
                " version 1.0"
            } else {
                ""
            };
            say!(out, " (OGC GeoPackage{version} file)");
            kind = ("application/geopackage+sqlite3", "gpkg");
        }
        id => say!(out, ", application id {id}"),
    }
    let user = word(60)?;
    if user != 0 {
        say!(out, ", user version {} ({})", user as i32, hex(user));
    }
    say!(out, ", last written using SQLite version {}", word(96)?);
    match be16(header, 16)? {
        4096 => {}
        1 => say!(out, ", page size 65536"),
        size => say!(out, ", page size {size}"),
    }
    for (at, usual, words) in [
        (18, 1, "writer version"),
        (19, 1, "read version"),
        (20, 0, "unused bytes"),
    ] {
        if header[at] != usual {
            say!(out, ", {words} {}", header[at]);
        }
    }
    say!(out, ", file counter {}", word(24)?);
    say!(out, ", database pages {}", word(28)?);
    for (at, words) in [(32, "1st free page"), (36, "free pages")] {
        if word(at)? != 0 {
            say!(out, ", {words} {}", word(at)?);
        }
    }
    say!(out, ", cookie {}, schema {}", hex(word(40)?), word(44)?);
    for (at, words) in [(48, "cache page size"), (52, "largest root page")] {
        if word(at)? != 0 {
            say!(out, ", {words} {}", word(at)?);
        }
    }
    match word(56)? {
        1 => out.extend(b", UTF-8"),
        2 => out.extend(b", UTF-16 little endian"),
        3 => out.extend(b", UTF-16 big endian"),
        n => say!(out, ", unknown {} encoding", hex(n)),
    }
    if word(64)? != 0 {
        say!(out, ", vacuum mode {}", word(64)?);
    }
    say!(out, ", version-valid-for {}", word(92)?);
    Some(Match::new(out, kind.0).extensions(kind.1))
}

/// Berkeley DB's "Reference Guide", "Database and log file archival" lists the
/// numbers for magic(5): after 12 bytes, and at the start for 1.85.
fn berkeley(head: &[u8]) -> Option<Match> {
    let kind = |number: u32| match number {
        0x0005_3162 => Some("Btree"),
        0x0006_1561 => Some("Hash"),
        0x0004_2253 => Some("Queue"),
        0x0004_0988 => Some("Log"),
        _ => None,
    };
    let find = |at| {
        let little = le32(head, at).and_then(kind);
        let order = if little.is_some() { "little" } else { "big" };
        let version = if little.is_some() {
            le32(head, at + 4)
        } else {
            be32(head, at + 4)
        };
        Some((little.or(kind(be32(head, at)?))?, order, version?))
    };
    let (release, (name, order, version)) = find(12)
        .map(|found| ("", found))
        .or_else(|| Some((" 1.85", find(0)?)))?;
    // Version 1.86 changed only the hash.
    let release = match (release, name) {
        ("", _) => "",
        (_, "Btree") => " 1.85/1.86",
        (_, "Hash") => " 1.85",
        _ => return None,
    };
    let text = format!("Berkeley DB{release} ({name}, version {version}, {order}-endian)");
    Some(Match::new(text, ""))
}

/// MathWorks, "MAT-File Format", "Level 5 MAT-File Header Format": 116 bytes
/// of text, 8 of a subsystem, the version, and the order of the bytes.
fn matlab(head: &[u8]) -> Option<Match> {
    let words = head.get(..116)?.strip_prefix(b"MATLAB ")?;
    let (order, version) = match head.get(126..128)? {
        b"IM" => ("little", le16(head, 124)?),
        b"MI" => ("big", be16(head, 124)?),
        _ => return None,
    };
    let release = if version >> 8 == 2 { "7.3" } else { "5" };
    let mut out = format!("Matlab v{release} mat-file ({order} endian) version ").into_bytes();
    say!(out, "{}", hex(version));
    let find = |word: &str| {
        let mut parts = words.windows(word.len());
        let at = parts.position(|part| part.eq_ignore_ascii_case(word.as_bytes()))?;
        Some(&words[at + word.len()..])
    };
    let platform = find("Platform: ");
    if let Some(name) = platform {
        out.extend(b", platform ");
        out.extend(name.split(|&b| b == b',').next()?);
    } else {
        // Another program has words of its own there.
        out.extend(b" \"");
        let start = words.iter().position(|&b| b == b' ')?;
        out.extend(string(&words[start + 1..], 116).trim_ascii_end());
        out.push(b'"');
    }
    if let Some(time) = find("Created on: ") {
        out.extend(b", created ");
        out.extend(string(time, 24));
    }
    Some(Match::new(out, "application/x-matlab-data").extensions("mat"))
}

/// The same document, "Level 4 MAT-File Format": five integers, and the name of
/// the first matrix with a NUL at its end. The thousands of the first integer
/// tell the machine that wrote the numbers.
fn matrix(head: &[u8]) -> Option<Match> {
    let read = |word: fn(&[u8], usize) -> Option<u32>| {
        let [kind, rows, columns, imaginary, length] = [0, 4, 8, 12, 16].map(|at| word(head, at));
        let (kind, imaginary, length) = (kind?, imaginary?, length? as usize);
        let name = head.get(20..20 + length.min(256))?.strip_suffix(b"\0")?;
        let known = kind < 5000 && kind / 100 % 10 == 0 && kind / 10 % 10 <= 5 && kind % 10 <= 2;
        let named = name.first()?.is_ascii_alphabetic()
            && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_');
        (known && named && imaginary <= 1).then_some((kind, rows?, columns?, imaginary, name))
    };
    let (order, (kind, rows, columns, imaginary, name)) = match (read(le32), read(be32)) {
        (Some(found), _) if found.0 < 1000 => ("little", found),
        (_, Some(found)) if found.0 >= 1000 => ("big", found),
        _ => return None,
    };
    let mut out = format!("Matlab v4 mat-file ({order} endian) ").into_bytes();
    out.extend(name);
    let class = ["numeric", "text", "sparse"][kind as usize % 10];
    say!(out, ", {class}, rows {rows}, columns {columns}");
    if imaginary == 1 {
        out.extend(b", imaginary (1)");
    }
    Some(Match::new(out, "application/x-matlab-data").extensions("mat"))
}

/// term(5) of ncurses, "Storage format" and "Extended number format": six
/// 16-bit integers, and the names of the terminal with bars between them.
fn terminal(head: &[u8]) -> Option<Match> {
    let (words, mime) = match le16(head, 0)? {
        0o432 => ("Compiled terminfo entry", "application/x-terminfo"),
        0o1036 => ("Compiled 32-bit terminfo entry", "application/x-terminfo2"),
        _ => return None,
    };
    let length = usize::from(le16(head, 2)?);
    let names = head.get(12..12 + length)?.strip_suffix(b"\0")?;
    if !names.iter().all(|b| (b' '..=b'~').contains(b)) {
        return None;
    }
    let name = names.split(|&b| b == b'|').next()?;
    let text = [words.as_bytes(), b" \"", name, b"\""].concat();
    Some(Match::new(text, mime))
}

/// "PCAP Capture File Format" and "PCAP Now Generic (pcapng) Capture File
/// Format", IETF drafts of the OPSAWG, and the "LINKTYPE_ values" of tcpdump.
fn capture(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"\x0a\x0d\x0d\x0a") {
        let version = match head.get(8..12)? {
            b"\x4d\x3c\x2b\x1a" => (le16(head, 12)?, le16(head, 14)?),
            b"\x1a\x2b\x3c\x4d" => (be16(head, 12)?, be16(head, 14)?),
            _ => return None,
        };
        let text = format!("pcapng capture file - version {}.{}", version.0, version.1);
        return Some(Match::new(text, ""));
    }
    let (little, unit) = match (le32(head, 0)?, be32(head, 0)?) {
        (0xa1b2_c3d4, _) => (true, "microsecond"),
        (0xa1b2_3c4d, _) => (true, "nanosecond"),
        (_, 0xa1b2_c3d4) => (false, "microsecond"),
        (_, 0xa1b2_3c4d) => (false, "nanosecond"),
        _ => return None,
    };
    let short = |at| {
        if little {
            le16(head, at)
        } else {
            be16(head, at)
        }
    };
    let word = |at| {
        if little {
            le32(head, at)
        } else {
            be32(head, at)
        }
    };
    let link = match word(20)? & 0xffff {
        0 => "No link-layer encapsulation",
        1 => "Ethernet",
        3 => "AX.25",
        6 => "Token Ring",
        7 => "ARCNET",
        8 => "SLIP",
        9 => "PPP",
        10 => "FDDI",
        50 => "PPP, HDLC",
        51 => "PPPOE",
        101 => "Raw IP",
        104 => "Cisco HDLC",
        105 => "802.11",
        107 => "Frame Relay",
        108 => "OpenBSD loopback",
        113 => "Linux cooked v1",
        117 => "OpenBSD PFLOG",
        127 => "802.11 with radiotap header",
        147..=162 => "User-defined",
        195 => "802.15.4 with FCS",
        220 => "Memory-mapped Linux USB",
        228 => "Raw IPv4",
        229 => "Raw IPv6",
        276 => "Linux cooked v2",
        _ => "",
    };
    let mut out = format!(
        "pcap capture file, {unit} ts ({}-endian) - version {}.{} (",
        if little { "little" } else { "big" },
        short(4)?,
        short(6)?,
    )
    .into_bytes();
    match link {
        "" => say!(out, "linktype#{}", word(20)? & 0xffff),
        _ => out.extend(link.bytes()),
    }
    say!(out, ", capture length {})", word(16)?);
    Some(Match::new(out, "application/vnd.tcpdump.pcap"))
}

/// localedef(1) writes a file for each category of locale(7). The number at the start of
/// one holds the date of its format and that of the category in <locale.h>.
fn locale(number: u32) -> Option<&'static str> {
    Some(match number {
        0x2009_0720 => "CTYPE",
        0x2005_1017 => "COLLATE",
        0x2003_1110 => "MESSAGES",
        0x2003_1111 => "MONETARY",
        0x2003_1112 => "PAPER",
        0x2003_1113 => "ALL",
        0x2003_1114 => "NUMERIC",
        0x2003_1117 => "TIME",
        0x2003_1119 => "IDENTIFICATION",
        0x2003_111c => "ADDRESS",
        0x2003_111d => "NAME",
        0x2003_111e => "MEASUREMENT",
        0x2003_111f => "TELEPHONE",
        _ => return None,
    })
}

/// NumPy, "numpy.lib.format", and the Apache Avro Specification, "Object
/// Container Files".
fn numbers(head: &[u8]) -> Option<Match> {
    if let Some(version) = head.strip_prefix(b"Obj") {
        let version = version.first()?;
        return (*version == 1).then(|| Match::new("Apache Avro version 1", ""));
    }
    let header = head.strip_prefix(b"\x93NUMPY")?;
    let (major, minor) = (header.first()?, header.get(1)?);
    let start = if *major == 1 { 4 } else { 6 };
    let mut out = format!("NumPy data file, version {major}.{minor}, description ").into_bytes();
    out.extend(string(header.get(start..)?, 512));
    Some(Match::new(out, "application/x-numpy-data"))
}

/// The gettext manual, "The Format of GNU MO Files". The first two messages
/// tell what the catalog is for.
fn messages(head: &[u8]) -> Option<Match> {
    if let Some(name) = locale(le32(head, 0)?) {
        return Some(Match::new(format!("glibc locale file LC_{name}"), ""));
    }
    let little = match head.first_chunk()? {
        b"\xde\x12\x04\x95" => true,
        b"\x95\x04\x12\xde" => false,
        _ => return None,
    };
    let word = |at| {
        if little {
            le32(head, at)
        } else {
            be32(head, at)
        }
    };
    let (revision, count) = (word(4)?, word(8)?);
    let mut out = b"GNU message catalog (".to_vec();
    say!(out, "{} endian)", if little { "little" } else { "big" });
    say!(out, ", revision {}.{}", revision >> 16, revision & 0xffff);
    let words = if count == 1 { "message" } else { "messages" };
    say!(out, ", {count} {words}");
    let table = usize::try_from(word(16)?).ok()?;
    for i in 0..count.min(2) as usize {
        let at = table.checked_add(8 * i)?;
        let (Some(length), Some(start)) = (word(at), word(at + 4)) else {
            break;
        };
        let Some(text) = head.get(start as usize..) else {
            break;
        };
        // A message can start with an empty line, which is not shown.
        let text = &text[..text.len().min(length as usize)];
        let text = string(text.strip_prefix(b"\n").unwrap_or(text), 128);
        if i == 0 {
            out.extend(b", ");
            out.extend(text);
        } else {
            out.extend(b" '");
            out.extend(text);
            out.push(b'\'');
        }
    }
    Some(Match::new(out, "application/x-gettext-translation").extensions("gmo/mo"))
}

/// RFC 9636 section 3.1. The first block is for readers of 32-bit times, and
/// the second, which counts, comes after it. A slim file leaves the first one
/// without anything but one type.
fn zone(head: &[u8]) -> Option<Match> {
    let version = *head.strip_prefix(b"TZif")?.first()?;
    let counts = |at: usize| {
        let mut all = [0; 6];
        for (i, count) in all.iter_mut().enumerate() {
            *count = be32(head, at + 20 + 4 * i)?;
        }
        Some(all)
    };
    let first = counts(0)?;
    let [ut, standard, leaps, times, types, letters] = first.map(u64::from);
    let length = times * 5 + types * 6 + letters + leaps * 8 + standard + ut;
    let slim = version != 0 && first[..4] == [0; 4] && first[4..] == [1, 1];
    let second = usize::try_from(44 + length).ok()?;
    let used = match slim {
        true => counts(second)?,
        false => first,
    };
    let mut out = b"timezone data (".to_vec();
    out.extend(if slim { &b"slim)"[..] } else { b"fat)" });
    match version {
        0 => out.extend(b", old version"),
        b'2'..=b'9' => say!(out, ", version {}", version - b'0'),
        _ => return None,
    }
    for (count, words) in used.into_iter().zip([
        "gmt time flag",
        "std time flag",
        "leap second",
        "transition time",
        "local time type",
        "abbreviation char",
    ]) {
        match count {
            0 => say!(out, ", no {words}s"),
            1 => say!(out, ", 1 {words}"),
            n => say!(out, ", {n} {words}s"),
        }
    }
    Some(Match::new(out, ""))
}

/// The key files of GnuPG's keyboxd, "KBX file format", and its trust database,
/// "Layout of the TrustDB", both in its DETAILS and keybox documents.
fn keyring(head: &[u8]) -> Option<Match> {
    let mut out;
    if head.get(8..12)? == b"KBXf" && head[4] == 1 {
        out = format!("GPG keybox database version {}", head[5]).into_bytes();
        say!(out, ", created-at {}", date(be32(head, 16)?));
        say!(out, ", last-maintained {}", date(be32(head, 20)?));
    } else {
        let version = head.strip_prefix(b"\x01gpg")?.first()?;
        out = format!("GPG key trust database version {version}").into_bytes();
    }
    Some(Match::new(out, ""))
}
