//! The domains that unrelated sites share, such as co.uk and github.io, by the public
//! suffix list of <https://publicsuffix.org/>: the one in data, or the system's if it is newer.
use crate::url::split;
use std::{collections::HashSet, fs, sync::OnceLock, time::SystemTime};

/// Where the package publicsuffix of Debian and its relatives has the list.
const LIST: &str = "/usr/share/publicsuffix/public_suffix_list.dat";

/// That file of Debian's publicsuffix 20250328.1952-0.1, unchanged. LICENSE-MPL-2.0.txt
/// beside it has its terms.
const OWN: &[u8] = include_bytes!("../data/public_suffix_list.dat");
/// When its text was made: March 28, 2025, 19:52 UTC.
const MADE: u64 = 1_743_191_520;

/// The rules, each as the list has it, with other letters spelled as DNS does.
type Rules = HashSet<Vec<u8>>;

/// The format that <https://publicsuffix.org/list/> describes: a rule is the first word of
/// a line, and a comment starts with two slashes.
fn rules(text: &[u8]) -> Option<Rules> {
    let words = text.split(|b| *b == b'\n').filter_map(|line| {
        let word = line.split(u8::is_ascii_whitespace).next()?;
        (!word.is_empty() && !word.starts_with(b"//")).then_some(word)
    });
    let rules: Rules = words
        .filter_map(|word| {
            let name = word.strip_prefix(b"!").or(word.strip_prefix(b"*."));
            let name = name.unwrap_or(word);
            let start = &word[..word.len() - name.len()];
            Some([start, &bu_idn::ascii(name)?.to_ascii_lowercase()].concat())
        })
        .collect();
    (!rules.is_empty()).then_some(rules)
}
/// Whether a list was made after ours, by the line that newer ones have, such as
/// "// VERSION: 2025-09-01_08-15-00_UTC", or else by the time of its file.
fn newer(text: &[u8], modified: Option<SystemTime>) -> bool {
    let line = text
        .split(|b| *b == b'\n')
        .take(20)
        .find_map(|line| line.strip_prefix(b"// VERSION: "));
    match line {
        // Dates in this form sort as text does.
        Some(version) => version > b"2025-03-28_19-52-00".as_slice(),
        None => modified
            .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
            .is_some_and(|at| at.as_secs() > MADE),
    }
}
/// The rules of the system's list if it is newer, and otherwise ours.
fn load() -> Rules {
    let modified = fs::metadata(LIST).and_then(|file| file.modified()).ok();
    fs::read(LIST)
        .ok()
        .filter(|text| newer(text, modified))
        .and_then(|text| rules(&text))
        .unwrap_or_else(|| rules(OWN).unwrap_or_default())
}

fn has(rules: &Rules, domain: &[u8]) -> bool {
    let (_, parent) = split(domain, b'.');
    // A last label without a rule counts too, as if * were one.
    let any = parent.is_empty() || rules.contains(&[b"*.", parent].concat());
    rules.contains(domain) || any && !rules.contains(&[b"!", domain].concat())
}
/// Whether no one site can speak for this domain, which is in small letters. The first
/// question reads the list, so a run without such a cookie does not.
pub(crate) fn shared(domain: &[u8]) -> bool {
    static RULES: OnceLock<Rules> = OnceLock::new();
    // The root can be written out.
    let domain = domain.strip_suffix(b".").unwrap_or(domain);
    has(RULES.get_or_init(load), domain)
}

#[test]
fn a_domain_goes_by_the_rules_of_the_list() {
    let list =
        "// a remark\n\ncom\nuk and more\r\nco.uk\ngithub.io\n*.ck\n!www.ck\n\u{516c}\u{53f8}.cn\n";
    let rules = rules(list.as_bytes()).unwrap();
    for (domain, shared) in [
        ("com", true),
        ("site.com", false),
        ("uk", true),
        ("co.uk", true),
        ("site.co.uk", false),
        ("github.io", true),
        ("me.github.io", false),
        ("any.ck", true),
        ("site.any.ck", false),
        ("www.ck", false),
        ("xn--55qx5d.cn", true),
        ("unlisted", true),
        ("co.unlisted", false),
    ] {
        assert_eq!(has(&rules, domain.as_bytes()), shared, "{domain}");
    }
}
#[test]
fn a_newer_list_of_the_system_takes_the_place_of_ours() {
    use std::time::Duration;
    let at = |seconds| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
    let dated = |date: &str| format!("// a remark\n\n// VERSION: {date}_UTC\ncom\n");
    assert!(newer(b"com\n", at(MADE + 60)));
    assert!(!newer(b"com\n", at(MADE)));
    assert!(!newer(b"com\n", None));
    // The line in the list says more than the time of a copy.
    assert!(newer(dated("2025-04-01_00-00-00").as_bytes(), at(0)));
    assert!(!newer(
        dated("2024-12-31_23-59-59").as_bytes(),
        at(MADE + 60)
    ));
}
#[test]
fn our_own_list_has_the_domains_that_sites_share() {
    let own = rules(OWN).unwrap();
    for (domain, shared) in [
        ("github.io", true),
        ("co.uk", true),
        ("pages.dev", true),
        ("xn--55qx5d.cn", true),
        ("example.com", false),
        ("bbc.co.uk", false),
    ] {
        assert_eq!(has(&own, domain.as_bytes()), shared, "{domain}");
    }
}
