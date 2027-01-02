//! What ln does not replace: a hard link that it just made, and a file that a link leads to.
use std::{fs, process::Command};

#[test]
fn files_stay() {
    let dir = std::env::temp_dir().join(format!("ln-keeps-{}", std::process::id()));
    for name in ["a", "b", "out"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    for name in ["a/f", "b/f", "f", "f~"] {
        fs::write(dir.join(name), name).unwrap();
    }
    let fails = |args: &[&str]| {
        let mut ln = Command::new(env!("CARGO_BIN_EXE_ln"));
        let done = ln.current_dir(&dir).args(args).output().unwrap();
        assert!(!done.status.success(), "{args:?}: {done:?}");
    };
    fails(&["-df", "a/f", "b/f", "out"]);
    assert_eq!(fs::read(dir.join("out/f")).unwrap(), b"a/f");
    // The backup would take the place of the file at the end of the way.
    std::os::unix::fs::symlink("f~", dir.join("alias")).unwrap();
    fails(&["-s", "--backup=simple", "alias", "f"]);
    assert_eq!(fs::read(dir.join("alias")).unwrap(), b"f~");
    fs::remove_dir_all(dir).unwrap();
}
