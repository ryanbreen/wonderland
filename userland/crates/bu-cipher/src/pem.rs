//! Files of keys and certificates as text (RFC 7468), and their base64.

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The digits of base64, without those that only fill the last four up.
fn digits(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let word =
            part.iter().fold(0, |word, b| word << 8 | u32::from(*b)) << (8 * (3 - part.len()));
        let digit = |i: usize| DIGITS[(word >> (18 - 6 * i)) as usize & 63] as char;
        out.extend((0..=part.len()).map(digit));
    }
    out
}
/// A block of a PEM file, with lines of 64 digits.
pub fn encode(label: &str, bytes: &[u8]) -> String {
    encode_wide(label, bytes, 64)
}
/// The same with lines of another width.
pub fn encode_wide(label: &str, bytes: &[u8], width: usize) -> String {
    let mut text = digits(bytes);
    while text.len() % 4 != 0 {
        text.push('=');
    }
    // This can be a private key, so none of it stays behind when the text grows.
    let lines = text.len().div_ceil(width);
    let mut out = String::with_capacity(text.len() + lines + 2 * label.len() + 32);
    out += &format!("-----BEGIN {label}-----\n");
    let mut rest = &text[..];
    while !rest.is_empty() {
        let (line, more) = rest.split_at(rest.len().min(width));
        out += line;
        out.push('\n');
        rest = more;
    }
    bu_sys::wipe(&mut text.into_bytes());
    out + "-----END " + label + "-----\n"
}
/// The base64 of RFC 7515 section 2, which can stand in a URL.
pub fn encode_url(bytes: &[u8]) -> String {
    digits(bytes).replace('+', "-").replace('/', "_")
}
/// The bytes of such digits.
pub fn decode_url(text: &str) -> Option<Vec<u8>> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let mut text = text.trim_end_matches('=').to_owned();
    if !text.chars().all(plain) || text.len() % 4 == 1 {
        return None;
    }
    while text.len() % 4 != 0 {
        text.push('=');
    }
    decode(text.replace('-', "+").replace('_', "/").as_bytes())
}

/// What each digit of base64 stands for, and 64 for what is none. The time to look
/// one up can depend on it, which matters only for the file of a private key, and
/// that is read once.
const VALUES: [u8; 256] = {
    let mut values = [64; 256];
    let mut i = 0;
    while i < 64 {
        values[DIGITS[i] as usize] = i as u8;
        i += 1;
    }
    values
};

pub fn decode(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len() / 4 * 3);
    // Whole lines, and then what is left one by one.
    let mut body = body;
    while let Some((line, rest)) = body.split_first_chunk::<65>() {
        let mut bytes = [0; 48];
        let mut wrong = line[64] ^ b'\n';
        for (i, digits) in line.as_chunks::<4>().0.iter().enumerate() {
            let mut word = 0;
            for digit in digits.map(|b| VALUES[usize::from(b)]) {
                word = word << 6 | u32::from(digit & 63);
                wrong |= digit & 64;
            }
            bytes[3 * i..3 * i + 3].copy_from_slice(&word.to_be_bytes()[1..]);
        }
        if wrong != 0 {
            break;
        }
        out.extend(bytes);
        body = rest;
    }
    let mut pending = 0u16;
    let mut bits = 0;
    let mut padding = 0;
    for &b in body {
        let word = match VALUES[usize::from(b)] {
            word @ 0..64 => word,
            _ if b == b'=' => {
                padding += 1;
                continue;
            }
            _ if matches!(b, b' ' | b'\t' | b'\r' | b'\n') => continue,
            _ => return None,
        };
        if padding != 0 {
            return None;
        }
        pending = (pending << 6) | u16::from(word);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((pending >> bits) as u8);
            pending &= (1 << bits) - 1;
        }
    }
    (pending == 0 && bits == 2 * padding && padding <= 2).then_some(out)
}

/// What is in a block of a PEM file. None if it is not plain base64, as when it is encrypted, or if
/// an empty line parts it, which ends the fields in front of the data and nothing else.
pub fn inside(body: &[u8]) -> Option<Vec<u8>> {
    let whole = body.trim_ascii_start();
    let mut lines = whole.split(|b| *b == b'\n').rev().skip(1);
    lines
        .all(|line| !line.trim_ascii().is_empty())
        .then_some(())?;
    decode(whole)
}

/// The blocks of a PEM file: the label and the bytes of each, or no bytes for
/// one that `inside` refuses.
pub fn blocks(input: &[u8]) -> Vec<(&[u8], Option<Vec<u8>>)> {
    let texts = texts(input).into_iter();
    texts.map(|(label, text)| (label, inside(text))).collect()
}
/// Whether this is a private key that is locked in the older way: two fields (RFC 1421 section 4.6),
/// an empty line, and the data.
fn is_locked(label: &[u8], body: &[u8]) -> bool {
    let whole = body.trim_ascii_start();
    let mut lines = whole.split_inclusive(|b| *b == b'\n');
    let fields = lines.by_ref().take_while(|line| !line.trim_ascii().is_empty());
    let size: usize = fields.map(<[u8]>::len).sum();
    label.ends_with(b"PRIVATE KEY")
        && whole.starts_with(b"Proc-Type: 4,ENCRYPTED")
        && inside(&whole[size..]).is_some_and(|own| !own.is_empty())
}
/// Whether every block that a PEM file begins has its end, and can be read or is a locked key.
pub fn is_whole(input: &[u8]) -> bool {
    let begins = |line: &&[u8]| line.starts_with(b"-----BEGIN ");
    let begun = input.split(|&b| b == b'\n').filter(begins).count();
    let own = texts(input);
    let good = |(label, body): &(&[u8], &[u8])| inside(body).is_some() || is_locked(label, body);
    own.len() == begun && own.iter().all(good)
}
/// The label and the text of each block of a PEM file.
pub fn texts(input: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut found = Vec::new();
    let mut open: Option<(&[u8], usize)> = None;
    let mut offset = 0;
    for row in input.split_inclusive(|&b| b == b'\n') {
        let line = row.trim_ascii_end();
        let label = |edge: &[u8]| line.strip_prefix(edge)?.strip_suffix(b"-----");
        if let Some(name) = label(b"-----BEGIN ") {
            // One inside of another is damage, and no data.
            open.get_or_insert((name, offset + row.len()));
        } else if let Some(name) = label(b"-----END ") {
            if let Some((_, start)) = open.take().filter(|(begun, _)| *begun == name) {
                found.push((name, &input[start..offset]));
            }
        }
        offset += row.len();
    }
    found
}

/// Whole lines are read at once, and give what the digits do one by one.
#[test]
fn lines_of_base64() {
    let line = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bits: Vec<u8> = (0..64u8)
        .flat_map(|n| (0..6).rev().map(move |i| n >> i & 1))
        .collect();
    let bytes: Vec<u8> = bits
        .chunks(8)
        .map(|b| b.iter().fold(0, |n, bit| n << 1 | bit))
        .collect();
    for end in ["\n", "\r\n", ""] {
        let mut text = [line, line, "Zm9v"]
            .map(|line| line.to_owned() + end)
            .concat();
        let want = [&bytes[..], &bytes, b"foo"].concat();
        assert_eq!(decode(text.as_bytes()), Some(want));
        text.replace_range(40..41, "-");
        assert_eq!(decode(text.as_bytes()), None);
    }
}

/// A block that an empty line parts, or the start of another block, is none.
#[test]
fn blocks_are_whole() {
    let own = |text: &str| {
        blocks(text.as_bytes())
            .iter()
            .filter(|own| own.1.is_some())
            .count()
    };
    let text = encode("A", &[7; 100]);
    assert_eq!(own(&text), 1);
    assert_eq!(own(&text.replace('\n', "\r\n")), 1);
    assert_eq!(own(&format!("more\n{text}{text}")), 2);
    assert_eq!(own(&text.replacen('\n', "\n\n", 1)), 1);
    assert_eq!(own(&text.replacen("\n", "\n\n", 2)), 0);
    assert_eq!(own(&text.replace("\n-----END", "\n\n-----END")), 0);
    assert_eq!(own(&format!("-----BEGIN A-----\n{text}")), 0);
    assert_eq!(own(&format!(" {text}")), 0);
    assert_eq!(own(&text.replacen("BwcH", "Bw\x0ccH", 1)), 0);
}
/// A key that is locked in the older way takes nothing from what stands beside it.
#[test]
fn files_with_a_locked_key() {
    let text = encode("CERTIFICATE", &[7; 100]);
    let fields = "\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\n";
    let key = |label| encode(label, &[9; 64]).replacen('\n', fields, 1);
    let whole = |more: &str| is_whole(format!("{text}{more}{text}").as_bytes());
    let good = key("RSA PRIVATE KEY");
    assert!(whole("") && whole("words\n") && whole(&good) && whole(&good.replace('\n', "\r\n")));
    assert!(!whole(&key("CERTIFICATE")) && !whole(&good.replace("CQkJ", "C?kJ")));
    assert!(!whole(&good.replace("4,ENCRYPTED", "4,CLEAR")));
}

/// The vectors of RFC 4648 section 10, and digits that a URL has in place of others.
#[test]
fn both_ways() {
    for (bytes, text) in [
        ("", ""),
        ("f", "Zg"),
        ("fo", "Zm8"),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg"),
    ] {
        assert_eq!(encode_url(bytes.as_bytes()), text);
        assert_eq!(decode_url(text), Some(bytes.into()));
    }
    assert_eq!(encode_url(&[255, 239, 254]), "_-_-");
    assert_eq!(decode_url("_-_-"), Some(vec![255, 239, 254]));
    assert_eq!(decode_url("/-_-"), None);
    let bytes: Vec<u8> = (0..100).collect();
    let text = encode("THING", &bytes);
    assert_eq!(
        text.lines().map(str::len).collect::<Vec<_>>(),
        [21, 64, 64, 8, 19]
    );
    assert_eq!(blocks(text.as_bytes()), [(&b"THING"[..], Some(bytes))]);
}
