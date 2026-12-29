//! Bytes that should be UTF-8.

/// Replace what is not UTF-8 with U+FFFD. A character that is cut off or that UTF-8 does not
/// allow is one of them, together with the bytes that go on with it.
pub fn lossy(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    loop {
        let valid = match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                return out;
            }
            Err(error) => error.valid_up_to(),
        };
        let (text, wrong) = rest.split_at(valid);
        out.push_str(std::str::from_utf8(text).unwrap_or_default());
        out.push(char::REPLACEMENT_CHARACTER);
        // How many bytes the first one asks for.
        let length = match wrong[0] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        let more = wrong.iter().take(length).skip(1);
        let more = more.take_while(|byte| (0x80..0xc0).contains(*byte)).count();
        rest = &wrong[1 + more..];
    }
}

/// How many characters there are.
pub fn count(text: &[u8]) -> usize {
    text.iter().filter(|byte| !(0x80..0xc0).contains(*byte)).count()
}

/// The place of the character with this number, or the end.
pub fn place(text: &str, number: usize) -> usize {
    if text.is_ascii() {
        return number.min(text.len());
    }
    text.char_indices().nth(number).map_or(text.len(), |(at, _)| at)
}
