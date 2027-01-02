use bu_bytes::Charset;
use bu_pcre::{Error, Options, Regex};

#[test]
fn bounded_repeats_reach_late_delimiters() {
    let hex = "0123456789abcdef".repeat(4096);
    let mail = format!("{hex} @ user@example.com");
    let sum = format!("{hex} : {}:", "ab".repeat(32));
    let mut failures = Vec::new();
    for (pattern, text, want) in [
        (r"([\w.+-]{1,64})@([\w.-]+)", &mail, 65_539..65_555),
        (r"\w[\w.+-]{0,63}@[\w.-]+", &mail, 65_539..65_555),
        (r"(?<![.])[\w.+-]{1,64}@[\w.-]+", &mail, 65_539..65_555),
        (r"[\w.+-]{1,64}+@[\w.-]+", &mail, 65_539..65_555),
        (r"[\w.+-]{1,64}@[\w.-]+|root@", &mail, 65_539..65_555),
        ("([0-9a-f]{32,64}):", &sum, 65_539..65_604),
        ("(?:[0-9a-f]{32,64}):", &sum, 65_539..65_604),
        ("([0-9a-f]{64}):", &sum, 65_539..65_604),
        ("[0-9a-f]{32,64}+:", &sum, 65_539..65_604),
        ("(?:[0-9a-f]{2}){16,32}:", &sum, 65_539..65_604),
        ("(?:sha256:)?[0-9a-f]{32,64}:", &sum, 65_539..65_604),
    ] {
        let got = Regex::new(pattern).unwrap().find(text);
        if got != Ok(Some(want)) {
            failures.push((pattern, got));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
    let miss = format!("{hex} @ ");
    assert_eq!(
        Regex::new(r"[\w.+-]{0,64}@").unwrap().find(&miss),
        Ok(Some(65_537..65_538))
    );
    assert_eq!(
        Regex::new("([0-9a-f]{32,64}):")
            .unwrap()
            .find(&format!("{hex} : x")),
        Ok(None)
    );
    for pattern in [r"[\w.+-]{0,64}@[\w.-]+", r"([\w.+-]{1,64})@([\w.-]+)"] {
        assert_eq!(Regex::new(pattern).unwrap().find(&miss), Ok(None));
    }
}

#[test]
fn counted_prefix_preserves_exit_order_and_byte_offsets() {
    for (pattern, text, offset, want) in [
        ("π{2,3}π", "ππππ", 0, 0..8),
        ("π{2,3}?π", "ππππ", 0, 0..6),
        ("π{2,3}π", "πππ", 0, 0..6),
        (r"[πa]{2,3}(.)\1", "xπaπabb", 1, 3..9),
        (r"a{2,4}\Kb", "a ab aab", 0, 7..8),
    ] {
        assert_eq!(
            Regex::new(pattern).unwrap().find_at(text, offset),
            Ok(Some(want)),
            "{pattern}"
        );
    }
}

#[test]
fn grouped_repeats_share_failed_suffixes() {
    let word = "a".repeat(65_536);
    let miss = format!("{word} :");
    let prose = "so the server sent an error ".repeat(2400);
    for (pattern, text) in [
        (r"(\w+):", &miss),
        (r"(?:(\w+)):", &miss),
        ("(.*)foo", &prose),
    ] {
        assert_eq!(
            Regex::new(pattern).unwrap().find(text),
            Ok(None),
            "{pattern}"
        );
    }
    let later = format!("{miss} a:");
    assert_eq!(
        Regex::new(r"(\w+):").unwrap().find(&later),
        Ok(Some(later.len() - 2..later.len()))
    );
}

#[test]
fn search_skips_preserve_later_matches() {
    assert_eq!(Regex::new(r"\G.:").unwrap().find_at("xx🙂:", 1), Ok(None));
    for (pattern, text, offset, want) in [
        ("x:|.{2}:", "x🙂🙂:", 1, 1..10),
        ("a:", "x🙂a:", 1, 5..7),
        (".*foo", "π\nxfoo", 0, 3..7),
        ("(?s).*foo", "π\nxfoo", 2, 2..7),
        ("(?i)a+k", "!AAK", 0, 1..6),
        ("a*foo|b", "bfoo", 0, 0..1),
        // Failure in one group must not prune another at the same offset.
        ("(a+)x|(a+)y", "aay", 0, 0..3),
        // Both starts reach b* at the same position with different captures.
        (r"(a+)b*\1$", "aaabaa", 0, 1..6),
        (r"\w+:", "abc : def:", 0, 6..10),
    ] {
        assert_eq!(
            Regex::new(pattern).unwrap().find_at(text, offset),
            Ok(Some(want)),
            "{pattern}"
        );
    }
}

#[test]
fn budget_covers_search_assertions_and_empty_repeats() {
    let many = "a".repeat(100) + "!";
    for (pattern, subject) in [
        ("(a+)+$", many.as_str()),
        ("(?=(a+)+$)", many.as_str()),
        ("(?:){500}", ""),
    ] {
        assert_eq!(
            Regex::new(pattern).unwrap().find_with_limit(subject, 100),
            Err(Error::Limit),
            "{pattern}"
        );
    }
    assert_eq!(Regex::new("(?:a?)*b").unwrap().find("ab"), Ok(Some(0..2)));
    // A record of any length can be searched once from end to end.
    let long = "ab ".repeat(8_000_000);
    for pattern in ["z", "az", r"\w+z", r"b\b.c"] {
        assert_eq!(
            Regex::new(pattern).unwrap().find(&long),
            Ok(None),
            "{pattern}"
        );
    }
}

// The budget holds for calls, which could go on forever at one place or grow without end.
#[test]
fn calls_end() {
    for pattern in ["(?R)", "a|(?R)b", "((?1))", "(a?(?1)?b)", "(?:.(?R))|(?R)c"] {
        assert_eq!(
            Regex::new(pattern).unwrap().find("cb"),
            Err(Error::Limit),
            "{pattern}"
        );
    }
    let deep = "(".repeat(50_000) + &")".repeat(50_000);
    let nested = Regex::new(r"\((?R)*\)").unwrap();
    assert_eq!(nested.find(&deep), Ok(Some(0..100_000)));
}

#[test]
fn reject_invalid_patterns() {
    for p in [
        r"(?<=a+)b",
        r"(?<=\X)x",
        r"\p{Foo}",
        "(?1)",
        "(*CRLF)a",
        "[z-a]",
        "(a",
        r"\2(a)",
        "a{4,2}",
        "(?<a>x)(?<a>y)",
        "a*?+",
        r"(?=\K)",
        // A lookbehind that holds a group which contains itself.
        r"(?<n>a(?<=\k<n>))",
        "(?<=(?&a))(?<a>(?&b))(?<b>x(?&a)?)",
    ] {
        assert!(Regex::new(p).is_err(), "{p}");
    }
}

#[test]
fn captures_and_assertions_restore_state() {
    for (p, text, want) in [
        ("ab", "xab", Some(1..3)),
        // pcre2pattern, Repetition and Lookbehind assertions.
        (r"(a|(b))+\2", "abab", Some(0..4)),
        (r"(?<=colour|color)", "color", Some(5..5)),
        (r"(?<=colour|color)", "colour", Some(6..6)),
        (r"(?:(a)b|a)\1", "aa", None),
        (r"(a|ab)\1", "abab", Some(0..4)),
        (r"(?<=π{2})(?<!x)β", "ππβ", Some(4..6)),
        (r"(?<=ab|π)x", "πx", Some(2..3)),
        (r"(?i:é)(?-i:X)", "ÉxÉX", Some(3..6)),
        (r"\A\R\n", "\r\n", None),
        (r"(?x)\Qa b\E+ # comment", "a bb", Some(0..4)),
        (r"(?<n>ab)\g{n}", "abab", Some(0..4)),
        (r"\A\H\V\D\B\w\z", "xyaz", Some(0..4)),
        (r"(?<!a)b", "ab b", Some(3..4)),
    ] {
        assert_eq!(Regex::new(p).unwrap().find(text), Ok(want), "{p}");
    }
}

#[test]
fn caseless_matches_use_simple_fold_equivalence() {
    for (pattern, text, matches) in [
        ("(?i)^[A-Z]+$", "Straße", false),
        ("(?i)[A-Z]", "ﬁ", false),
        ("(?i)[a-z]", "İ", false),
        ("(?i)i", "ı", false),
        ("(?i)[A-Z]", "K", true),
        ("(?i)[a-z]", "ſ", true),
        ("(?i)ϑ", "ϴ", true),
        (r"(?i)(ß)\1", "ßẞ", true),
        ("(?i)ﬅ", "ﬆ", true),
    ] {
        let want = matches.then_some(0..text.len());
        assert_eq!(
            Regex::new(pattern).unwrap().find(text),
            Ok(want),
            "{pattern} {text}"
        );
    }
}

#[test]
fn classes_hold_ascii_alone() {
    let text = "é٣£x_3 \u{a0}Ém-";
    for (pattern, matched) in [
        (r"\w+", "x_3"),
        ("[[:punct:]]+", "_"),
        ("[[:space:]]+", " "),
        ("(?i)[[:upper:]]+", "x"),
        ("[[:graph:]]+", "x_3"),
        (r"\bm\b", "m"),
    ] {
        let start = text.find(matched).unwrap();
        assert_eq!(
            Regex::new(pattern).unwrap().find(text),
            Ok(Some(start..start + matched.len())),
            "{pattern}"
        );
    }
}

/// What a match needs further on keeps a search from the places that are too far before it,
/// also when the pattern starts with a text.
#[test]
fn a_text_at_the_start_does_not_hide_what_has_to_follow() {
    let long = "ab".repeat(32_768);
    let text = format!("{long}Z");
    let end = text.len();
    let find = |pattern: &str, text: &str| Regex::new(pattern).unwrap().find(text);
    assert_eq!(find("ab.{4096}Z", &text), Ok(Some(end - 4099..end)));
    // With no c, it does not try a single place.
    let regex = Regex::new("ab[^c]*c").unwrap();
    assert_eq!(regex.find_with_limit(&long, 0), Ok(None));
}

/// A lookbehind with a limit goes no further back than that, however long the text is.
#[test]
fn a_lookbehind_with_a_limit_keeps_it() {
    let options = Options { charset: Charset::Utf8, icase: false, whole: false };
    let find = |pattern: &str, text: &str| {
        Regex::with_any_lookbehind(pattern.as_bytes(), options).unwrap().find(text)
    };
    let long = format!("{}ab", "é".repeat(100_000));
    assert_eq!(find("(?<=a{1,300}).", &long), Ok(Some(200_001..200_002)));
    assert_eq!(find("(?<!é{1,300})b", &long), Ok(Some(200_001..200_002)));
    let text = format!("x{}b", "a".repeat(300));
    assert_eq!(find("(?<=xa{1,299})b", &text), Ok(None));
    assert_eq!(find("(?<=xa{1,300})b", &text), Ok(Some(301..302)));
    assert_eq!(find("(?<=xa+)b", &text), Ok(Some(301..302)));
}

/// One without a limit looks no further back than its text goes, and not twice at the same text.
#[test]
fn a_lookbehind_without_a_limit_takes_no_time_for_other_text() {
    let options = Options { charset: Charset::Utf8, icase: false, whole: false };
    let text = "ix: 5 12\n".repeat(20_000) + "id: \t7";
    let end = text.len();
    for (pattern, found) in [
        (r"(?<=id:\s*)\d", Some(end - 1..end)), (r"(?<=id[\s\S]*)\d", Some(end - 1..end)), (r"(?<=od[\s\S]*)\d", None), (r"(?<=o\D.{3,}(?:id)*:\s*)\d", None),
        (r"(?<!i\D*)\d", Some(6..7)), (r"(?<=^id:\s+)\d", None), (r"(?<=\bid:\s+)\d", Some(end - 1..end)), (r"(?<=(?=id)(\w+):\s+)\d", Some(end - 1..end)),
    ] {
        let regex = Regex::with_any_lookbehind(pattern.as_bytes(), options).unwrap();
        assert_eq!(regex.search(&text, 0, 20 * end), Ok(found), "{pattern}");
    }
    let find = |pattern: &str, text: &str| {
        Regex::with_any_lookbehind(pattern.as_bytes(), options).unwrap().captures(text).unwrap()
    };
    // The nearest place counts, and those behind it where it does not do.
    assert_eq!(find("(?<=(a+))b", "xaaab"), Some(vec![Some(4..5), Some(3..4)]));
    assert_eq!(find("(?<=(a+)(?<!xaa)a)b", "xaaaab"), Some(vec![Some(5..6), Some(3..4)]));
    assert_eq!(find("(?<=(?>a{3}|a)a{9,})b", &("a".repeat(11) + "b")), None);
    assert_eq!(find("(?<=(?>a{3}|a)a{9,})b", &("a".repeat(12) + "b")), Some(vec![Some(12..13)]));
}

/// \y holds where one \X ends and the next one starts, whatever comes together, and a long run of what belongs together does not
/// make it slow: neither for one search nor for one after another.
#[test]
fn places_between_clusters_are_those_that_clusters_leave() {
    let options = Options { charset: Charset::Utf8, icase: false, whole: false };
    let regex = |pattern: &str| Regex::with_any_lookbehind(pattern.as_bytes(), options).unwrap();
    let (seam, cluster) = (regex(r"\y"), regex(r"\X"));
    let places = |text: &str| {
        let (searches, mut places, mut from) = (seam.searches(text.as_bytes()), Vec::new(), 0);
        while from <= text.len() {
            let Some(found) = searches.captures_at(from).unwrap() else { break };
            let at = found[0].clone().unwrap().start;
            places.push(at);
            from = at + text[at..].chars().next().map_or(1, char::len_utf8);
        }
        places
    };
    // Flags, pictures with joiners, marks, Hangul, a character before others, ends of lines, and letters.
    let all: Vec<char> = "🇦🇧🇨👩💻\u{200d}\u{301}\u{fe0f}🏽\u{1100}\u{1161}\u{11a8}가각\u{600}\u{903}\r\n\u{7}aé".chars().collect();
    let mut seed = 5_u64;
    let mut below = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as usize % limit
    };
    for _ in 0..3000 {
        // Few kinds of characters come together more often than many.
        let some: Vec<char> = (0..1 + below(5)).map(|_| all[below(all.len())]).collect();
        let text: String = (0..below(14)).map(|_| some[below(some.len())]).collect();
        let mut ends = vec![0];
        while let Some(found) = cluster.find_at(&text, ends[ends.len() - 1]).unwrap() { ends.push(found.end); }
        assert_eq!(places(&text), ends, "{text:?}");
    }
    for (one, step) in [("🇦🇧", 1), ("\u{1161}", 0), ("👩\u{200d}", 0)] {
        let long = one.repeat(50_000);
        assert_eq!(places(&long).len(), 2 + step * 49_999);
        assert_eq!(regex(r".*\yz").find(&long), Ok(None));
        assert_eq!(regex(r"\A(?:.\Y?)*\z").find(&long), Ok(Some(0..long.len())));
    }
}

#[test]
fn a_back_reference_can_end_inside_of_a_character() {
    // The bytes f0 9f 9f a2.
    for (pattern, want) in [
        (r"^\C(\C)\1\C$", Some(0..4)),
        (r"(?i)^\C(\C)\1\C$", Some(0..4)),
        (r"^(\C)\1", None),
    ] {
        let found = Regex::new(pattern).unwrap().find("\u{1f7e2}");
        assert_eq!(found, Ok(want), "{pattern}");
    }
}
