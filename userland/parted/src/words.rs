//! The words of a line, and what an abbreviation means.

/// Split a line at its blanks. Quotes keep a blank in a word, and between them a backslash
/// takes the character after it as it is.
pub fn split(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut rest = line.chars();
    while let Some(c) = rest.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), '\\') => word.get_or_insert_default().extend(rest.next()),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, ' ' | '\t') => words.extend(word.take()),
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// What a word means: the same word in any case, or the only one that starts with it.
pub fn find(list: impl IntoIterator<Item = &'static str>, word: &str) -> Option<&'static str> {
    let mut found = None;
    let mut several = false;
    for one in list {
        let start = one.as_bytes().get(..word.len());
        if word.is_empty() || !start.is_some_and(|s| s.eq_ignore_ascii_case(word.as_bytes())) {
            continue;
        }
        if one.len() == word.len() {
            return Some(one);
        }
        several = found.is_some();
        found = Some(one);
    }
    found.filter(|_| !several)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_keep_a_blank_in_a_word() {
        assert_eq!(split("  name 1 'Secret  Files' "), ["name", "1", "Secret  Files"]);
        assert_eq!(split(r#"a"b c"d "" 'x\y\'z' "\"e""#), ["ab cd", "", "xy'z", "\"e"]);
        assert_eq!(split(r"a\ \x27b"), ["a\\", "\\x27b"]);
        assert!(split(" \t").is_empty());
    }

    #[test]
    fn an_abbreviation_means_one_word() {
        let list = ["mklabel", "mkpart", "set", "select"];
        assert_eq!(find(list, "mkl"), Some("mklabel"));
        assert_eq!(find(list, "SET"), Some("set"));
        for word in ["mk", "se", "x", "", "mklabels"] {
            assert_eq!(find(list, word), None, "{word}");
        }
    }
}
