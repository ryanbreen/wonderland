//! The domains that unrelated sites share, such as co.uk and github.io, by the public
//! suffix list that the system keeps. The list changes every week, so none is built in.
use crate::url::split;
use std::{collections::HashSet, fs, sync::OnceLock};

/// Where the package publicsuffix of Debian and its relatives has the list.
const LIST: &str = "/usr/share/publicsuffix/public_suffix_list.dat";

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
/// The best guess without a list: com alone, and the likes of co.uk and com.au.
fn common(domain: &[u8]) -> bool {
    const COMMON: [&[u8]; 15] = [
        b"ac", b"co", b"com", b"edu", b"go", b"gob", b"gov", b"ltd", b"me", b"mil", b"ne", b"net",
        b"or", b"org", b"plc",
    ];
    let (second, top) = split(domain, b'.');
    top.len() == 2 && COMMON.contains(&second) || top.is_empty()
}

fn has(rules: &Rules, domain: &[u8]) -> bool {
    let (_, parent) = split(domain, b'.');
    // A last label without a rule counts too, as if * were one.
    let any = parent.is_empty() || rules.contains(&[b"*.", parent].concat());
    rules.contains(domain) || any && !rules.contains(&[b"!", domain].concat())
}
/// Whether no one site can speak for this domain, which is in small letters. The first
/// question reads the list.
pub(crate) fn shared(domain: &[u8]) -> bool {
    static RULES: OnceLock<Option<Rules>> = OnceLock::new();
    // The root can be written out.
    let domain = domain.strip_suffix(b".").unwrap_or(domain);
    match RULES.get_or_init(|| rules(&fs::read(LIST).ok()?)) {
        Some(rules) => has(rules, domain),
        None => common(domain),
    }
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
