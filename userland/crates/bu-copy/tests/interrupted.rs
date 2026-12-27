//! A signal that ends a move to another file system leaves the source, and nothing of the copy.
use bu_copy::{Engine, Options};
use bu_sys::{
    handlers::caught,
    signal::{kill, sigaction, Sigaction, SIGALRM},
};
use std::fs;

#[test]
fn a_signal_removes_what_a_move_has_copied() {
    let dir = std::env::temp_dir().join(format!("bu-copy-signal-{}", std::process::id()));
    let (source, dest) = (dir.join("source"), dir.join("dest"));
    fs::create_dir_all(source.join("inner")).unwrap();
    for name in ["a", "b", "inner/c"] {
        fs::write(source.join(name), name).unwrap();
    }
    // The signal's own action comes after the move has cleaned up. This one does not end the
    // test.
    sigaction(SIGALRM, Some(&Sigaction::counted()), None).unwrap();
    let mut engine = Engine::new(Options {
        report: Some(|_, _, _, _| {
            kill(std::process::id() as i32, SIGALRM).unwrap();
        }),
        ..Options::moving()
    });
    engine
        .cross_device(&source, &dest, |_| Ok(true))
        .unwrap_err();
    let names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    let whole = ["a", "b", "inner/c"].map(|name| fs::read(source.join(name)).unwrap());
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(names, ["source"]);
    assert_eq!(whole, [&b"a"[..], b"b", b"inner/c"]);
    assert!(caught(SIGALRM) >= 2);
}
