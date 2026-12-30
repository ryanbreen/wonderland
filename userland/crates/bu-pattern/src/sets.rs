//! Sets of characters, as ranges in order with places between them.
use bu_pcre::class::{cased, others, posix, Property};
use bu_regex::tree::{after, complement};
use std::sync::OnceLock;

pub(crate) type Runs = Vec<(char, char)>;

/// The last byte, as the character with its number.
pub(crate) const LAST: char = '\u{ff}';

pub(crate) fn tidy(mut runs: Runs) -> Runs {
    runs.sort_unstable();
    let mut all: Runs = Vec::with_capacity(runs.len());
    for (lo, hi) in runs {
        match all.last_mut() {
            Some(last) if after(last.1).is_none_or(|next| lo <= next) => last.1 = last.1.max(hi),
            _ => all.push((lo, hi)),
        }
    }
    all
}

pub(crate) fn has(runs: &[(char, char)], c: char) -> bool {
    let after = runs.partition_point(|run| run.0 <= c);
    after > 0 && c <= runs[after - 1].1
}

/// All that is not in RUNS, up to the last byte if characters are BYTES.
pub(crate) fn not(runs: &[(char, char)], bytes: bool) -> Runs {
    let mut rest = complement(runs);
    if bytes {
        rest.retain(|run| run.0 <= LAST);
        if let Some(last) = rest.last_mut() {
            last.1 = last.1.min(LAST);
        }
    }
    rest
}

pub(crate) fn both(a: &[(char, char)], b: &[(char, char)]) -> Runs {
    let mut found = Vec::new();
    let (mut i, mut j) = (0, 0);
    while let (Some(one), Some(other)) = (a.get(i), b.get(j)) {
        let (lo, hi) = (one.0.max(other.0), one.1.min(other.1));
        if lo <= hi {
            found.push((lo, hi));
        }
        if one.1 < other.1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    found
}

/// RUNS with every case of their letters. Those of ASCII alone if characters are BYTES.
pub(crate) fn close(mut runs: Runs, bytes: bool) -> Runs {
    let size = |run: &(char, char)| run.1 as u32 - run.0 as u32 + 1;
    let mut more = Vec::new();
    if bytes {
        let letters = ('A'..='Z').chain('a'..='z');
        more.extend(letters.filter(|&c| has(&runs, c)).map(|c| (c as u8 ^ 32) as char));
    } else if runs.iter().map(size).sum::<u32>() < 128 {
        let all = runs.iter().flat_map(|&(lo, hi)| lo..=hi);
        more.extend(all.flat_map(others));
    } else {
        let pairs = cased().iter().filter_map(|&(c, _)| char::from_u32(c));
        more.extend(pairs.filter(|&c| has(&runs, c)).flat_map(others));
    }
    runs.extend(more.into_iter().map(|c| (c, c)));
    tidy(runs)
}

fn named(name: &str) -> Option<Runs> {
    let set = Property::named(name)?;
    let char = |n| char::from_u32(n);
    let mut runs = Vec::new();
    for &(from, to) in set.ranges() {
        // The numbers of surrogates are no characters.
        let from = if (0xd800..0xe000).contains(&from) { 0xe000 } else { from };
        let last = if (0xd800..0xe000).contains(&(to - 1)) { 0xd7ff } else { to - 1 };
        if let (Some(lo), Some(hi)) = (char(from), char(last)) {
            if lo <= hi {
                runs.push((lo, hi));
            }
        }
    }
    Some(runs)
}

fn joined(names: &[&str]) -> Runs {
    tidy(names.iter().flat_map(|name| named(name).unwrap_or_default()).collect())
}

/// What `\d`, `\s`, and `\w` stand for.
pub(crate) fn kind(letter: char, bytes: bool) -> Runs {
    match (letter, bytes) {
        ('d', true) => vec![('0', '9')],
        ('s', true) => vec![('\t', '\r'), (' ', ' ')],
        ('w', true) => vec![('0', '9'), ('A', 'Z'), ('_', '_'), ('a', 'z')],
        ('d', _) => joined(&["nd"]),
        ('s', _) => joined(&["whitespace"]),
        _ => words().clone(),
    }
}
fn words() -> &'static Runs {
    static WORDS: OnceLock<Runs> = OnceLock::new();
    WORDS.get_or_init(|| joined(&["alphabetic", "m", "nd", "pc", "joinc"]))
}
pub fn in_word(c: char) -> bool {
    in_ascii_word(c) || !c.is_ascii() && has(words(), c)
}
pub(crate) fn in_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub(crate) fn ascii_class(name: &str) -> Option<Runs> {
    posix(name, 'a', false)?;
    let members = ('\0'..='\u{7f}').filter(|&c| posix(name, c, false) == Some(true));
    Some(tidy(members.map(|c| (c, c)).collect()))
}

/// The general categories by their long names.
const CATEGORIES: [(&str, &str); 45] = [
    ("casedletter", "lc"),
    ("closepunctuation", "pe"),
    ("combiningmark", "m"),
    ("connectorpunctuation", "pc"),
    ("control", "cc"),
    ("currencysymbol", "sc"),
    ("dashpunctuation", "pd"),
    ("decimalnumber", "nd"),
    ("digit", "nd"),
    ("enclosingmark", "me"),
    ("finalpunctuation", "pf"),
    ("format", "cf"),
    ("initialpunctuation", "pi"),
    ("letter", "l"),
    ("letternumber", "nl"),
    ("lineseparator", "zl"),
    ("lowercaseletter", "ll"),
    ("mark", "m"),
    ("mathsymbol", "sm"),
    ("modifierletter", "lm"),
    ("modifiersymbol", "sk"),
    ("nonspacingmark", "mn"),
    ("number", "n"),
    ("openpunctuation", "ps"),
    ("other", "c"),
    ("otherletter", "lo"),
    ("othernumber", "no"),
    ("otherpunctuation", "po"),
    ("othersymbol", "so"),
    ("paragraphseparator", "zp"),
    ("privateuse", "co"),
    ("punct", "p"),
    ("punctuation", "p"),
    ("separator", "z"),
    ("spaceseparator", "zs"),
    ("spacingmark", "mc"),
    ("surrogate", "cs"),
    ("symbol", "s"),
    ("titlecaseletter", "lt"),
    ("unassigned", "cn"),
    ("uppercaseletter", "lu"),
    // As they are, so that a name of another kind is not taken for one of these.
    ("lc", "lc"),
    ("sc", "sc"),
    ("cf", "cf"),
    ("cntrl", "cc"),
];

pub(crate) enum Unknown {
    Name,
    Value,
}

/// The set that a name between the braces of `\p{}` stands for.
pub(crate) fn property(text: &str) -> Result<Runs, Unknown> {
    let plain = |text: &str| -> String {
        let kept = text.chars().filter(|c| !matches!(c, ' ' | '_' | '-'));
        kept.flat_map(char::to_lowercase).collect()
    };
    let category = |name: &str| {
        let long = CATEGORIES.iter().find(|entry| entry.0 == name);
        match long {
            Some(entry) => named(entry.1),
            None if name == "any" || name == "ascii" => named(name),
            None if name == "assigned" => Some(not(&named("cn")?, false)),
            // Those of one or two letters.
            None if name.len() < 3 && name.is_ascii() => named(name),
            None => None,
        }
    };
    if let Some(at) = text.find([':', '=']) {
        let (name, value) = (&text[..at], plain(&text[at + 1..]));
        let (name, negate) = match name.strip_suffix('!') {
            Some(name) if text[at..].starts_with('=') => (name, true),
            _ => (name, false),
        };
        let set = match plain(name).as_str() {
            "gc" | "generalcategory" => category(&value),
            "sc" | "script" => named(&format!("sc:{value}")),
            "scx" | "scriptextensions" => named(&format!("scx:{value}")),
            "gcb" | "graphemeclusterbreak" => named(&format!("gcb:{value}")),
            _ => return Err(Unknown::Name),
        };
        let set = set.ok_or(Unknown::Value)?;
        return Ok(if negate { not(&set, false) } else { set });
    }
    let name = plain(text);
    let find = |name: &str| {
        category(name)
            .or_else(|| named(name))
            .or_else(|| named(&format!("sc:{name}")))
    };
    find(&name)
        .or_else(|| find(name.strip_prefix("is")?))
        .ok_or(Unknown::Name)
}
