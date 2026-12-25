//! Files of keys and certificates as text (RFC 7468), and their base64.

/// What each digit of base64 stands for, and 64 for what is none. The time to look
/// one up can depend on it, which matters only for the file of a private key, and
/// that is read once.
const VALUES: [u8; 256] = {
    let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut values = [64; 256];
    let mut i = 0;
    while i < 64 {
        values[digits[i] as usize] = i as u8;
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
            _ if b.is_ascii_whitespace() => continue,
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

/// The blocks of a PEM file: the label and the bytes of each, or no bytes for
/// one that is not plain base64, as when it is encrypted.
pub fn blocks(input: &[u8]) -> Vec<(&[u8], Option<Vec<u8>>)> {
    let texts = texts(input).into_iter();
    texts.map(|(label, text)| (label, decode(text))).collect()
}
/// The label and the text of each block of a PEM file.
pub fn texts(input: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut found = Vec::new();
    let mut open: Option<(&[u8], usize)> = None;
    let mut offset = 0;
    for row in input.split_inclusive(|&b| b == b'\n') {
        let line = row.trim_ascii();
        let label = |edge: &[u8]| line.strip_prefix(edge)?.strip_suffix(b"-----");
        if let Some(name) = label(b"-----BEGIN ") {
            open = Some((name, offset + row.len()));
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
