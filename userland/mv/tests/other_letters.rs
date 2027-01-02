//! A file system that takes `Case` and `case` for one name keeps the way it was written.
//! macOS has such a one for each user.
#![cfg(target_os = "macos")]
use std::{fs, path::Path, process::Command};

fn names(dir: &Path) -> Vec<String> {
    let names = fs::read_dir(dir).unwrap();
    let mut names: Vec<_> = names
        .map(|name| name.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_name_gets_other_letters() {
    let dir = std::env::temp_dir().join(format!("mv-letters-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("Readme"), b"text").unwrap();
    let insensitive = dir.join("README").exists();
    fs::create_dir(dir.join("Notes")).unwrap();
    fs::write(dir.join("Notes/page"), b"page").unwrap();
    fs::write(dir.join("e\u{301}t"), b"").unwrap();
    let run = |args: &[&str]| {
        let mut mv = Command::new(env!("CARGO_BIN_EXE_mv"));
        mv.current_dir(&dir).args(args).output().unwrap()
    };
    let moved = [
        run(&["-v", "Readme", "README"]),
        run(&["-i", "Notes", "notes"]),
        run(&["e\u{301}t", "\u{c9}t"]),
    ];
    // Two hard links are two names, and mv refuses to take one for the other.
    fs::hard_link(dir.join("README"), dir.join("Other")).unwrap();
    let linked = run(&["README", "Other"]);
    let (names, page) = (names(&dir), fs::read(dir.join("notes/page")));
    fs::remove_dir_all(&dir).unwrap();
    if !insensitive {
        return;
    }
    for moved in &moved {
        assert!(moved.status.success(), "{moved:?}");
    }
    assert_eq!(moved[0].stdout, b"renamed 'Readme' -> 'README'\n");
    assert!(!linked.status.success());
    assert_eq!(names, ["Other", "README", "notes", "\u{c9}t"]);
    assert_eq!(page.unwrap(), b"page");
}
