//! Quoting that a shell reads back as the same text.

/// Characters that a shell treats specially anywhere in a word.
const SPECIAL: &[u8] = b" \t\n'\"\\|&;()<>!{}*[?]^$`";

pub fn is_plain(text: &[u8]) -> bool {
    !text.is_empty()
        && text[0] != b'#'
        && !text.iter().any(|b| SPECIAL.contains(b))
        && !text
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'~' && (i == 0 || matches!(text[i - 1], b'=' | b':')))
}

/// Single quotes where the text needs them.
pub fn word(text: &[u8]) -> Vec<u8> {
    if is_plain(text) {
        text.to_vec()
    } else {
        single(text)
    }
}

pub fn single(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &b in text {
        if b == b'\'' {
            out.extend(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}
