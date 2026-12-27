//! What another program puts at the destination during a copy or a move with a backup stays,
//! and so does the backup, which is then the only copy of what was there first.
use bu_copy::{Backup, Engine, Options};
use std::{fs, path::Path};

fn options(moving: bool) -> Options {
    Options {
        backup: Backup::Simple("~".into()),
        ..match moving {
            true => Options::moving(),
            false => Options::default(),
        }
    }
}

/// The other program is at work when the copy is reported, which is before it opens the
/// source again.
fn takes_the_place(src: &Path, dst: &Path) {
    fs::write(dst, "theirs").unwrap();
    match src.is_dir() {
        true => fs::remove_dir_all(src).unwrap(),
        false => fs::remove_file(src).unwrap(),
    }
}

#[test]
fn a_copy_that_fails_leaves_the_file_of_another_program() {
    let dir = std::env::temp_dir().join(format!("bu-copy-another-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (source, dest) = (dir.join("source"), dir.join("dest"));
    fs::write(&source, "new").unwrap();
    fs::write(&dest, "old").unwrap();
    let mut engine = Engine::new(Options {
        report: Some(|src, dst, _, _| takes_the_place(src, dst)),
        ..options(false)
    });
    engine.run(&source, &dest, |_| Ok(true)).unwrap_err();
    let found = [dest, dir.join("dest~")].map(|name| fs::read_to_string(name).unwrap());
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(found, ["theirs", "old"]);
}

#[test]
fn a_later_source_does_not_replace_a_backup_that_was_kept() {
    let dir = std::env::temp_dir().join(format!("bu-copy-later-{}", std::process::id()));
    for name in ["a/x", "b", "out"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    fs::write(dir.join("a/x/file"), "first").unwrap();
    fs::write(dir.join("b/x"), "second").unwrap();
    fs::write(dir.join("out/x"), "old").unwrap();
    let mut engine = Engine::new(Options {
        // It tells of the directory that it has begun, whose copy has another name so far.
        report: Some(|src, dst, _, _| {
            if src.is_dir() {
                takes_the_place(src, dst)
            }
        }),
        ..options(true)
    });
    let out = dir.join("out/x");
    let mut results = vec![engine.cross_device(&dir.join("a/x"), &out, |_| Ok(true))];
    results.push(engine.run(&dir.join("b/x"), &out, |_| Ok(true)));
    let found = ["out/x", "out/x~", "b/x"].map(|name| fs::read_to_string(dir.join(name)).unwrap());
    fs::remove_dir_all(&dir).unwrap();
    assert!(results.iter().all(Result::is_err), "{results:?}");
    assert_eq!(found, ["theirs", "old", "second"]);
}
