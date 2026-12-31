use super::*;

#[test]
fn help_lists_every_option() {
    assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
    let table: Vec<_> = OPTIONS.iter().chain(systemd::MORE).copied().collect();
    let missing = bu_opt::unlisted(&table, systemd::help::HELP);
    assert_eq!(missing, Vec::<String>::new());
}

#[test]
fn names_of_units_are_names() {
    for (word, name) in [
        ("web", "web.service"),
        ("web.service", "web.service"),
        ("web.timer", "web.timer"),
        ("target", "target.service"),
        ("../web", "../web.service"),
        ("a\x1b[2Jb", "a\\033[2Jb.service"),
    ] {
        assert_eq!(unit(word), name);
    }
}
