//! The text of ssh_config(5) and sshd_config(5), and the values that both have.

/// The keyword of a line, which quotes can surround, and the rest after the
/// spaces, with one `=` among them.
pub fn keyword(text: &[u8]) -> (Vec<u8>, &[u8]) {
    let (keyword, rest) = match text.strip_prefix(b"\"") {
        Some(quoted) if quoted.contains(&b'"') => {
            let end = quoted.iter().position(|b| *b == b'"').unwrap_or(0);
            (&quoted[..end], &quoted[end + 1..])
        }
        _ => {
            let ends = |b: &u8| *b == b'=' || b.is_ascii_whitespace();
            text.split_at(text.iter().position(ends).unwrap_or(text.len()))
        }
    };
    let rest = rest.trim_ascii_start();
    let rest = rest.strip_prefix(b"=").unwrap_or(rest);
    (keyword.to_vec(), rest.trim_ascii_start())
}

/// The words after a keyword, up to a comment. Quotes keep spaces, and a
/// backslash keeps a quote, a space, or another backslash. None when a quote
/// does not end.
pub fn words(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut words = Vec::new();
    let mut bytes = line.iter().copied().peekable();
    loop {
        while bytes.next_if(u8::is_ascii_whitespace).is_some() {}
        if matches!(bytes.peek(), None | Some(b'#')) {
            return Some(words);
        }
        let mut word = Vec::new();
        let mut quote = None;
        while let Some(byte) = bytes.next() {
            let next = bytes.peek().copied();
            match (byte, quote) {
                (b'\\', _)
                    if matches!(next, Some(b'"' | b'\'' | b'\\'))
                        || (next == Some(b' ') && quote.is_none()) =>
                {
                    word.extend(bytes.next());
                }
                (byte, Some(open)) if byte == open => quote = None,
                (b'"' | b'\'', None) => quote = Some(byte),
                (byte, None) if byte.is_ascii_whitespace() => break,
                _ => word.push(byte),
            }
        }
        if quote.is_some() {
            return None;
        }
        words.push(word);
    }
}

/// A time as the files write it: numbers, each with s, m, h, d, or w,
/// or none for seconds.
pub fn seconds(value: &[u8]) -> Option<u32> {
    let mut total = 0u32;
    let mut rest = value;
    while !rest.is_empty() {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let number: u32 = std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()?;
        let unit = match rest.get(digits).map(u8::to_ascii_lowercase) {
            None | Some(b's') => 1,
            Some(b'm') => 60,
            Some(b'h') => 3600,
            Some(b'd') => 86400,
            Some(b'w') => 604_800,
            Some(_) => return None,
        };
        total = total.checked_add(number.checked_mul(unit)?)?;
        rest = rest.get(digits + 1..).unwrap_or_default();
    }
    (!value.is_empty() && total <= i32::MAX as u32).then_some(total)
}
/// Text of a URL, in which % and two digits stand for a byte (RFC 3986 section 2.1).
pub fn decoded(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bytes = text.iter();
    while let Some(byte) = bytes.next() {
        out.push(match byte {
            b'%' => {
                let digits = [*bytes.next()?, *bytes.next()?];
                let digits = std::str::from_utf8(&digits).ok()?;
                let byte = u8::from_str_radix(digits, 16).ok()?;
                (byte != 0).then_some(byte)?
            }
            byte => *byte,
        });
    }
    Some(out)
}

/// The number of a port.
pub fn port_number(value: &[u8]) -> Option<u16> {
    let text = std::str::from_utf8(value).ok()?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u16>().ok().filter(|&port| port != 0)
}
/// The kind of a channel, or a pattern for several, and the seconds.
pub fn timeout(pair: &[u8]) -> Option<(&[u8], u32)> {
    let at = pair.iter().position(|b| *b == b'=').filter(|at| *at > 0)?;
    Some((&pair[..at], seconds(&pair[at + 1..])?))
}
/// Bytes as sshd's log shows them: printable ASCII as it is, a backslash
/// doubled, and any other byte as a backslash and three octal digits.
pub fn shown(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        match byte {
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(byte.into()),
            _ => out.push_str(&format!("\\{byte:03o}")),
        }
    }
    out
}
