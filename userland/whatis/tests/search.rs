#[path = "../../crates/bu-man/tests/host/mod.rs"]
mod host;
use host::Host;

const BIN: &str = env!("CARGO_BIN_EXE_whatis");

#[test]
fn conventions() {
    let host = Host::new("whatis");
    host.conventions(BIN, "whatis");
    let nothing = (1, "whatis what?\n".to_owned(), String::new());
    assert_eq!(host.run(BIN, &[]), nothing);
}

#[test]
fn translations_come_first() {
    let host = Host::new("whatis-locale");
    host.file("m/whatis", "a\t1\ta page\nb\t1\tanother page\n")
        .file("m/de/whatis", "a\t1\teine Seite\n");
    let list = |variables: &[(&str, &str)], args: &[&str]| {
        let variables = [&[("MANPATH", "m")], variables].concat();
        host.with(BIN, args, &variables, b"").1
    };
    let german = "a (1)                - eine Seite\n";
    let other = "b (1)                - another page\n";
    let language = [("LC_ALL", ""), ("LANG", "de_AT.UTF-8")];
    assert_eq!(list(&language, &["a", "b"]), format!("{german}{other}"));
    assert_eq!(list(&[], &["-L", "de", "a"]), german);
    assert_eq!(list(&[], &["a"]), "a (1)                - a page\n");
}

#[test]
fn a_translation_has_its_place_in_the_mapped_cache() {
    let host = Host::new("whatis-mapped");
    let (pages, cache) = (host.path("m"), host.path("cache"));
    host.directory("m/fr/man1")
        .file("config", format!("MANDB_MAP {pages} {cache}\n"))
        .file(
            "cache/fr/index.db",
            "wonderland-man-index 1\n\
             E\tbonjour\t1\t1\t1700000000\t0\tA\t\t\t\tsaluer\n",
        );
    let args = ["-C", "config", "-L", "fr", "bonjour"];
    assert_eq!(
        host.with(BIN, &args, &[("MANPATH", &pages)], b""),
        (
            0,
            "bonjour (1)          - saluer\n".to_owned(),
            String::new()
        )
    );
}

/// As Debian's man lists them: by name, and one of several sections before a
/// longer name.
#[test]
fn sections_of_a_name_stay_together() {
    let host = Host::new("whatis-order");
    host.file("m/whatis", "foobar\t1\tb\nfoo\t5\tc\nfoo\t1\ta\n");
    let list = host.run(BIN, &["-M", "m", "-r", "^foo"]).1;
    let names: Vec<_> = list.lines().map(|line| &line[..10]).collect();
    assert_eq!(names, ["foo (1)   ", "foo (5)   ", "foobar (1)"]);
}
