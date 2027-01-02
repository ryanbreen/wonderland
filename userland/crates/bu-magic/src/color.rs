//! Color profiles.
use crate::{be16, be32, be64, say, string, Match};

/// ICC.1:2022, sections 7.2 and 7.3: a header of 128 bytes with "acsp" in it, and the
/// table of the tags.
pub fn identify(head: &[u8]) -> Option<Match> {
    if head.get(36..40)? != b"acsp" {
        return None;
    }
    // Signatures are four letters, with blanks at the end.
    let letters = |at: usize| {
        let word = head.get(at..at + 4)?.trim_ascii_end();
        let good = !word.is_empty() && word.iter().all(|b| b.is_ascii_graphic() || *b == b' ');
        good.then_some(word)
    };
    let owner: &[u8] = match head.get(40..44)? {
        b"APPL" => b"ColorSync ",
        b"MSFT" => b"Microsoft ",
        b"SUNW" => b"Sun KCMS ",
        b"SGI " => b"SGI ",
        b"TGNT" => b"Taligent ",
        _ => b"",
    };
    let mut out = [owner, b"color profile "].concat();
    let (major, minor) = (*head.get(8)?, *head.get(9)?);
    say!(out, "{major}.{}", minor >> 4);
    if let Some(method) = letters(4) {
        out.extend([b", type ", method].concat());
    }
    if let (Some(colors), Some(space), Some(class)) = (letters(16), letters(20), letters(12)) {
        out.extend([b", ", colors, b"/", space, b"-", class, b" device"].concat());
    }
    if let Some(model) = letters(52) {
        out.extend([b", /", model, b" model"].concat());
    }
    if let Some(creator) = letters(80) {
        out.extend([b" by ", creator].concat());
    }
    say!(out, ", {} bytes", be32(head, 0)?);
    let time = |i: usize| be16(head, 24 + 2 * i);
    if let (Some(year @ 1..), Some(month), Some(day)) = (time(0), time(1), time(2)) {
        say!(out, ", {day}-{month}-{year}");
        say!(out, " {}:{:02}:{:02}", time(3)?, time(4)?, time(5)?);
    }
    let flags = be32(head, 44)?;
    for (bit, words) in [(1, ", embedded"), (2, ", dependently")] {
        if flags & bit != 0 {
            out.extend(words.bytes());
        }
    }
    match be32(head, 64)? {
        0 => {}
        1 => out.extend(b", relative colorimetric"),
        2 => out.extend(b", saturation"),
        3 => out.extend(b", absolute colorimetric"),
        other => say!(out, ", {other:#x} rendering intent"),
    }
    match be64(head, 84)? {
        0 => {}
        sum => say!(out, ", {sum:#x} MD5"),
    }
    tags(head, &mut out);
    let extensions = if major < 3 { "icc/icm" } else { "icc" };
    Some(Match::new(out, "application/vnd.iccprofile").extensions(extensions))
}

/// The copyright, which a profile has to have, and its name: section 10.15 for a text in
/// several languages, and ICC.1:2001-04, section 6.5.17, for the one in ASCII.
fn tags(head: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let count = be32(head, 128)?.min(100) as usize;
    let table = &head[132..];
    let find = |name: &[u8]| {
        table
            .chunks_exact(12)
            .take(count)
            .find(|tag| tag.starts_with(name))
    };
    if find(b"cprt").is_none() {
        out.extend(b", no copyright tag");
    }
    let name = head.get(be32(find(b"desc")?, 4)? as usize..)?;
    match name.first_chunk()? {
        b"desc" => {
            let text = string(name.get(12..)?, 124);
            out.extend([b" \"", text, b"\""].concat());
        }
        b"mluc" => {
            let (size, start) = (be32(name, 20)? as usize, be32(name, 24)? as usize);
            let units = name.get(start..)?.chunks_exact(2).take(size.min(256) / 2);
            let units = units
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .take_while(|&u| u != 0);
            out.extend(b" '");
            for letter in char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')) {
                // The reference writes the first 256 letters as bytes.
                match u8::try_from(letter) {
                    Ok(byte) => out.push(byte),
                    Err(_) => say!(out, "{letter}"),
                }
            }
            out.push(b'\'');
        }
        _ => {}
    }
    Some(())
}
