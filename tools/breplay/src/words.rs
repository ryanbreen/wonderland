//! ip(8) takes commands and keywords as plain words after an object. The
//! inventory names each with its object, as in `@route-via`.
use std::collections::BTreeSet;

const COMMANDS: &str =
    " show add change replace del delete set save flush restore showdump get append property help ";
/// Each object, and its keywords that stand alone. The others take a value.
const OBJECTS: [(&str, &str); 4] = [
    (
        "addr",
        " up nomaster home mngtmpaddr nodad optimistic noprefixroute autojoin temporary secondary \
         primary tentative deprecated dadfailed dynamic permanent ",
    ),
    ("link", " up down nomaster novrf "),
    ("route", " onlink pervasive nexthop connected fibmatch "),
    (
        "neigh",
        " proxy router use managed extern-learn extern-valid nomaster ",
    ),
];

/// The forms that one command line uses. The value of a keyword is never one,
/// so that `label up` does not count as `up`.
fn line(forms: &[&'static str], argv: &[&str], found: &mut BTreeSet<&'static str>) {
    let mut words = argv.iter().copied();
    let object = loop {
        match words.next() {
            Some("-f" | "-family" | "-l" | "-loops" | "-n" | "-netns" | "-rc" | "-rcvbuf") => {
                words.next();
            }
            Some(w) if w.starts_with('-') => (),
            Some(w) => break w,
            None => return,
        }
    };
    let Some((object, alone)) = OBJECTS.iter().find(|o| o.0 == object) else {
        return;
    };
    let mut first = true;
    while let Some(word) = words.next() {
        // -deprecated selects the addresses without that flag.
        let name = word.strip_prefix('-').unwrap_or(word).replace('_', "-");
        let has = |list: &str| list.contains(&format!(" {name} "));
        let form = forms.iter().find(|f| {
            f.strip_prefix('@')
                .and_then(|f| f.strip_prefix(object)?.strip_prefix('-'))
                .is_some_and(|f| f == name)
        });
        let command = has(COMMANDS);
        // Only the first word is a command, as in `property add`.
        if first || !command {
            found.extend(form)
        }
        if !command && !has(alone) && form.is_some() {
            words.next();
        }
        first = false
    }
}

/// The forms of a case, whose standard input is `batch`. Every line of a
/// batch that succeeds is a command line that ran.
pub fn ip(forms: &[&'static str], argv: &[&str], batch: &str) -> BTreeSet<&'static str> {
    let mut found = BTreeSet::new();
    line(forms, argv, &mut found);
    if argv.ends_with(&["-b", "-"]) {
        for text in batch.lines() {
            line(
                forms,
                &text.split_ascii_whitespace().collect::<Vec<_>>(),
                &mut found,
            )
        }
    }
    found
}

#[test]
fn values_are_not_keywords() {
    let forms = [
        "@addr-add",
        "@addr-label",
        "@addr-up",
        "@addr-deprecated",
        "@link-add",
        "@link-property",
        "@link-dev",
        "@link-gso-max-size",
    ];
    let ip = |text: &str, batch| {
        ip(&forms, &text.split(' ').collect::<Vec<_>>(), batch)
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ip("-4 addr add 127.0.0.2/8 label up", ""),
        ["@addr-add", "@addr-label"]
    );
    assert_eq!(
        ip("addr show up -deprecated", ""),
        ["@addr-deprecated", "@addr-up"]
    );
    assert_eq!(
        ip("link property add dev add", ""),
        ["@link-dev", "@link-property"]
    );
    assert_eq!(ip("-f link rule add dev lo", "link add"), [""; 0]);
    assert_eq!(
        ip("-b -", "link add gso_max_size 1\naddr add x"),
        ["@addr-add", "@link-add", "@link-gso-max-size"]
    );
}
