//! Option values that are one of a few words, such as cp's `--sparse=always`.
#![forbid(unsafe_code)]
use bu_messages::tr;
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
    let is_unknown = match (exact, near.next(), near.next()) {
        (Some(words), ..) | (None, Some(words), None) => return Ok(words[0]),
        (None, None, _) => true,
        _ => false,
    };
    let mut message = refusal(is_unknown, value, option);
    for words in choices {
        let words: Vec<_> = words.iter().map(bu_quote::locale).collect();
        message.push_str("\n  - ");
        message.push_str(&words.join(", "));
    }
    Err(message)
}

/// What a message about a value begins with that is none of the possible words, or the start of several.
/// The words follow on lines of their own.
pub fn refusal(is_unknown: bool, value: &OsStr, option: &str) -> String {
    let (value, option) = (bu_quote::locale(value), bu_quote::locale(option));
    let message = match is_unknown {
        true => tr!("invalid argument %s for %s", value, option),
        false => tr!("ambiguous argument %s for %s", value, option),
    };
    format!("{message}\n{}", tr!("Valid arguments are:"))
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
