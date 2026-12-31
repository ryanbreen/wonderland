#[path = "../../crates/bu-man/tests/host/mod.rs"]
mod host;
use host::Host;

const BIN: &str = env!("CARGO_BIN_EXE_nroff");

/// bcapture does not record usage text, and nroff's is not like the other
/// commands'.
#[test]
fn conventions() {
    let host = Host::new("nroff");
    let (status, help, _) = host.run(BIN, &["--help"]);
    assert!(status == 0 && help.starts_with("usage: nroff "));
    for option in ["-v", "--version"] {
        let (status, version, _) = host.run(BIN, &[option]);
        assert!(status == 0 && version.starts_with("nroff (Wonderland) "));
    }
    for (args, message) in [
        (["-Z"], "invalid option '-Z'"),
        (["-T"], "option '-T' requires an argument"),
        (["-ox"], "invalid page list 'x'"),
    ] {
        let (status, out, err) = host.run(BIN, &args);
        assert_eq!((status, out.as_str()), (2, ""));
        assert!(
            err.starts_with(&format!("nroff: usage error: {message}\n")),
            "{err}"
        );
    }
}

/// The reference puts its own PATH before the command it shows.
#[test]
fn equivalent_command() {
    let host = Host::new("nroff-equivalent");
    let args = ["-V", "-man", "-c", "-h", "-rLL=60n", "-d", "x=y", "a", "b"];
    let line = "groff -Tutf8 -mtty-char -man -c -P-c -P-h -rLL=60n -d x=y a b\n";
    assert_eq!(host.run(BIN, &args), (0, line.to_owned(), String::new()));
}

#[test]
fn a_picture_needs_no_other_program() {
    let host = Host::new("nroff-pic");
    host.file("picture", ".PS\nbox \"a\"\n.PE\n");
    let variables = [("PATH", "/nonexistent")];
    let (status, out, err) = host.with(BIN, &["-p", "picture"], &variables, b"");
    assert_eq!((status, err.as_str()), (0, ""));
    assert!(
        out.starts_with("┌──────┐\n│      │\n│  a   │\n└──────┘\n"),
        "{out}"
    );
}

/// The reference has the same status. What it makes of the picture is its own.
#[test]
fn a_picture_that_fails_is_in_the_status() {
    let host = Host::new("nroff-pic-wrong");
    host.file("picture", "before\n.PS\nbox wid 1/0\n.PE\nbehind\n");
    let (status, out, err) = host.run(BIN, &["-p", "picture"]);
    assert!(status == 1 && err.contains("picture:4:"), "{status} {err}");
    assert!(out.contains("before") && out.contains("behind"), "{out}");
}

/// The reference shows the letters as escapes, and lets text overlap a wide character.
#[test]
fn letters_of_another_encoding() {
    let host = Host::new("nroff-letters");
    host.file("text", "界A界B\n.br\ncafé\n.eo\ncafé\n");
    let (status, out, err) = host.run(BIN, &["-k", "-p", "text"]);
    assert_eq!((status, err.as_str()), (0, ""));
    assert!(out.starts_with("界A界B\ncafé café\n"), "{out}");
}

/// The lines of a macro are not those of the file that calls it, so the table has
/// more of them than were read there. The reference's tbl makes a message of its own.
#[test]
fn a_table_in_a_macro_of_another_file() {
    let host = Host::new("nroff-table-macro");
    let table = ".de TT\n.TS\nl l.\na\tb\nT{\nc text\nT}\td\ne\tf\n.TE\n..\n";
    host.file("macros", table).file("page", ".TT\n");
    let (status, out, err) = host.run(BIN, &["-t", "macros", "page"]);
    assert_eq!((status, err.as_str()), (0, ""));
    assert!(
        out.starts_with("a        b\nc text   d\ne        f\n"),
        "{out}"
    );
}

/// What the reference does otherwise, or its driver does not tell.
#[test]
fn refusals() {
    let host = Host::new("nroff-refusals");
    let (_, out, err) = host.with(
        BIN,
        &[],
        &[],
        b"before\n.sy touch made\n.open s made\nafter\n",
    );
    assert!(out.starts_with("before after\n"), "{out}");
    assert_eq!(
        err.matches("is not allowed in safer mode").count(),
        2,
        "{err}"
    );
    assert!(!host.exists("made"));
    // No control character reaches the terminal, whatever the device.
    let (_, out, err) = host.with(BIN, &["-Tutf8"], &[], b"a\x1b]0;b\x07\x7fc\n");
    assert!(out.starts_with("a]0;bc\n"), "{out:?}");
    assert_eq!(err.matches("not defined").count(), 2, "{err}");
    // Nor does one that a document puts into a message. The first is no
    // character of the input, and is left out as the reference does.
    let (_, _, err) = host.with(BIN, &[], &[], b"a\n.tm b\x9b1m\x07\n");
    assert_eq!(err, "b1m\\[u0007]\n");
    // A manual page may be anyone's, and this file has no end.
    let page = b".TH A 1\n.SH B\nc\n.so /dev/zero\nd\n";
    let (_, out, err) = host.with(BIN, &["-man"], &[], page);
    assert!(out.contains("c d\n"), "{out}");
    assert!(
        err.ends_with("can't open '/dev/zero': not a regular file\n"),
        "{err}"
    );
}

/// The reference's messages take two lines, and the first of these makes its
/// driver fail.
#[test]
fn tables_without_data_are_left_out() {
    let host = Host::new("nroff-tables");
    for table in ["l.", "box;\nl l.", "|.\nx", "l.\n.sp"] {
        for (before, after) in [("", ""), ("a\n", "b\n")] {
            let text = format!("{before}.TS\n{table}\n.TE\n{after}");
            let (status, out, err) = host.with(BIN, &["-t"], &[], text.as_bytes());
            let words: Vec<_> = out.split_whitespace().collect();
            assert_eq!(status, 0, "{table}: {err}");
            assert_eq!(words.join(" "), if after.is_empty() { "" } else { "a b" });
            assert!(
                err.ends_with("; giving up on this table\n"),
                "{table}: {err}"
            );
        }
    }
    // Widths past any page take no more memory than a wide one.
    let wide = b".TS\nlw(900000000000)99999999999999999999 l.\n_\n.sp 900000000000\na\tb\n.TE\n";
    let (status, out, _) = host.with(BIN, &["-t"], &[], wide);
    assert!(status == 0 && out.len() < 1 << 20, "{}", out.len());
}

/// bcapture: a declaration on the second line counts after a comment.
#[test]
fn a_declared_character_set() {
    let host = Host::new("nroff-declared");
    let declared = b".\\\" -*- coding: ISO-8859-2 -*-\n\xa1\n";
    for (first, letter) in [
        ("", "\u{104}"),
        (".\\\" note\n", "\u{104}"),
        ("text\n", "text \u{a1}"),
        (".\\\" a\n.\\\" b\n", "\u{a1}"),
    ] {
        let page = [first.as_bytes(), declared].concat();
        let (_, out, _) = host.with(BIN, &["-k", "-Tutf8"], &[], &page);
        assert_eq!(out.lines().next(), Some(letter), "{first}");
    }
}
