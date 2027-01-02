//! A signal that ends a move to another file system leaves the source, what was at the
//! destination, and nothing of the copy.
use bu_copy::{Backup, Engine, Options};
use bu_sys::{
    handlers::caught,
    signal::{kill, sigaction, Sigaction, SIGALRM},
};
use std::{fs, thread::sleep, time::Duration};

/// Send the signal, and wait until it has come. Another thread can be the one that gets it.
fn alarm() {
    let before = caught(SIGALRM);
    kill(std::process::id() as i32, SIGALRM).unwrap();
    wait_for(before + 1);
}
fn wait_for(count: u32) {
    for _ in 0..5000 {
        if caught(SIGALRM) >= count {
            return;
        }
        sleep(Duration::from_millis(1));
    }
    panic!("the signal did not come");
}

#[test]
fn a_signal_removes_what_a_move_has_copied() {
    let dir = std::env::temp_dir().join(format!("bu-copy-signal-{}", std::process::id()));
    let (source, dest) = (dir.join("source"), dir.join("dest"));
    fs::create_dir_all(source.join("inner")).unwrap();
    for name in ["a", "b", "inner/c"] {
        fs::write(source.join(name), name).unwrap();
    }
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("old"), "old").unwrap();
    // The signal's own action comes after the move has cleaned up. This one does not end the
    // test.
    sigaction(SIGALRM, Some(&Sigaction::counted()), None).unwrap();
    let mut engine = Engine::new(Options {
        report: Some(|_, _, _, _| alarm()),
        backup: Backup::Simple("~".into()),
        ..Options::moving()
    });
    engine
        .cross_device(&source, &dest, |_| Ok(true))
        .unwrap_err();
    let mut names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    let old = fs::read(dest.join("old")).unwrap();
    let whole = ["a", "b", "inner/c"].map(|name| fs::read(source.join(name)).unwrap());
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(names, ["dest", "source"]);
    assert_eq!(old, b"old");
    assert_eq!(whole, [&b"a"[..], b"b", b"inner/c"]);
    wait_for(2);

    // Between two files a signal is kept for the next one, which does not move then.
    fs::create_dir(&dir).unwrap();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| dir.join(name));
    fs::write(&a, "first").unwrap();
    fs::write(&b, "second").unwrap();
    let mut engine = Engine::new(Options::moving());
    engine.cross_device(&a, &c, |_| Ok(true)).unwrap();
    let before = caught(SIGALRM);
    alarm();
    engine.cross_device(&b, &d, |_| Ok(true)).unwrap_err();
    wait_for(before + 2);
    let found = [&a, &b, &c, &d].map(|path| fs::read_to_string(path).ok());
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(found, [None, Some("second".into()), Some("first".into()), None]);
}
