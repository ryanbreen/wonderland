//! Ranges by the places that a locale gives its characters.

use bu_locale::places::Places;
use bu_regex::{Options, Regex};
use std::sync::Arc;

/// The places of a locale that has 0, ², ½, and 9 in this order, and no others.
fn places() -> Option<Arc<Places>> {
    const NONE: u32 = u32::MAX;
    let mut words = vec![8, 1, 7, 1, 127, 24, 32, 32 + 4 * 128];
    let mut low = vec![NONE; 256];
    for (place, c) in "0²½9".chars().enumerate() {
        low[c as usize] = place as u32;
    }
    words.extend(low);
    Places::new(words).map(Arc::new)
}

#[test]
fn digits_stay_digits_alone_where_grep_reads_them() {
    let finds = |pattern: &str, plain_digits: bool, text: &str| {
        let options = Options {
            places,
            plain_digits,
            ..Options::default()
        };
        Regex::new(pattern, options)
            .unwrap()
            .is_match(text)
            .unwrap()
    };
    assert!(finds("[0-9]", false, "½"));
    assert!(!finds("[0-9]", true, "½"));
    assert!(finds("[0-9]", true, "5"));
    assert!(!finds("[^0-9]", true, "½"));
    assert!(finds("[0-9²-½]", true, "½"));
}

#[test]
fn a_range_without_case_goes_from_capital_to_capital() {
    let options = Options {
        icase: true,
        ..Options::default()
    };
    let has = |pattern: &str| -> Option<String> {
        let regex = Regex::new(pattern, options).ok()?;
        let all = "AaKkLlZz5:_|é".chars();
        Some(
            all.filter(|c| regex.is_match(&c.to_string()).unwrap())
                .collect(),
        )
    };
    assert_eq!(has("[a-Z]").as_deref(), Some("AaKkLlZz"));
    assert_eq!(has("[A-k]").as_deref(), Some("AaKk"));
    assert_eq!(has("[A-z]").as_deref(), Some("AaKkLlZz"));
    assert_eq!(has("[L-~]").as_deref(), Some("LlZz_|"));
    assert_eq!(has("[^L-~]").as_deref(), Some("AaKk5:é"));
    assert_eq!(has("[Z-a]"), None);
}
