//! What the suite cannot hold: Wonderland's own words, and the places where it
//! follows the manual and the reference does not (suite/README.md).
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

const TEA: &str =
    "This is tea.info.\n\n\x1f\nFile: tea.info,  Node: Top,  Next: Water,  Up: (dir)\n\n\
    Tea\n\n* Menu:\n\n* Water::\n* Index::\n\n\
    \x1f\nFile: tea.info,  Node: Water,  Next: Index,  Prev: Top,  Up: Top\n\nBoil it.\n\n\
    \x1f\nFile: tea.info,  Node: Index,  Prev: Water,  Up: Top\n\n\0\x08[index\0\x08]\n* Menu:\n\n\
    * kettle:      Water.   (line 3)\n\n";
const DIR: &str = "Kitchen manuals.\n\n\x1f\nFile: dir,\tNode: Top\n\n* Menu:\n\nKitchen\n\
    * Tea: (tea).     How to make tea.\n";

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("info-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("info")).unwrap();
        fs::write(path.join("info/tea.info"), TEA).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_info"))
            .args(args)
            .current_dir(&self.0)
            .env("INFOPATH", "info")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn help_and_version() {
    let dir = Dir::new("help");
    let help = dir.run(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(text(&help.stdout).starts_with("Usage: info [OPTION]... [WORD]...\n"));
    assert_eq!(help.stdout, dir.run(&["-h"]).stdout);
    let version = dir.run(&["--version"]);
    let first = format!("info (Wonderland) {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(text(&version.stdout).lines().next(), Some(first.as_str()));
}

#[test]
fn a_wrong_option_is_an_error() {
    let dir = Dir::new("option");
    for args in [&["--nosuch"][..], &["-f"], &["--where=x"]] {
        let run = dir.run(args);
        assert_eq!((run.status.code(), text(&run.stdout)), (Some(1), ""));
        assert!(text(&run.stderr).starts_with("info: "), "{args:?}");
    }
}

#[test]
fn no_directory_file_is_an_error() {
    // The reference prints nothing, with status 0.
    let dir = Dir::new("directory");
    let run = dir.run(&[]);
    assert_eq!((run.status.code(), text(&run.stdout)), (Some(1), ""));
    assert_eq!(
        text(&run.stderr),
        "info: No 'dir' file with a menu of manuals was found\n"
    );
    // A manual is found by the name of its file all the same.
    assert_eq!(dir.run(&["tea"]).status.code(), Some(0));
}

#[test]
fn index_search_prints_the_node() {
    // The reference prints the top node, and all below it.
    let dir = Dir::new("index");
    let run = dir.run(&["--index-search=KETT", "tea"]);
    assert_eq!((run.status.code(), text(&run.stderr)), (Some(0), ""));
    assert!(text(&run.stdout).starts_with("File: tea.info,  Node: Water,"));
    assert!(!text(&run.stdout).contains("Node: Top"));
    let run = dir.run(&["--index-search=pan", "tea"]);
    assert_eq!(run.status.code(), Some(1));
    assert_eq!(
        text(&run.stderr),
        "info: No index entries containing 'pan'\n"
    );
}

#[test]
fn all_where_names_each_file_once() {
    let dir = Dir::new("where");
    fs::write(dir.0.join("info/dir"), DIR).unwrap();
    fs::create_dir(dir.0.join("more")).unwrap();
    fs::write(dir.0.join("more/tea.info"), TEA).unwrap();
    let run = dir.run(&["-a", "-w", "-d", "more", "tea"]);
    assert_eq!(text(&run.stdout), "./more/tea.info\n./info/tea.info\n");
}

#[test]
fn a_damaged_manual_is_an_error() {
    let dir = Dir::new("damaged");
    for (name, start) in [
        ("a.info.gz", &b"\x1f\x8b\x08\0\0\0\0\0\0\x03\xff\xff"[..]),
        ("b.info.bz2", b"BZh9damaged"),
        ("c.info.xz", b"\xfd7zXZ\0damaged"),
        ("d.info", b"no nodes here\n"),
    ] {
        fs::write(dir.0.join("info").join(name), start).unwrap();
        let run = dir.run(&["-f", &name[..1]]);
        assert_eq!(
            (run.status.code(), text(&run.stdout)),
            (Some(1), ""),
            "{name}"
        );
        assert!(text(&run.stderr).starts_with("info: "), "{name}");
    }
}
