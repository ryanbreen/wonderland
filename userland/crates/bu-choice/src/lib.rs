//! Option values that are one of a few words, such as cp's `--sparse=always`.
#![forbid(unsafe_code)]
use std::ffi::OsStr;

/// Words with one meaning stand together. The first of them is the value's name.
pub type Choices<'a> = &'a [&'a [&'a str]];

/// The name of the chosen value, which may be abbreviated. The error is the
/// whole message, with the words that are possible. `option` is what it calls
/// the option, such as "--sparse".
pub fn choose<'a>(
    option: &str,
    value: impl AsRef<OsStr>,
    choices: Choices<'a>,
) -> Result<&'a str, String> {
    let value = value.as_ref();
    let starts = |word: &str| word.as_bytes().starts_with(value.as_encoded_bytes());
    let exact = choices
        .iter()
        .find(|words| words.iter().any(|&w| w == value));
    let mut near = choices
        .iter()
        .filter(|words| words.iter().any(|&w| starts(w)));
    let problem = match (exact, near.next(), near.next()) {
        (Some(words), ..) | (None, Some(words), None) => return Ok(words[0]),
        (None, None, _) => "invalid",
        _ => "ambiguous",
    };
    let mut message = format!(
        "{problem} argument {} for {}\nValid arguments are:",
        bu_quote::locale(value),
        bu_quote::locale(option)
    );
    for words in choices {
        let words: Vec<_> = words.iter().map(bu_quote::locale).collect();
        message.push_str("\n  - ");
        message.push_str(&words.join(", "));
    }
    Err(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_can_be_abbreviated() {
        let when: Choices = &[&["never", "no", "none"], &["always", "yes"], &["auto"]];
        assert_eq!(choose("--x", "n", when), Ok("never"));
        assert_eq!(choose("--x", "yes", when), Ok("always"));
        let ambiguous = choose("--x", "a", when).unwrap_err();
        let start = bu_quote::marks("ambiguous argument ‘a’ for ‘--x’\nValid");
        let end = "\n  - ‘never’, ‘no’, ‘none’\n  - ‘always’, ‘yes’\n  - ‘auto’";
        assert!(ambiguous.starts_with(&*start), "{ambiguous}");
        assert!(ambiguous.ends_with(&*bu_quote::marks(end)), "{ambiguous}");
        assert!(choose("--x", "q", when).unwrap_err().starts_with("invalid"));
        assert!(choose("--x", "", when)
            .unwrap_err()
            .starts_with("ambiguous"));
    }
}
