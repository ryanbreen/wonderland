//! What the captured cases cannot show, and pages that stand for another page.
use std::{env, fs, path::PathBuf, process::Command, process::Output};

const MDOC: &str = ".Dd December 1, 2026\n.Dt LS 1\n.Os\n.Sh NAME\n.Nm ls\n.Nd list files\n";
const MAN: &str = ".TH LS 1\n.SH NAME\nls \\- list files\n";

/// A manual hierarchy that is removed afterward.
struct Tree(PathBuf);

impl Tree {
    fn new(name: &str, pages: &[(&str, &str)]) -> Tree {
        let root = env::temp_dir().join(format!("man-{name}-{}", std::process::id()));
        for (file, text) in pages {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        Tree(root)
    }

    fn man(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_man"))
            .args(args)
            .env("MANPATH", &self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn each_page_counts_in_the_status() {
    let tree = Tree::new(
        "status",
        &[
            ("man1/ls.1", MDOC),
            ("man8/ls.8", MAN),
            ("man1/empty.1", ""),
        ],
    );
    let out = tree.man(&["-a", "ls"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.matches("list files").count(), 2, "{text}");
    // A missing page does not hide a failure, in either order.
    for (names, status) in [
        (["ls", "nope"], 16),
        (["empty", "nope"], 3),
        (["nope", "empty"], 3),
    ] {
        assert_eq!(tree.man(&names).status.code(), Some(status), "{names:?}");
    }
}

/// The reference prints a page's whole path, so the suite cannot compare it.
#[test]
fn paths_are_absolute() {
    let tree = Tree::new("where", &[("man1/ls.1", MAN), ("man8/ls.8", MAN)]);
    let file = |name: &str| format!("{}\n", tree.0.join(name).display());
    let out = tree.man(&["-w", "-a", "ls"]);
    let expected = file("man1/ls.1") + &file("man8/ls.8");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    let out = Command::new(env!("CARGO_BIN_EXE_man"))
        .args(["-M", ".", "-w", "8", "ls"])
        .current_dir(&tree.0)
        .output()
        .unwrap();
    let shown = PathBuf::from(String::from_utf8(out.stdout).unwrap().trim_end());
    assert!(shown.is_absolute(), "{shown:?}");
    assert_eq!(
        shown.canonicalize().unwrap(),
        tree.0.join("man8/ls.8").canonicalize().unwrap()
    );
}

#[test]
fn control_characters_stay_out_of_the_text() {
    let page = ".TH X 1\n.SH NAME\nx \\- a\u{1b}]0;title\u{7}b\u{9b}31m\n";
    let tree = Tree::new("control", &[("man1/x.1", page)]);
    let out = tree.man(&["x"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        !text.contains(|c: char| c.is_control() && c != '\n'),
        "{text:?}"
    );
}

#[test]
fn a_page_shows_the_page_it_names() {
    let tree = Tree::new(
        "so",
        &[("man1/ls.1", MAN), ("man1/dir.1", ".so man1/ls.1\n")],
    );
    let (ls, dir) = (tree.man(&["ls"]), tree.man(&["dir"]));
    assert!(String::from_utf8_lossy(&ls.stdout).contains("list files"));
    assert_eq!(dir.stdout, ls.stdout);
    assert_eq!(dir.status.code(), Some(0));
    assert!(dir.stderr.is_empty());
}

#[test]
fn a_page_without_text_is_a_failure() {
    let tree = Tree::new(
        "blank",
        &[
            ("man1/empty.1", ""),
            ("man1/gone.1", ". so man1/missing.1\n"),
            (
                "man1/deep.1",
                ".TH DEEP 1\n.SH NAME\ndeep\n.so man1/deep.1\n",
            ),
            ("man1/ls.1", MAN),
        ],
    );
    for (page, reason) in [
        ("empty", "this page has no text to show"),
        ("gone", "this page has no text to show"),
        ("deep", "too many nested .so requests"),
    ] {
        // The pages after it still appear.
        let out = tree.man(&[page, "ls"]);
        assert_eq!(out.status.code(), Some(3), "{page}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("list files"));
        let err = String::from_utf8(out.stderr).unwrap();
        let file = tree.0.join(format!("man1/{page}.1"));
        assert!(
            err.ends_with(&format!("man: {}: {reason}\n", file.display())),
            "{err}"
        );
    }
}
