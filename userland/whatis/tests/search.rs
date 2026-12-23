#[path = "../../crates/bu-man/tests/host/mod.rs"]
mod host;
use host::Host;

const BIN: &str = env!("CARGO_BIN_EXE_whatis");

#[test]
fn conventions() {
    let host = Host::new("whatis");
    host.conventions(BIN, "whatis");
    let nothing = (1, String::new(), "whatis what?\n".to_owned());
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
