//! What the options cannot express: `@FILE`, and `-COUNT`.
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

/// The option that `-8` becomes, with 8 as its value. No one can type it by accident.
pub const COUNT: char = '\u{1}';

/// The arguments with those of each `@FILE` in its place.
pub fn read(args: Vec<OsString>) -> Result<Vec<OsString>, &'static str> {
    // The last is first, so that what a file holds can be read next.
    let mut left: Vec<_> = args.into_iter().rev().collect();
    let mut out: Vec<OsString> = Vec::new();
    let mut files = 0;
    let mut options = true;
    while let Some(arg) = left.pop() {
        if let Some(name) = arg.as_bytes().strip_prefix(b"@") {
            let path = Path::new(OsStr::from_bytes(name));
            if path.is_dir() {
                return Err("error: @-file refers to a directory");
            }
            // One that cannot be read is an argument like any other.
            if let Ok(text) = std::fs::read(path) {
                files += 1;
                if files > 2000 {
                    return Err("error: too many @-files encountered");
                }
                left.extend(words(&text).into_iter().rev());
                continue;
            }
        }
        options &= arg != "--";
        let digits = arg.as_bytes().strip_prefix(b"-");
        let number = digits.filter(|d| !d.is_empty() && d.iter().all(u8::is_ascii_digit));
        match number {
            Some(digits) if options && !out.last().is_some_and(|last| takes_value(last)) => {
                let option = [b"-\x01", digits].concat();
                out.push(OsString::from_vec(option));
            }
            _ => out.push(arg),
        }
    }
    Ok(out)
}

/// Is the word after this one a value?
fn takes_value(word: &OsStr) -> bool {
    let word = word.as_bytes();
    let short = || word[1..].iter().position(|b| b"nteUTs".contains(b)) == Some(word.len() - 2);
    match word {
        [b'-', b'-', long @ ..] => {
            let all = [
                "bytes",
                "radix",
                "encoding",
                "unicode",
                "target",
                "output-separator",
            ];
            all.iter().any(|name| name.as_bytes() == long)
        }
        [b'-', _, ..] => short(),
        _ => false,
    }
}

/// White space ends a word, unless it is in quotation marks of either kind or after a
/// backslash, which goes away.
fn words(text: &[u8]) -> Vec<OsString> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut quote = None;
    let mut bytes = text.iter().copied();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' => word.get_or_insert_default().extend(bytes.next()),
            _ if quote == Some(byte) => quote = None,
            b'\'' | b'"' if quote.is_none() => {
                quote = Some(byte);
                word.get_or_insert_default();
            }
            _ if quote.is_none() && (byte.is_ascii_whitespace() || byte == 11) => {
                words.extend(word.take().map(OsString::from_vec));
            }
            _ => word.get_or_insert_default().push(byte),
        }
    }
    words.extend(word.map(OsString::from_vec));
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_holds_quoted_words() {
        assert_eq!(
            words(b" -s 'a \"b' \"\" c\\ d\\\\\n\n--x=\"1 2\" "),
            ["-s", "a \"b", "", "c d\\", "--x=1 2"]
        );
        let args = ["-n", "-1", "-8", "-fs", "-2", "--", "-3"].map(OsString::from);
        let read = read(args.into()).unwrap();
        assert_eq!(read, ["-n", "-1", "-\u{1}8", "-fs", "-2", "--", "-3"]);
    }
}
