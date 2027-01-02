//! Files that macOS, Windows, and libraries of programs keep for themselves.
use crate::{be16, le16, le32, le64, say, signed, Match, Sign};

const SIGNS: &[Sign] = &[
    // Apple: bom(5) and asctool, osacompile(1), security(1), and the reference of its
    // library Compression, "Apple's LZFSE stream".
    (
        0,
        b"BOMStore",
        "Mac OS X bill of materials (BOM) file",
        "",
        "",
    ),
    (0, b"FasdUAS ", "AppleScript compiled", "", ""),
    (0, b"kych\0", "Mac OS X Keychain File", "", ""),
    (0, b"bvx-", "lzfse encoded, no compression", "", ""),
    (0, b"bvx1", "lzfse compressed, uncompressed tables", "", ""),
    (0, b"bvx2", "lzfse compressed, compressed tables", "", ""),
    (0, b"bvxn", "lzfse encoded, lzvn compressed", "", ""),
    // Microsoft: the type libraries of Automation, and "Portable PDB v1.0: Format
    // Specification" with the metadata root of ECMA-335, section II.24.2.1.
    (0, b"MSFT\x02\0\x01\0", "Type Library (MSFT format)", "", ""),
    // The Qt Linguist manual, "lrelease": the first bytes of a .qm file.
    (
        0,
        b"\x3c\xb8\x64\x18\xca\xef\x9c\x95\xcd\x21\x1c\xbf\x60\xa1\xbd\xdd",
        "Qt Translation file",
        "",
        "",
    ),
];

pub fn identify(head: &[u8]) -> Option<Match> {
    signed(head, SIGNS)
        .or_else(|| stream(head))
        .or_else(|| symbols(head))
        .or_else(|| scene(head))
        .or_else(|| introspection(head))
        .or_else(|| transducer(head))
}

/// What NSArchiver writes: a version, a name with its length, and the number of the
/// system, which is a byte, or 0x81 and two bytes.
fn stream(head: &[u8]) -> Option<Match> {
    let (order, big) = match head.get(1..13)? {
        b"\x0btypedstream" => ("big", true),
        b"\x0bstreamtyped" => ("little", false),
        _ => return None,
    };
    let mut out = format!("NeXT/Apple typedstream data, {order} endian").into_bytes();
    say!(out, ", version {}", head[0]);
    if head.get(13) == Some(&0x81) {
        let system = if big {
            be16(head, 14)?
        } else {
            le16(head, 14)?
        };
        say!(out, ", system {system}");
    }
    Some(Match::new(out, ""))
}

/// Symbols for debuggers: the same specification of Microsoft, and LLVM, "The MSF File
/// Format", "The Superblock".
fn symbols(head: &[u8]) -> Option<Match> {
    if head.starts_with(b"BSJB\x01\0\x01\0") && head.get(16..24) == Some(b"PDB v1.0") {
        let words = "Microsoft Roslyn C# debugging symbols version 1.0";
        return Some(Match::new(words, ""));
    }
    let rest = head.strip_prefix(b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0")?;
    let (page, count) = (le32(rest, 0)?, le32(rest, 8)?);
    let words = format!("MSVC program database ver 7.00, {page}*{count} bytes");
    Some(Match::new(words, "application/x-ms-pdb").extensions("pdb"))
}

/// Pixar, "OpenUSD", the header of a crate file: three bytes of the version.
fn scene(head: &[u8]) -> Option<Match> {
    let &[major, minor, patch] = head.strip_prefix(b"PXR-USDC")?.first_chunk()?;
    let words = format!("USD crate, version {major}.{minor}.{patch}");
    Some(Match::new(words, "").extensions("usd"))
}

/// GObject introspection, the header of a typelib: two bytes of the version, two that are
/// blank, the number of all entries, and the number of its own.
fn introspection(head: &[u8]) -> Option<Match> {
    let rest = head.strip_prefix(b"GOBJ\nMETADATA\r\n\x1a")?;
    let (all, own) = (le16(rest, 4)?, le16(rest, 6)?);
    let words = format!(
        "G-IR binary database, v{}.{}, {all} entries/{own} local",
        rest[0], rest[1]
    );
    Some(Match::new(words, ""))
}

/// OpenFst, "FstHeader": two names with their lengths, the version, the flags, the
/// properties, the first state, and the numbers of states and arcs.
fn transducer(head: &[u8]) -> Option<Match> {
    let rest = head.strip_prefix(b"\xd6\xfd\xb2\x7e")?;
    fn name(rest: &[u8]) -> Option<(&[u8], &[u8])> {
        let size = le32(rest, 0)? as usize;
        rest[4..].split_at_checked(size.min(64))
    }
    let (kind, rest) = name(rest)?;
    let (arcs, rest) = name(rest)?;
    let mut out = b"OpenFst binary FST data, fst type: ".to_vec();
    out.extend([kind, b", arc type: ", arcs].concat());
    say!(out, ", version: {}", le32(rest, 0)?);
    let (states, count) = (le64(rest, 24)?, le64(rest, 32)?);
    say!(out, ", num states: {states}, num arcs: {count}");
    Some(Match::new(out, ""))
}
