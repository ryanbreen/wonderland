#[path = "../../crates/bu-man/tests/host/mod.rs"]
mod host;
use host::Host;

use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

const BIN: &str = env!("CARGO_BIN_EXE_catman");
const INDEX: &str = "wonderland-man-index 1\n\
    E\ta\t1\t1\t1700000000\t0\tA\t\t\t\tone\n\
    E\tb\t5\t5\t1700000000\t0\tA\t\t\t\ttwo\n";

fn sample(test: &str) -> Host {
    let host = Host::new(test);
    let text = |name: &str| format!(".TH {name} 1\n.SH NAME\n{name} \\- caf\\('e\n");
    host.file("m/man1/a.1", text("a"))
        .file("m/man5/b.5", text("b"))
        .file("m/index.db", INDEX)
        .touch("m/man1/a.1", 1_700_000_000);
    host
}

fn text(host: &Host, file: &str) -> String {
    let text = bu_man::page::decompress(&host.read(file)[..], Some("gz")).unwrap();
    String::from_utf8(text).unwrap()
}

#[test]
fn conventions() {
    Host::new("catman").conventions(BIN, "catman");
}

#[test]
fn formatted_pages_keep_their_source_time() {
    let host = sample("catman-text");
    assert_eq!(host.run(BIN, &["-M", "m", "1"]).0, 0);
    let formatted = text(&host, "m/cat1/a.1.gz");
    assert!(
        formatted.contains("\nN\u{8}NA\u{8}AM\u{8}ME\u{8}E\n       a - caf\u{e9}\n"),
        "{formatted}"
    );
    let time = fs::metadata(host.path("m/cat1/a.1.gz")).unwrap().mtime();
    assert_eq!(time, 1_700_000_000);
    assert!(!host.exists("m/cat5"));
    // As old as its source, a page is left alone. A newer source replaces it.
    host.file("m/cat1/a.1.gz", "kept")
        .touch("m/cat1/a.1.gz", 1_700_000_000);
    host.run(BIN, &["-M", "m", "1"]);
    assert_eq!(host.read("m/cat1/a.1.gz"), b"kept");
    host.touch("m/man1/a.1", 1_700_000_050);
    host.run(BIN, &["-M", "m", "1"]);
    assert_eq!(text(&host, "m/cat1/a.1.gz"), formatted);
}

#[test]
fn tables_and_mdoc_pages_are_formatted() {
    let host = sample("catman-tables");
    let table = ".TH A 1\n.SH NAME\na \\- one\n.PP\n.TS\ntab(@);\nl l.\nleft@right\n.TE\n";
    host.file("m/man1/a.1", table).file(
        "m/man5/b.5",
        ".Dd May 1, 2026\n.Dt B 5\n.Os\n.Sh NAME\n.Nm b\n.Nd two\n",
    );
    assert_eq!(host.run(BIN, &["-M", "m"]).0, 0);
    let formatted = text(&host, "m/cat1/a.1.gz");
    assert!(formatted.contains("\n       left   right\n"), "{formatted}");
    assert!(text(&host, "m/cat5/b.5.gz").contains(" \u{2014} two\n"));
}

/// The original says that it cannot open such a file, and leaves it out.
#[test]
fn a_page_can_include_a_file_of_another_hierarchy() {
    let host = sample("catman-included");
    let page = ".TH A 1\n.SH NAME\na \\- one\n.SH D\n.so man1/common.1\n";
    host.file("m/man1/a.1", page)
        .file("n/man1/common.1", "from the other one\n")
        .file("n/index.db", "wonderland-man-index 1\n");
    let (status, _, problems) = host.run(BIN, &["-M", "m:n", "1"]);
    assert_eq!((status, &*problems), (0, ""));
    let formatted = text(&host, "m/cat1/a.1.gz");
    assert!(formatted.contains("       from the other one\n"));
}

/// A formatted page is for everybody, so it has nothing that only catman may read.
#[test]
fn a_link_out_of_the_hierarchies_is_left_out() {
    let host = sample("catman-link");
    let index = INDEX.replace("\tb\t5\t5\t", "\tb\t1\t1\t");
    host.file("m/index.db", index)
        .file("secret", ".TH A 1\n.SH NAME\nsecret \\- text\n")
        .file("m/man5/real.5", ".TH B 1\n.SH NAME\nb \\- two\n");
    fs::remove_file(host.path("m/man1/a.1")).unwrap();
    for (to, name) in [("../../secret", "a.1"), ("../man5/real.5", "b.1")] {
        std::os::unix::fs::symlink(to, host.path(&format!("m/man1/{name}"))).unwrap();
    }
    let (status, _, problems) = host.run(BIN, &["-M", "m", "1"]);
    assert_eq!((status, &*problems), (0, ""));
    assert!(!host.exists("m/cat1/a.1.gz"));
    assert!(text(&host, "m/cat1/b.1.gz").contains("b - two\n"));
}

/// The same for a page that not everybody may read, and for one that includes such a file.
#[test]
fn a_page_that_not_everybody_may_read_is_left_out() {
    let host = sample("catman-private");
    let page = |name: &str| format!(".TH A 1\n.SH NAME\na \\- one\n.SH D\n.so {name}\n");
    let index: String = ["a", "b", "c", "d", "e"]
        .map(|name| format!("E\t{name}\t1\t1\t1700000000\t0\tA\t\t\t\tone\n"))
        .concat();
    host.file("m/index.db", format!("wonderland-man-index 1\n{index}"))
        .file("m/man1/a.1", page("man1/part"))
        .file("m/man1/b.1", page("man1/secret"))
        .file("m/man1/c.1", page("man7/part"))
        .file("m/man1/d.1", page("man1/part"))
        .file(
            "m/man1/e.1",
            format!("{}.cf man1/secret\n", page("man1/part")),
        )
        .file("m/man1/part", "a part\n")
        .file("m/man1/secret", "SECRET\n")
        .file("m/man7/part", "SECRET\n");
    for (name, mode) in [("man1/secret", 0o640), ("man7", 0o750), ("man1/d.1", 0o600)] {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(host.path(&format!("m/{name}")), mode).unwrap();
    }
    let (status, _, problems) = host.run(BIN, &["-M", "m", "1"]);
    assert_eq!(status, 0);
    let why = "catman: can't open man1/secret: not everybody may read it\n";
    assert!(problems.starts_with(why), "{problems}");
    assert!(text(&host, "m/cat1/a.1.gz").contains("a part\n"));
    for name in ["b", "c", "d", "e"] {
        assert!(!host.exists(&format!("m/cat1/{name}.1.gz")), "{name}");
    }
}

/// man takes the tree that a page is in for its hierarchy, and catman does not.
#[test]
fn only_the_hierarchies_count_and_not_the_place_of_a_page() {
    let host = sample("catman-place");
    let page = ".TH A 1\n.SH NAME\na \\- one\n.SH D\n.so man1/part\nlast\n";
    host.file("n/man1/a.1", page)
        .file("n/man1/part", "a part\n");
    fs::remove_file(host.path("m/man1/a.1")).unwrap();
    std::os::unix::fs::symlink("../../n/man1/a.1", host.path("m/man1/a.1")).unwrap();
    assert_eq!(host.run(BIN, &["-M", "m", "1"]).0, 0);
    assert!(!host.exists("m/cat1/a.1.gz"));
    host.file("n/index.db", "wonderland-man-index 1\n");
    assert_eq!(host.run(BIN, &["-M", "m:n", "1"]).0, 0);
    assert!(text(&host, "m/cat1/a.1.gz").contains("a part last\n"));
}

#[test]
fn variables_choose_what_to_format() {
    let host = sample("catman-variables");
    let variables = [("MANPATH", "m"), ("MANSECT", "7:5")];
    assert_eq!(host.with(BIN, &[], &variables, b"").0, 0);
    assert!(host.exists("m/cat5/b.5.gz") && !host.exists("m/cat1"));
}

/// The reference ends with 0 after either message.
#[test]
fn problems() {
    let host = sample("catman-problems");
    fs::remove_file(host.path("m/index.db")).unwrap();
    let path = host.path("m");
    let err = format!("catman: cannot read database {path}/index.db: No such file or directory\n");
    assert_eq!(host.run(BIN, &["-M", "m"]), (0, String::new(), err));
    host.file("m/index.db", INDEX).directory("m/cat1");
    fs::set_permissions(host.path("m/cat1"), fs::Permissions::from_mode(0o555)).unwrap();
    // Permissions do not stop the superuser.
    if fs::write(host.path("m/cat1/trial"), "").is_err() {
        let err = format!("catman: cannot write within {path}/cat1: Permission denied\n");
        assert_eq!(host.run(BIN, &["-M", "m", "1"]), (1, String::new(), err));
    }
    fs::set_permissions(host.path("m/cat1"), fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_page_that_fails_keeps_its_last_text() {
    let host = sample("catman-failed");
    for bad in [".ab stop here\n", ".so man1/a.1\n"] {
        host.file("m/man1/a.1", ".SH NAME\na \\- one\n".to_owned() + bad)
            .file("m/cat1/a.1.gz", "kept")
            .touch("m/cat1/a.1.gz", 1_600_000_000);
        let (status, _, err) = host.run(BIN, &["-M", "m", "1", "5"]);
        assert_eq!(status, 3);
        assert!(err.contains("catman: cannot format a: "), "{err}");
        assert_eq!(host.read("m/cat1/a.1.gz"), b"kept");
        // The others are still formatted.
        assert!(host.exists("m/cat5/b.5.gz"));
    }
}
