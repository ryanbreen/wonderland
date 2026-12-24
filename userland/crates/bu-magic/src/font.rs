//! Fonts.
use crate::{be16, be32, le32, say, string, Match};

pub fn identify(head: &[u8]) -> Option<Match> {
    open(head)
        .or_else(|| web(head))
        .or_else(|| postscript(head))
        .or_else(|| console(head))
}

/// OpenType Specification 1.9, "Organization of an OpenType Font" and "Font
/// Collections", and Apple's "TrueType Reference Manual" for the other tags.
fn open(head: &[u8]) -> Option<Match> {
    let mut out = Vec::new();
    match head.first_chunk()? {
        b"OTTO" => {
            let kind = Match::new("OpenType font data", "application/vnd.ms-opentype");
            return Some(kind);
        }
        b"ttcf" => {
            say!(out, "TrueType font collection data");
            say!(out, ", {}.{}", be16(head, 4)?, be16(head, 6)?);
            say!(out, ", {} fonts", be32(head, 8)?);
            say!(out, ", at 0x{:x}", be32(head, 12)?);
            return Some(Match::new(out, "font/ttf").extensions("ttc"));
        }
        b"\0\x01\0\0" | b"true" | b"typ1" => {}
        _ => return None,
    }
    // Every table has a tag of printing characters.
    let count = usize::from(be16(head, 4)?);
    let tag = |i: usize| head.get(12 + 16 * i..16 + 16 * i);
    let first = tag(0)?;
    if count == 0 || count > 256 || !first.iter().all(|b| matches!(b, 0x20..=0x7e)) {
        return None;
    }
    say!(out, "TrueType Font data, {count} tables, 1st \"");
    out.extend(first.trim_ascii_end());
    out.push(b'"');
    let name = (0..count).find(|&i| tag(i) == Some(b"name"));
    if let Some(names) = name.and_then(|i| {
        let start = be32(head, 20 + 16 * i)? as usize;
        let length = be32(head, 24 + 16 * i)? as usize;
        let rest = head.get(start..)?;
        Some(&rest[..length.min(rest.len())])
    }) {
        naming(&mut out, names);
    }
    Some(Match::new(out, "font/sfnt").extensions("ttf/tte"))
}

/// The same, "name - Naming Table": the first record, and the text that starts
/// with its string.
fn naming(out: &mut Vec<u8>, table: &[u8]) -> Option<()> {
    let count = be16(table, 2)?;
    if count == 0 {
        return None;
    }
    say!(out, ", {count} names");
    let platform = be16(table, 6)?;
    match platform {
        0 => out.extend(b", Unicode"),
        1 => out.extend(b", Macintosh"),
        3 => out.extend(b", Microsoft"),
        _ => return None,
    }
    let (language, id) = (be16(table, 10)?, be16(table, 12)?);
    if language != 0 {
        say!(out, ", language 0x{language:x}");
    }
    if id != 0 {
        say!(out, ", type {id} string");
    }
    let start = usize::from(be16(table, 4)?) + usize::from(be16(table, 16)?);
    let text = table.get(start..)?;
    let text = if platform == 1 {
        text[..text.len().min(96)].to_vec()
    } else {
        let units = text
            .chunks_exact(2)
            .take(96)
            .map(|b| u16::from_be_bytes([b[0], b[1]]));
        String::from_utf16_lossy(&units.collect::<Vec<_>>()).into_bytes()
    };
    let text = string(&text, usize::MAX);
    if !text.is_empty() {
        out.extend(b", ");
        out.extend(text);
    }
    Some(())
}

/// W3C, "WOFF File Format 1.0", section 3, and "WOFF File Format 2.0", section
/// 4.1, whose header has one more size.
fn web(head: &[u8]) -> Option<Match> {
    let (words, mime, extensions, version) = match head.first_chunk()? {
        b"wOFF" => ("", "font/woff", "", 20),
        b"wOF2" => (" (Version 2)", "font/woff2", "woff2", 24),
        _ => return None,
    };
    let mut out = format!("Web Open Font Format{words}, ").into_bytes();
    match be32(head, 4)? {
        0x0001_0000 => out.extend(b"TrueType"),
        0x4f54_544f => out.extend(b"CFF"),
        flavor => say!(out, "flavor {flavor}"),
    }
    let (major, minor) = (be16(head, version)?, be16(head, version + 2)?);
    say!(out, ", length {}, version {major}.{minor}", be32(head, 8)?);
    Some(Match::new(out, mime).extensions(extensions))
}

/// Adobe Type 1 Font Format 1.1, section 2.2, and Adobe Technical Note 5040,
/// "Supporting Downloadable PostScript Language Fonts", section 3.3.
fn postscript(head: &[u8]) -> Option<Match> {
    let (program, words) = match head.strip_prefix(b"\x80\x01") {
        Some(rest) => (rest.get(4..)?, "program data"),
        None => (head, "text"),
    };
    let Some(name) = program.strip_prefix(b"%!PS-AdobeFont-1.") else {
        let first = string(program, 128).trim_ascii_end();
        // The document structuring conventions have a line for a font too.
        return (first == b"%!PS-Adobe-3.0 Resource-Font")
            .then(|| Match::new("PostScript Type 1 font text", ""));
    };
    let name = name.get(3..)?;
    let mut out = format!("PostScript Type 1 font {words} (").into_bytes();
    out.extend(string(name, 128).trim_ascii_end());
    out.push(b')');
    Some(match words {
        "text" => Match::new(out, ""),
        _ => Match::new(out, "font/x-postscript-pfb").extensions("pfb"),
    })
}

/// Andries Brouwer, "PSF: Linux console fonts", for both versions, and "The X11
/// PCF bitmap font file format" of the FontForge documentation.
fn console(head: &[u8]) -> Option<Match> {
    let screen = |version, count, unicode, width: u32, height: u32| {
        let table = if unicode { "Unicode" } else { "no" };
        let text = format!(
            "Linux/i386 PC Screen Font v{version} data, {count} characters, {table} directory, \
             {width}x{height}"
        );
        Some(Match::new(text, ""))
    };
    if let &[0x36, 4, mode @ 0..=7, height, ..] = head {
        let count = if mode & 1 != 0 { 512 } else { 256 };
        return screen(1, count, mode & 6 != 0, 8, height.into());
    }
    let word = |at| le32(head, at);
    if head.starts_with(b"\x72\xb5\x4a\x86") {
        let table = word(12)? & 1 != 0;
        return screen(2, word(16)?, table, word(28)?, word(24)?);
    }
    if head.starts_with(b"\x01fcp") {
        // The format of the first table gives the orders.
        let format = word(12)?;
        let first = |bit| if format & bit != 0 { "MSB" } else { "LSB" };
        let text = format!(
            "X11 Portable Compiled Font data, bit: {}, byte: {} first",
            first(8),
            first(4)
        );
        return Some(Match::new(text, ""));
    }
    None
}
