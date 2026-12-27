//! A line of commands and its words.
use bu_glob::{Text, QUOTED};

/// The words of a line, which know what in them was quoted. A quote without an end is an error.
/// A # at the start of a word begins a comment.
pub fn split(line: &[u8]) -> Option<Vec<Text>> {
    let mut words = Vec::new();
    let mut word: Option<Text> = None;
    let mut quote = None;
    let mut bytes = line.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match (quote, byte) {
            (Some(end), byte) if byte == end => quote = None,
            (Some(_), b'\\') => {
                // It counts for what would have a meaning without it.
                let next = bytes.next_if(|next| b"\"'\\*?[]".contains(next));
                word.get_or_insert_default()
                    .push(next.unwrap_or(b'\\'), QUOTED);
            }
            (Some(_), byte) => word.get_or_insert_default().push(byte, QUOTED),
            (None, b' ' | b'\t' | b'\r' | b'\n') => words.extend(word.take()),
            (None, b'#') if word.is_none() => break,
            (None, b'"' | b'\'') => {
                quote = Some(byte);
                word.get_or_insert_default();
            }
            (None, b'\\') => {
                if let Some(next) = bytes.next() {
                    word.get_or_insert_default().push(next, QUOTED);
                }
            }
            (None, byte) => word.get_or_insert_default().push(byte, 0),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

#[test]
fn quotes_keep_blanks_and_patterns() {
    let read = |line: &str| {
        let words = split(line.as_bytes())?;
        let mark = |word: &Text| {
            let marked = word.bytes().iter().enumerate();
            let marked = marked.map(|(at, b)| match word.is_quoted(at) && b"*?[".contains(b) {
                true => format!("\\{}", *b as char),
                false => (*b as char).to_string(),
            });
            marked.collect::<String>()
        };
        Some(words.iter().map(mark).collect::<Vec<_>>())
    };
    let list = |words: &[&str]| Some(words.iter().map(|word| (*word).to_owned()).collect());
    assert_eq!(read(" get  a\\ b 'c d' "), list(&["get", "a b", "c d"]));
    assert_eq!(read("a\"*\"b* \\*"), list(&["a\\*b*", "\\*"]));
    assert_eq!(read(r#""a\"b\c\*""#), list(&[r#"a"b\c\*"#]));
    assert_eq!(read("'' x # y"), list(&["", "x"]));
    assert_eq!(read("a#b"), list(&["a#b"]));
    assert_eq!(read("'a"), None);
    assert_eq!(read("  "), list(&[]));
}
