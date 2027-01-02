//! Option values that are one of a few words, such as cp's `--sparse=always`.
#![forbid(unsafe_code)]
use bu_messages::{text, tr, Message, Part};
use std::ffi::OsStr;

/// Words with one meaning stand together. The first of them is the value's name.
pub type Choices<'a> = &'a [&'a [&'a str]];

/// The name of the chosen value, which may be abbreviated. The error is the
/// whole message, with the words that are possible. `option` is what it calls
/// the option, such as "--sparse".
pub fn choose<'a>(
    option: impl Part,
    value: impl AsRef<OsStr>,
    choices: Choices<'a>,
) -> Result<&'a str, Message> {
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
        for (i, word) in words.iter().enumerate() {
            message = message + if i == 0 { "\n  - " } else { ", " } + bu_quote::marked(word);
        }
    }
    Err(message)
}

/// What a message about a value begins with that is none of the possible words, or the start of several.
/// The words follow on lines of their own.
pub fn refusal(is_unknown: bool, value: &OsStr, option: impl Part) -> Message {
    let (value, option) = (bu_quote::marked(value), bu_quote::in_marks(option));
    let message = match is_unknown {
        true => tr!("invalid argument %s for %s", value, option),
        false => tr!("ambiguous argument %s for %s", value, option),
    };
    text!("%s\n%s", message, tr!("Valid arguments are:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_can_be_abbreviated() {
        let when: Choices = &[&["never", "no", "none"], &["always", "yes"], &["auto"]];
        assert_eq!(choose("--x", "n", when), Ok("never"));
        assert_eq!(choose("--x", "yes", when), Ok("always"));
        let refused = |value| choose("--x", value, when).unwrap_err().text().unwrap().to_owned();
        let ambiguous = refused("a");
        let start = bu_quote::marks("ambiguous argument ‘a’ for ‘--x’\nValid");
        let end = "\n  - ‘never’, ‘no’, ‘none’\n  - ‘always’, ‘yes’\n  - ‘auto’";
        assert!(ambiguous.starts_with(&*start), "{ambiguous}");
        assert!(ambiguous.ends_with(&*bu_quote::marks(end)), "{ambiguous}");
        assert!(refused("q").starts_with("invalid"));
        assert!(refused("").starts_with("ambiguous"));
    }
}
