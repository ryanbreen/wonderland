//! What the settings want of a new passphrase.
use crate::options::Settings;
use bu_regex::{Options, Regex};
use std::path::PathBuf;

/// What is wrong with a passphrase, one sentence for each.
pub fn wrong(set: &Settings, word: &[u8], is_message: bool) -> Vec<String> {
    let text = String::from_utf8_lossy(word);
    let mut all = Vec::new();
    let plural = |own: u32| if own == 1 { "" } else { "s" };
    let least = set.number("min-passphrase-len", 8);
    if text.chars().count() < least as usize {
        let end = plural(least);
        all.push(format!(
            "A passphrase should be at least {least} character{end} long."
        ));
    }
    let least = set.number("min-passphrase-nonalpha", 1);
    let others = text.chars().filter(|own| !own.is_ascii_alphabetic());
    if others.count() < least as usize {
        let end = plural(least);
        all.push(format!(
            "A passphrase should contain at least {least} digit{end} or\nspecial character{end}."
        ));
    }
    let name = match is_message {
        true => "check-sym-passphrase-pattern",
        false => "check-passphrase-pattern",
    };
    if let Some(name) = set.text(name).filter(|_| !word.is_empty()) {
        match std::fs::read(system(name)) {
            Ok(raw) if fits(&raw, word) => {
                all.push("A passphrase should not be a known word or pattern.".into());
            }
            Ok(_) => {}
            Err(_) => all.push("The list of known passphrases cannot be read.".into()),
        }
    }
    all
}
/// A file by its path, or by its name in the folder with the settings of the system.
pub fn system(name: &std::ffi::OsStr) -> PathBuf {
    let raw = name.as_encoded_bytes();
    if raw.starts_with(b"~/") {
        let home = std::env::var_os("HOME").unwrap_or_default();
        let rest = std::os::unix::ffi::OsStrExt::from_bytes(&raw[2..]);
        return PathBuf::from(home).join::<&std::ffi::OsStr>(rest);
    }
    match raw.contains(&b'/') {
        true => name.into(),
        false => PathBuf::from("/etc/gnupg").join(name),
    }
}
/// Whether a passphrase is one of those that a file refuses, in the form of the manual of
/// gpg-check-pattern. What cannot be read refuses.
fn fits(raw: &[u8], word: &[u8]) -> bool {
    let (mut any_case, mut accepts) = (true, false);
    // How the block of patterns goes that have to fit together: None before its first one.
    let mut block: Option<bool> = None;
    for line in raw.split(|b| *b == b'\n') {
        let line = line.trim_ascii_end();
        match line {
            b"[icase]" => any_case = true,
            b"[case]" => any_case = false,
            b"[reject]" | b"[accept]" => {
                if accepts && block == Some(true) {
                    return false;
                }
                block = None;
                accepts = line == b"[accept]";
            }
            _ if line.is_empty() || line[0] == b'#' => {}
            _ => {
                let own = one(line, word, any_case);
                if !accepts && own {
                    return true;
                }
                block = Some(block.unwrap_or(true) && own);
            }
        }
    }
    accepts && block != Some(true)
}
fn one(line: &[u8], word: &[u8], any_case: bool) -> bool {
    let (turned, own) = match line {
        [b'!', b'/', own @ ..] => (true, own),
        [b'/', own @ ..] => (false, own),
        own if any_case => {
            let small = |own: &[u8]| String::from_utf8_lossy(own).to_lowercase();
            return small(own) == small(word);
        }
        own => return own == word,
    };
    let own = own.strip_suffix(b"/").unwrap_or(own);
    let options = Options {
        extended: true,
        icase: any_case,
        ..Options::default()
    };
    let is = Regex::new_bytes(own, options).and_then(|own| own.is_match_bytes(word));
    is.map_or(true, |is| is != turned)
}

#[test]
fn a_file_refuses_words() {
    let file = b"# x\nsecret\n[case]\nHorse\n/^[0-9]+$/\n!/[a-z]/\n";
    let own = |word: &str| fits(file, word.as_bytes());
    assert!(own("SECRET") && own("Horse") && own("123") && own("ABC"));
    assert!(!own("horse") && !own("secret 1"));
    let file = b"[accept]\n/[a-z]/\n/[0-9]/\n[accept]\nplain\n";
    let own = |word: &str| fits(file, word.as_bytes());
    assert!(!own("a1") && !own("plain") && own("abc"));
}
