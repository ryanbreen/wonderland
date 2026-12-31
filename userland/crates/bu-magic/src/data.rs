//! What compilers, libraries, and programs for models, measurements, and backups keep in files
//! of their own. "The list" is Wikipedia's "List of file signatures".
use crate::{be32, be64, date, hex, le32, le64, say, signed, string, Input, Match, Sign};

const SIGNS: &[Sign] = &[
    // The list, and Password Safe, "formatV3.txt", section 1.
    (0, b"PWS3", "Password Safe V3 database", "", ""),
    // file-extensions.org, "LWP". As in the reference, one of these follows the name.
    (
        0,
        b"WordPro\0",
        "Lotus WordPro",
        "application/vnd.lotus-wordpro",
        "lwp",
    ),
    (
        0,
        b"WordPro\r\xfb",
        "Lotus WordPro",
        "application/vnd.lotus-wordpro",
        "lwp",
    ),
    // The list: an InDesign document has its kind behind the first 16 bytes.
    (
        0,
        b"\x06\x06\xed\xf5\xd8\x1d\x46\xe5\xbd\x31\xef\xe7\xfe\x74\xb7\x1dDOCUMENT",
        "Adobe InDesign Document",
        "",
        "indd",
    ),
    (
        0,
        b"\x06\x06\xed\xf5\xd8\x1d\x46\xe5\xbd\x31\xef\xe7\xfe\x74\xb7\x1d",
        "Adobe InDesign",
        "",
        "",
    ),
    // Oracle, "Java Object Serialization Specification", section 6.4.2.
    (
        0,
        b"\xac\xed\0\x05",
        "Java serialization data, version 5",
        "",
        "",
    ),
    // The list, "Direct Access Archive" and "ASTM E57 3D file format".
    (0, b"DAA\0\0\0", "PowerISO Direct-Access-Archive", "", "daa"),
    (
        0,
        b"ASTM-E57",
        "ASTM E57 three-dimensional model",
        "model/e57",
        "e57",
    ),
    // What iconvconfig and file -C of Debian 13 write first.
    (
        0,
        b"\x24\x03\x01\x20",
        "gconv module configuration cache data",
        "",
        "",
    ),
    // The list, "SCSU byte order mark", and Unicode Technical Standard 6.
    (
        0,
        b"\x0e\xfe\xff",
        "Unicode text, SCSU (Standard Compression Scheme for Unicode)",
        "",
        "",
    ),
];

pub fn identify(input: &Input) -> Option<Match> {
    let head = input.head;
    signed(head, SIGNS)
        .or_else(|| compiler(head))
        .or_else(|| cache(head))
        .or_else(|| profile(head))
        .or_else(|| journal(head))
        .or_else(|| pool(input))
        .or_else(|| packed(head))
        .or_else(|| store(head))
        .or_else(|| smile(head))
        .or_else(|| model(head))
        .or_else(|| still(head))
        .or_else(|| scan(head))
}

/// What GCC 14 writes for a header that is compiled ahead, and for the coverage of a program:
/// a name in the order of the machine, and a version. The letter counts the tens.
fn compiler(head: &[u8]) -> Option<Match> {
    if let Some(rest) = head.strip_prefix(b"gpch") {
        let (&kind, version) = rest.get(..4)?.split_first()?;
        let language = match kind {
            b'C' => "C",
            b'+' => "C++",
            b'o' => "Objective-C",
            b'O' => "Objective-C++",
            _ => return None,
        };
        let version = std::str::from_utf8(version).ok()?;
        let words = format!("GCC precompiled header (version {version}) for {language}");
        return Some(Match::new(words, "").extensions("gch"));
    }
    let (name, mut version) = (
        head.first_chunk::<4>()?,
        *head.get(4..)?.first_chunk::<4>()?,
    );
    let kind = match name {
        b"oncg" | b"gcno" => "gcno coverage (-ftest-coverage)",
        b"adcg" | b"gcda" => "gcda coverage (-fprofile-arcs)",
        _ => return None,
    };
    if name[0] != b'g' {
        version.reverse();
    }
    let major = match version[0] {
        tens @ b'A'..=b'Z' => {
            10 * u32::from(tens - b'A') + u32::from(version[1]).checked_sub(48)?
        }
        digit => u32::from(digit).checked_sub(48)?,
    };
    let words = format!("GCC {kind}, version {major}.{}", char::from(version[2]));
    Some(Match::new(words, ""))
}

/// The first numbers of the archive that localedef writes, and of the compiled patterns of
/// file -C, both of Debian 13.
fn cache(head: &[u8]) -> Option<Match> {
    if le32(head, 0)? == 0xde02_0109 {
        let words = format!("locale archive {} strings", le32(head, 24)?);
        return Some(Match::new(words, ""));
    }
    let (order, version) = match (le32(head, 0)?, be32(head, 0)?) {
        (0xf11e_041c, _) => ("little", le32(head, 4)?),
        (_, 0xf11e_041c) => ("big", be32(head, 4)?),
        _ => return None,
    };
    let words = format!("magic binary file for file(1) cmd (version {version}) ({order} endian)");
    Some(Match::new(words, "application/x-file").extensions("mgc"))
}

/// The kernel's document "perf.data format".
fn profile(head: &[u8]) -> Option<Match> {
    let words = match head.first_chunk()? {
        b"PERFFILE" => "Linux perf recording, version 1",
        b"PERFILE2" => "Linux perf recording, version 2. little endian",
        b"2ELIFREP" => "Linux perf recording, version 2. big endian",
        _ => return None,
    };
    Some(Match::new(words, ""))
}

/// systemd.io, "Journal File Format", "Header".
fn journal(head: &[u8]) -> Option<Match> {
    let rest = head.strip_prefix(b"LPKSHHRH")?;
    let (compatible, incompatible, state) = (le32(rest, 0)?, le32(rest, 4)?, *rest.get(8)?);
    let (size, entries, first) = (le64(head, 88)?, le64(head, 152)?, le64(head, 184)?);
    let mut out = b"Journal file".to_vec();
    match u32::try_from(first / 1_000_000) {
        Ok(seconds) if first > 0 => say!(out, ", {}", date(seconds)),
        _ => out.extend(b" empty"),
    }
    out.extend(match state {
        0 => &b", offline"[..],
        1 => b", online",
        2 => b", archived",
        _ => b"",
    });
    let flags = [
        (compatible & 1, "sealed"),
        (incompatible & 1, "compressed"),
        (incompatible & 2, "compressed lz4"),
        (incompatible & 4, "keyed hash siphash24"),
        (incompatible & 8, "compressed zstd"),
        (incompatible & 16, "compact"),
    ];
    for (_, name) in flags.iter().filter(|(flag, _)| *flag != 0) {
        say!(out, ", {name}");
    }
    say!(out, ", header size {}", hex(size));
    if entries > 0 {
        say!(out, ", entries {entries:#x}");
    }
    let extensions = match (first, state) {
        (0, _) => "journal~",
        (_, 0) => "journal/journal~",
        _ => "journal",
    };
    Some(Match::new(out, "application/x-linux-journal").extensions(extensions))
}

/// Sun, "ZFS On-Disk Specification", section 1.3.4: the uberblocks start at 128 KiB, and one
/// takes 1 KiB or more. A stream of zfs send starts with a record whose fields zstreamdump
/// names in this order, as in Richard Elling's "Check integrity of ZFS send streams".
fn pool(input: &Input) -> Option<Match> {
    let head = input.head;
    type Get = fn(&[u8], usize) -> Option<u64>;
    let orders: [(&str, Get); 2] = [("little", le64), ("big", be64)];
    for (order, get) in orders {
        if get(head, 8) == Some(0x2_f5ba_cbac) && head.get(..4)? == [0; 4] {
            // The kind of the stream is in the last two bits, and its features are above.
            let version = get(head, 16)?;
            let half = if order == "little" { le32 } else { be32 };
            let kind = half(head, 32)?;
            let mut out = format!("ZFS snapshot ({order}-endian machine)").into_bytes();
            match kind {
                2 => say!(out, ", version {version}, type: ZFS"),
                _ => say!(out, ", version {version}, type: {kind}"),
            }
            out.extend(b", destination GUID:");
            get(head, 40)?
                .to_be_bytes()
                .iter()
                .for_each(|b| say!(out, " {b:02X}"));
            out.extend([b", name: '", string(head.get(56..)?, 256), b"'"].concat());
            return Some(Match::new(out, ""));
        }
        let first = (0..32).find_map(|i| {
            let block = input.slice(0x2_0000 + (i << 10), 24)?;
            (get(&block, 0)? == 0x00ba_b10c).then(|| get(&block, 8))?
        });
        if let Some(version) = first {
            let words = format!("ZFS filesystem or volume ({order} endian), version {version}");
            return Some(Match::new(words, ""));
        }
    }
    None
}

/// The list: a patch of bsdiff, bzip3, and ISO images in the form of UltraISO.
fn packed(head: &[u8]) -> Option<Match> {
    if let Some(rest) = head.strip_prefix(b"BSDIFF40") {
        // Three lengths, and then the parts, which are packed with bzip2.
        rest.get(24..)?.strip_prefix(b"BZh")?;
        let found = Match::new("bsdiff(1) patch file", "application/x-bsdiff");
        return Some(found.extensions("bsdiff"));
    }
    if let Some(rest) = head.strip_prefix(b"BZ3v1") {
        // A block has 65 KiB to 511 MiB.
        let size = le32(rest, 0).filter(|size| (65 << 10..=511 << 20).contains(size))?;
        let words = format!("bzip3 compressed data, blocksize {size}");
        return Some(Match::new(words, "application/x-bzip3").extensions("bz3"));
    }
    let rest = head.strip_prefix(b"IsZ!")?;
    let words = format!(
        "ISO Zipped file, header size {}, version {}, serial {}",
        rest.first()?,
        rest.get(1)?,
        le32(rest, 2)?
    );
    Some(Match::new(words, "").extensions("isz"))
}

/// DuckDB, "Storage Versions and Format", and Hadoop, "SequenceFile", "Header".
fn store(head: &[u8]) -> Option<Match> {
    if head.get(8..12)? == b"DUCK" {
        let words = format!("DuckDB database file, version {}", le64(head, 12)?);
        return Some(Match::new(words, "").extensions("duckdb/db"));
    }
    let version = head
        .strip_prefix(b"SEQ")?
        .first()
        .filter(|n| (1..=8).contains(*n))?;
    let words = format!("Apache Hadoop Sequence file version {version}");
    Some(Match::new(words, ""))
}

/// FasterXML, "Efficient JSON-compatible binary format: Smile", "High-level format".
fn smile(head: &[u8]) -> Option<Match> {
    let &flags = head.strip_prefix(b":)\n")?.first()?;
    // The only version is 0, and a line of text can start with these two characters too.
    if flags > 7 {
        return None;
    }
    let state = |bit| {
        if flags & bit != 0 {
            "enabled"
        } else {
            "disabled"
        }
    };
    let words = format!(
        "Smile binary data version 0: binary {}, shared String values {}, shared field names {}",
        if flags & 4 != 0 { "raw" } else { "encoded" },
        state(2),
        state(1)
    );
    Some(Match::new(words, "").extensions("sml"))
}

/// Khronos, "glTF 2.0 Specification", section 4.4.1, and Blender, "The mystery of the blend".
fn model(head: &[u8]) -> Option<Match> {
    if let Some(rest) = head.strip_prefix(b"glTF") {
        let (version, size) = (le32(rest, 0)?, le32(rest, 4)?);
        let words = format!("glTF binary model, version {version}, length {size} bytes");
        return Some(Match::new(words, "model/gltf-binary").extensions("glb"));
    }
    let rest = head.strip_prefix(b"BLENDER")?;
    let mut out = b"Blender3D".to_vec();
    match *rest.first_chunk::<5>()? {
        [size @ (b'_' | b'-'), order @ (b'v' | b'V'), major, tens, ones] => {
            let bits = if size == b'_' { 32 } else { 64 };
            let order = if order == b'v' { "little" } else { "big" };
            say!(out, ", saved as {bits}-bits {order} endian with version ");
            out.extend([major, b'.', tens, ones]);
        }
        // The release notes of Blender 5.0, "Core", have a new header of the file. It says how
        // long it is, and has four digits of the version, as files of that release show.
        [b'1', b'7', b'-', ..] => {
            let version = rest.get(5..10)?.strip_prefix(b"v")?;
            let number: u32 = std::str::from_utf8(version).ok()?.parse().ok()?;
            say!(out, ", saved as 64-bits little endian with version ");
            say!(out, "{}.{:02}", number / 100, number % 100);
        }
        _ => return None,
    }
    Some(Match::new(out, "application/x-blender").extensions("blend"))
}

/// "FLIF16 Specification", part 1: the channels and the interlacing, the bytes of a channel,
/// and the sizes, each less one.
fn still(head: &[u8]) -> Option<Match> {
    let rest = head.strip_prefix(b"FLIF")?;
    let (&kind, rest) = rest.split_first()?;
    let (&depth, mut rest) = rest.split_first()?;
    let (moves, interlaced) = match kind >> 4 {
        3 => (false, false),
        4 => (false, true),
        5 => (true, false),
        6 => (true, true),
        _ => return None,
    };
    let channels = match kind & 15 {
        1 => "grayscale",
        3 => "RGB",
        4 => "RGBA",
        _ => return None,
    };
    let depth = match depth {
        b'0' => "",
        b'1' => ", 8-bit/color",
        b'2' => ", 16-bit/color",
        _ => return None,
    };
    let mut number = || {
        let end = rest.iter().take(5).position(|b| b & 0x80 == 0)?;
        let (bytes, more) = rest.split_at(end + 1);
        rest = more;
        Some(bytes.iter().fold(0u64, |n, b| n << 7 | u64::from(b & 0x7f)))
    };
    let (width, height) = (number()? + 1, number()? + 1);
    let mut out = b"FLIF".to_vec();
    if moves {
        say!(out, ", animation data, {} frames", number()? + 2);
        say!(out, ", {width}x{height}");
    } else {
        say!(out, " image data, {width}x{height}");
    }
    let lines = if interlaced {
        "interlaced"
    } else {
        "non-interlaced"
    };
    say!(out, "{depth}, {channels}, {lines}");
    Some(Match::new(out, "image/flif").extensions("flif"))
}

/// The Neuroimaging Informatics Technology Initiative, "NIfTI-1 Fields" and "NIfTI-2": the size
/// of the header, the dimensions, the kind of a number, and the size of a voxel.
fn scan(head: &[u8]) -> Option<Match> {
    let (version, whole) = match (head.get(344..348), head.get(4..12)?) {
        (_, b"n+2\0\r\n\x1a\n") => (2, true),
        (_, b"ni2\0\r\n\x1a\n") => (2, false),
        (Some(b"n+1\0"), _) => (1, true),
        (Some(b"ni1\0"), _) => (1, false),
        _ => return None,
    };
    let size = if version == 1 { 348 } else { 540 };
    let big = match (le32(head, 0)?, be32(head, 0)?) {
        (n, _) if n == size => false,
        (_, n) if n == size => true,
        _ => return None,
    };
    let number = |at: usize, length: usize| {
        let bytes = head.get(at..at + length)?;
        let add = |n: u64, b: &u8| n << 8 | u64::from(*b);
        Some(match big {
            true => bytes.iter().fold(0, add),
            false => bytes.iter().rev().fold(0, add),
        })
    };
    let (shape, kind, voxel, step) = match version {
        1 => (40, 70, 76, 2),
        _ => (16, 12, 104, 8),
    };
    let name = match number(kind, 2)? {
        1 => "binary",
        2 => "uint8",
        4 => "int16",
        8 => "int32",
        16 => "float32",
        32 => "complex64",
        64 => "float64",
        128 => "RGB24",
        256 => "int8",
        512 => "uint16",
        768 => "uint32",
        1024 => "int64",
        1280 => "uint64",
        1536 => "float128",
        1792 => "complex128",
        2048 => "complex256",
        2304 => "RGBA32",
        _ => "unknown",
    };
    let count = number(shape, step)?;
    if !(1..=7).contains(&count) {
        return None;
    }
    let of = |at: u64| shape + at as usize * step;
    let sizes: Option<Vec<String>> = (1..=count)
        .map(|i| Some(number(of(i), step)?.to_string()))
        .collect();
    let widths: Option<Vec<String>> = (1..=count)
        .map(|i| {
            let size = if version == 1 { 4 } else { 8 };
            let bits = number(voxel + i as usize * size, size)?;
            Some(match version {
                1 => format!("{:.6}", f32::from_bits(bits as u32)),
                _ => format!("{:.6}", f64::from_bits(bits)),
            })
        })
        .collect();
    let mut out = format!("NIfTI-{version} neuroimaging data").into_bytes();
    if !whole {
        out.extend(b" header");
    }
    let order = if big { "big" } else { "little" };
    say!(
        out,
        ", {order} endian, {name} datatype, {count}-dimensional (size {}",
        sizes?.join("x")
    );
    say!(out, ", voxel size {})", widths?.join(" x "));
    let extension = if whole { "nii" } else { "hdr" };
    Some(Match::new(out, "image/x.nifti").extensions(extension))
}
