//! Dividing words with the patterns of a language, as F. M. Liang's method
//! ("Word Hy-phen-a-tion by Com-put-er", 1983) uses them.
use std::{collections::HashMap, sync::OnceLock};

/// The languages by the names that `.hla` has for them.
static LANGUAGES: [(&str, &str, OnceLock<Patterns>); 3] = [
    ("de", include_str!("../data/hyph-de.txt"), OnceLock::new()),
    (
        "en",
        include_str!("../data/hyph-en-us.txt"),
        OnceLock::new(),
    ),
    ("fr", include_str!("../data/hyph-fr.txt"), OnceLock::new()),
];

#[derive(Default)]
struct Patterns {
    /// Letters, with `.` for a word's edge, and the priority of a break
    /// before each one and after the last.
    patterns: HashMap<String, Vec<u8>>,
    exceptions: HashMap<String, Vec<usize>>,
    longest: usize,
}

/// The form that a letter has in the patterns of a language, or none for a
/// character that is no letter there.
pub(crate) fn letter(language: &str, c: char) -> Option<char> {
    let own = match language {
        "de" | "fr" => c.is_alphabetic() && matches!(c, '\0'..='ÿ' | 'Œ' | 'œ' | 'Ÿ'),
        _ => c.is_ascii_alphabetic(),
    };
    own.then(|| c.to_lowercase().next().unwrap_or(c))
}

/// The letters of a word written with hyphens, and where those stood.
pub(crate) fn marked(word: &str) -> (String, Vec<usize>) {
    let mut letters = String::new();
    let mut positions = Vec::new();
    let mut count = 0;
    for c in word.chars() {
        if c == '-' {
            positions.push(count);
        } else {
            letters.extend(c.to_lowercase());
            count += 1;
        }
    }
    (letters, positions)
}

fn patterns(language: &str) -> Option<&'static Patterns> {
    let (_, data, patterns) = LANGUAGES.iter().find(|entry| entry.0 == language)?;
    Some(patterns.get_or_init(|| {
        let mut all = Patterns::default();
        for line in data.lines().filter(|l| !l.starts_with('%')) {
            if let Some(line) = line.strip_prefix('=') {
                let (letters, positions) = marked(line);
                all.exceptions.insert(letters, positions);
                continue;
            }
            let mut letters = String::new();
            let mut values = vec![0];
            for c in line.chars() {
                if let Some(digit) = c.to_digit(10) {
                    *values.last_mut().unwrap() = digit as u8;
                } else {
                    letters.push(c);
                    values.push(0);
                }
            }
            all.longest = all.longest.max(values.len() - 1);
            all.patterns.insert(letters, values);
        }
        all
    }))
}

/// Where a word of lower-case letters may be divided, with at least so many
/// letters before and after the hyphen.
pub(crate) fn divide(language: &str, word: &str, before: usize, after: usize) -> Vec<usize> {
    let Some(all) = patterns(language) else {
        return vec![];
    };
    if let Some(positions) = all.exceptions.get(word) {
        return positions.clone();
    }
    let edged = format!(".{word}.");
    let places: Vec<usize> = edged.char_indices().map(|(at, _)| at).collect();
    let mut best = vec![0; places.len() + 1];
    for (start, &from) in places.iter().enumerate() {
        let ends = places[start + 1..].iter().copied().chain([edged.len()]);
        for to in ends.take(all.longest) {
            if let Some(values) = all.patterns.get(&edged[from..to]) {
                for (slot, &value) in best[start..].iter_mut().zip(values) {
                    *slot = value.max(*slot);
                }
            }
        }
    }
    let count = places.len() - 2;
    (before..(count + 1).saturating_sub(after))
        .filter(|&i| best[i + 1] % 2 == 1)
        .collect()
}
