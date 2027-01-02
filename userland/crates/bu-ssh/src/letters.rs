//! Options of one letter, for programs that end them at the first other word.
use super::log;

/// An option of the command line.
pub struct Given<'a> {
    pub letter: u8,
    /// What comes with it, and nothing for one that takes none.
    pub value: &'a [u8],
    /// The place of the word that holds the value.
    pub at: usize,
}
/// The options at the start of the words, and where the other words begin. `valued` has the
/// letters that take a value, in the same word or in the next one. An error has been told.
pub fn read<'a>(
    words: &'a [Vec<u8>],
    plain: &[u8],
    valued: &[u8],
) -> Option<(Vec<Given<'a>>, usize)> {
    read_as("", words, plain, valued)
}
/// The same, for a program whose errors begin with its name.
pub fn read_as<'a>(
    name: &str,
    words: &'a [Vec<u8>],
    plain: &[u8],
    valued: &[u8],
) -> Option<(Vec<Given<'a>>, usize)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some([b'-', letters @ ..]) = words.get(at).map(|word| &word[..]) {
        if letters.is_empty() {
            break;
        }
        if letters == b"-" {
            at += 1;
            break;
        }
        let mut letters = letters;
        while let Some((letter, rest)) = letters.split_first() {
            letters = rest;
            let mut value = &[][..];
            if valued.contains(letter) {
                if rest.is_empty() {
                    at += 1;
                }
                let Some(next) = words.get(at) else {
                    let letter = char::from(*letter);
                    log::error(&format!("{name}option requires an argument -- {letter}"));
                    return None;
                };
                value = if rest.is_empty() { next } else { rest };
                letters = &[];
            } else if !plain.contains(letter) {
                let letter = super::config::shown(&[*letter]);
                log::error(&format!("{name}unknown option -- {letter}"));
                return None;
            }
            found.push(Given {
                letter: *letter,
                value,
                at,
            });
        }
        at += 1;
    }
    Some((found, at))
}

#[test]
fn options_end_at_the_first_other_word() {
    let words: Vec<Vec<u8>> = ["-qt5", "-t", "-k", "-", "-q"]
        .map(|word| word.as_bytes().to_vec())
        .into();
    let (found, at) = read(&words, b"q", b"t").unwrap();
    let found: Vec<_> = found
        .iter()
        .map(|one| (one.letter, one.value, one.at))
        .collect();
    let want: [(u8, &[u8], usize); 3] = [(b'q', b"", 0), (b't', b"5", 0), (b't', b"-k", 2)];
    assert_eq!((&found[..], at), (&want[..], 3));
    assert!(read(&words[..2], b"q", b"t").is_none());
    assert!(read(&words, b"q", b"").is_none());
    let words = [b"--".to_vec(), b"-q".to_vec()];
    assert_eq!(read(&words, b"q", b"").map(|(_, at)| at), Some(1));
}
