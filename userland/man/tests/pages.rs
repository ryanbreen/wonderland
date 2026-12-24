//! Pages that man refuses, and pages that stand for another page.
use std::{env, fs, path::PathBuf, process::Command, process::Output};

const MDOC: &str = ".\\\" A comment\n.Dd December 1, 2026\n.Dt LS 1\n.Os\n.Sh NAME\n.Nm ls\n";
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

fn refusal(tree: &Tree, file: &str) -> String {
    format!(
        "man: {}: this page uses the mdoc(7) macros, which Wonderland's man cannot format; \
         the system's own man, such as /usr/bin/man, can\n",
        tree.0.join(file).display()
    )
}

#[test]
fn an_mdoc_page_is_refused() {
    let tree = Tree::new(
        "mdoc",
        &[
            ("man1/ls.1", MDOC),
            ("man8/ls.8", MAN),
            ("man1/dir.1", ".so man1/ls.1\n"),
        ],
    );
    let out = tree.man(&["ls"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        refusal(&tree, "man1/ls.1")
    );
    // With -a the pages that man can format still appear.
    let out = tree.man(&["-a", "ls"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("list files"));
    // A page that only names another is judged by what it names.
    let out = tree.man(&["dir"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        refusal(&tree, "man1/dir.1")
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
