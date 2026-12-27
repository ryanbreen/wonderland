//! Fonts.
use crate::{be16, be32, le16, le32, say, string, Match};

pub fn identify(head: &[u8]) -> Option<Match> {
    open(head)
        .or_else(|| web(head))
        .or_else(|| embedded(head))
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
            // The first font, whose tables do not start where it does.
            let font = head.get(be32(head, 12)? as usize..).unwrap_or_default();
            let (kind, mime, extensions, apple) = match font.starts_with(b"OTTO") {
                true => ("OpenType", "font/otf", "ttc/otc", "????OTTO"),
                false => ("TrueType", "font/ttf", "ttc", "????tfil"),
            };
            say!(out, "{kind} font collection data");
            say!(out, ", {}.{}", be16(head, 4)?, be16(head, 6)?);
            say!(out, ", {} fonts", be32(head, 8)?);
            say!(out, ", at 0x{:x}", be32(head, 12)?);
            let known = font.starts_with(b"OTTO") || font.starts_with(b"\0\x01\0\0");
            if let Some(first) = font.get(12..16).filter(|_| known) {
                say!(out, " {kind} Font data, {} tables, 1st \"", be16(font, 4)?);
                out.extend([first, b"\""].concat());
            }
            let answer = Match::new(out, mime).extensions(extensions);
            return Some(answer.apple(apple));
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
    let signed = match first {
        b"DSIG" => ", digitally signed",
        _ => "",
    };
    say!(out, "TrueType Font data{signed}, {count} tables, 1st \"");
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
        _ => {}
    }
    let (language, id) = (be16(table, 10)?, be16(table, 12)?);
    if language != 0 {
        say!(out, ", language 0x{language:x}");
    }
    if id != 0 {
        say!(out, ", type {id} string");
    }
    // The reference shows the string only if it is the first one in the table.
    if be16(table, 16)? != 0 {
        return None;
    }
    let text = table.get(usize::from(be16(table, 4)?)..)?;
    // The column has 11 to 96 places, and a byte that is not ASCII takes four.
    let places = |b: &u8| if b.is_ascii() { 1 } else { 4 };
    // The names of Unicode and of Microsoft are UTF-16BE. The reference shows one byte of each
    // character, also of those that need both.
    let wide = matches!(platform, 0 | 3) || text.first() == Some(&0);
    let text = if !wide {
        let mut left = 96;
        let fits = |b: &&u8| {
            left -= places(b);
            left >= 0
        };
        text.iter().take_while(fits).copied().collect()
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
        let used: i32 = text.iter().map(places).sum();
        out.extend((used..11).map(|_| b' '));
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

/// W3C, "Embedded OpenType (EOT) File Format", section 4: the versions, the mark, and the
/// name of the family, which has its length before it.
fn embedded(head: &[u8]) -> Option<Match> {
    let version = le32(head, 8)?;
    if !matches!(version, 0x0001_0000 | 0x0002_0001 | 0x0002_0002) || le16(head, 34)? != 0x504c {
        return None;
    }
    let mut out = b"Embedded OpenType (EOT)".to_vec();
    let size = usize::from(le16(head, 82)?).min(256);
    let units = head.get(84..84 + size)?.chunks_exact(2);
    let units: Vec<_> = units.map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    if !units.is_empty() {
        say!(out, ", {} family", String::from_utf16_lossy(&units));
    }
    Some(Match::new(out, "application/vnd.ms-fontobject"))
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
    let line = string(name, 128).split(|&b| b == b'\r').next()?;
    out.extend(line.trim_ascii_end());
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
