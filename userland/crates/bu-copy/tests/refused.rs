//! A copy that cannot happen leaves the destination and its earlier backup.
//! The reference empties the one and loses the other.
use bu_copy::{Backup, Engine, Follow, Operation, Options, Outcome, Overwrite};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};

#[test]
fn refused_copies_change_nothing() {
    let dir = std::env::temp_dir().join(format!("bu-copy-refused-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest, earlier] = ["source", "dest", "dest~"].map(|name| dir.join(name));
    for path in [&source, &dest, &earlier] {
        fs::write(path, path.as_os_str().as_encoded_bytes()).unwrap();
    }
    let attempt = |source: &Path, backup| {
        let options = Options {
            clone: true,
            backup,
            ..Options::default()
        };
        let error = Engine::new(options)
            .run(source, &dest, |_| Ok(true))
            .unwrap_err();
        assert!(error.to_string().contains("failed to clone"), "{error}");
    };
    for source in [source.as_path(), Path::new("/dev/null")] {
        attempt(source, Backup::None);
        attempt(source, Backup::Simple("~".into()));
    }
    let kept = [&dest, &earlier].map(|path| fs::read(path).unwrap());
    let names = fs::read_dir(&dir).unwrap().count();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(kept[0], dest.as_os_str().as_encoded_bytes());
    assert_eq!(kept[1], earlier.as_os_str().as_encoded_bytes());
    assert_eq!(names, 3);
}

/// A hard link to a device on another file system cannot be made. The reference has removed the
/// destination by then.
#[test]
fn a_refused_link_keeps_the_destination() {
    let dir = std::env::temp_dir().join(format!("bu-copy-link-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [dest, link] = ["dest", "link"].map(|name| dir.join(name));
    fs::write(&dest, "old").unwrap();
    symlink("/dev/null", &link).unwrap();
    for (force, remove_destination) in [(true, false), (false, true), (true, true)] {
        for source in [Path::new("/dev/null"), &link] {
            let options = Options {
                operation: Operation::HardLink,
                follow: Follow::Logical,
                force,
                remove_destination,
                ..Options::default()
            };
            let result = Engine::new(options).run(source, &dest, |_| Ok(true));
            assert!(result.is_err(), "{source:?} {force} {remove_destination}");
            assert_eq!(fs::read(&dest).unwrap(), b"old");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The reference makes such a backup and then finds no source, and the link is
/// lost.
#[test]
fn a_backup_leaves_the_link_to_the_source() {
    let dir = std::env::temp_dir().join(format!("bu-copy-way-{}", std::process::id()));
    fs::create_dir_all(dir.join("real/inner")).unwrap();
    fs::write(dir.join("real/file"), "new").unwrap();
    fs::write(dir.join("dest"), "old").unwrap();
    symlink("real", dir.join("dest~")).unwrap();
    symlink("dest~/inner", dir.join("indirect")).unwrap();
    for (name, moving) in [
        ("dest~/", false),
        ("dest~/inner", false),
        ("dest~/file", false),
        ("indirect", false),
        ("dest~/", true),
        ("dest~/file", true),
    ] {
        let kind = match moving {
            true => Options::moving(),
            false => Options::recursive(),
        };
        let options = Options {
            backup: Backup::Simple("~".into()),
            follow: bu_copy::Follow::Arguments,
            ..kind
        };
        let error = Engine::new(options)
            .run(&dir.join(name), &dir.join("dest"), |_| Ok(true))
            .unwrap_err();
        assert!(
            error.to_string().contains("destroy source"),
            "{name}: {error}"
        );
        assert_eq!(fs::read(dir.join("dest")).unwrap(), b"old");
        assert!(dir.join("dest~").is_symlink());
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A tree of symbolic links is read through the link, though its links are text.
#[test]
fn a_backup_leaves_the_link_to_a_tree_of_links() {
    let dir = std::env::temp_dir().join(format!("bu-copy-text-{}", std::process::id()));
    fs::create_dir_all(dir.join("real/inner")).unwrap();
    fs::create_dir(dir.join("into")).unwrap();
    fs::write(dir.join("real/inner/file"), "new").unwrap();
    // The backup of the operand itself, and that of a file in it.
    for (dest, old) in [("dest", "dest"), ("into", "into/file")] {
        let link = dir.join(format!("{old}~"));
        fs::write(dir.join(old), "old").unwrap();
        symlink(dir.join("real"), &link).unwrap();
        let options = Options {
            backup: Backup::Simple("~".into()),
            operation: bu_copy::Operation::SymbolicLink,
            ..Options::recursive()
        };
        let error = Engine::new(options)
            .run(&link.join("inner"), &dir.join(dest), |_| Ok(true))
            .unwrap_err();
        assert!(error.to_string().contains("destroy source"), "{error}");
        assert_eq!(fs::read(dir.join(old)).unwrap(), b"old");
        assert!(link.is_symlink());
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The reference replaces the backup too, and then nothing has the old contents.
#[test]
fn a_second_source_leaves_the_backup_of_the_first() {
    let dir = std::env::temp_dir().join(format!("bu-copy-second-{}", std::process::id()));
    fs::create_dir_all(dir.join("a")).unwrap();
    fs::create_dir_all(dir.join("b/x")).unwrap();
    fs::create_dir_all(dir.join("c")).unwrap();
    fs::create_dir_all(dir.join("into")).unwrap();
    fs::write(dir.join("a/x"), "first").unwrap();
    fs::write(dir.join("c/x"), "third").unwrap();
    for (first, to) in [("a/x", "into/x"), ("a", "into")] {
        for second in ["b", "c"] {
            let (dest, saved) = (dir.join("into/x"), dir.join("into/x~"));
            fs::write(&dest, "old").unwrap();
            let mut engine = Engine::new(Options {
                backup: Backup::Simple("~".into()),
                ..Options::recursive()
            });
            engine
                .run(&dir.join(first), &dir.join(to), |_| Ok(true))
                .unwrap();
            let error = engine
                .run(&dir.join(second), &dir.join("into"), |_| Ok(true))
                .unwrap_err();
            assert!(error.to_string().contains("just-created"), "{error}");
            assert_eq!(fs::read(&dest).unwrap(), b"first");
            assert_eq!(fs::read(&saved).unwrap(), b"old");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The reference replaces a file with a directory, and an earlier backup with the
/// file, without a question.
#[test]
fn a_directory_asks_before_it_takes_the_place_of_a_file() {
    let dir = std::env::temp_dir().join(format!("bu-copy-asks-{}", std::process::id()));
    fs::create_dir_all(dir.join("source/inner")).unwrap();
    fs::write(dir.join("dest"), "old").unwrap();
    fs::write(dir.join("dest~"), "older").unwrap();
    let copy = |answer| {
        let options = Options {
            backup: Backup::Simple("~".into()),
            overwrite: Overwrite::Interactive,
            ..Options::recursive()
        };
        let mut asked = 0;
        let outcome = Engine::new(options).run(&dir.join("source"), &dir.join("dest"), |_| {
            asked += 1;
            Ok(answer)
        });
        assert!(matches!(outcome, Ok(Outcome::Done { .. })));
        assert_eq!(asked, 1);
    };
    copy(false);
    assert_eq!(fs::read(dir.join("dest")).unwrap(), b"old");
    assert_eq!(fs::read(dir.join("dest~")).unwrap(), b"older");
    copy(true);
    assert!(dir.join("dest/inner").is_dir());
    assert_eq!(fs::read(dir.join("dest~")).unwrap(), b"old");
    fs::remove_dir_all(dir).unwrap();
}

/// The reference follows such a link out of the destination with --copy-contents.
#[test]
fn a_link_that_the_copy_made_is_not_followed() {
    let dir = std::env::temp_dir().join(format!("bu-copy-made-{}", std::process::id()));
    for name in ["one", "two/logs", "out", "elsewhere"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    fs::write(dir.join("two/logs/file"), "new").unwrap();
    fs::write(dir.join("elsewhere/file"), "old").unwrap();
    symlink(dir.join("elsewhere"), dir.join("one/logs")).unwrap();
    let mut engine = Engine::new(Options {
        keep_directory_symlink: true,
        ..Options::recursive()
    });
    let mut copy = |name: &str| engine.run(&dir.join(name), &dir.join("out"), |_| Ok(true));
    copy("one").unwrap();
    let error = copy("two").unwrap_err();
    assert!(error.to_string().contains("just-created"), "{error}");
    assert_eq!(fs::read(dir.join("elsewhere/file")).unwrap(), b"old");
    fs::remove_dir_all(dir).unwrap();
}

/// A second tree, or a file of its own, does not go where a link of the first one leads. Through a
/// link that was there before, it does.
#[test]
fn a_file_does_not_go_through_a_link_that_the_copy_made() {
    let dir = std::env::temp_dir().join(format!("bu-copy-through-{}", std::process::id()));
    for name in ["one", "two"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    fs::write(dir.join("two/x"), "new").unwrap();
    fs::write(dir.join("keep"), "old").unwrap();
    symlink(dir.join("keep"), dir.join("one/x")).unwrap();
    for (n, (first, second)) in [("", ""), ("x", ""), ("x", "x"), ("", "x")].iter().enumerate() {
        let out = dir.join(n.to_string());
        fs::create_dir(&out).unwrap();
        let mut engine = Engine::new(Options {
            meets: true,
            ..Options::recursive()
        });
        let mut copy = |from: &str, name: &str| {
            let (from, to) = (dir.join(from), &out);
            match name {
                "" => engine.run(&from, to, |_| Ok(true)),
                _ => engine.run(&from.join(name), &to.join(name), |_| Ok(true)),
            }
        };
        copy("one", first).unwrap();
        let error = copy("two", second).unwrap_err();
        assert!(error.to_string().contains("through just-created symlink"), "{error}");
        assert_eq!(fs::read(dir.join("keep")).unwrap(), b"old");
        Engine::new(Options::recursive())
            .run(&dir.join("two"), &out, |_| Ok(true))
            .unwrap();
        assert_eq!(fs::read(dir.join("keep")).unwrap(), b"new");
        fs::write(dir.join("keep"), "old").unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The first tree has a file, the second one another with its name, and then a link to the first.
#[test]
fn a_hard_link_keeps_its_contents() {
    let dir = std::env::temp_dir().join(format!("bu-copy-contents-{}", std::process::id()));
    for name in ["one", "two", "out"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    fs::write(dir.join("one/x"), "first").unwrap();
    fs::write(dir.join("two/x"), "second").unwrap();
    fs::hard_link(dir.join("one/x"), dir.join("two/y")).unwrap();
    let mut engine = Engine::new(Options {
        meets: true,
        preserve: bu_copy::Preserve::ALL,
        ..Options::recursive()
    });
    for name in ["one", "two"] {
        let copied = engine.run(&dir.join(name), &dir.join("out"), |_| Ok(true));
        copied.unwrap();
    }
    let found = ["out/x", "out/y"].map(|name| fs::read_to_string(dir.join(name)).unwrap());
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(found, ["second", "first"]);
}

/// The reference gives the owner and the mode to whatever has the name then.
#[test]
fn a_file_with_other_names_gets_no_mode_after_strip() {
    let dir = std::env::temp_dir().join(format!("bu-copy-strip-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest, other, program] = ["source", "dest", "other", "strip"].map(|n| dir.join(n));
    fs::write(&source, "text").unwrap();
    fs::write(&other, "other").unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
    for how in ["-f", "-fs"] {
        let line = format!("#!/bin/sh\nln {how} '{}' \"$1\"\n", other.display());
        fs::write(&program, line).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let options = Options {
            strip: Some(program.clone().into()),
            ..Options::install()
        };
        let error = Engine::new(options)
            .run(&source, &dest, |_| Ok(true))
            .unwrap_err();
        assert!(error.to_string().contains("cannot access"), "{error}");
        let mode = fs::metadata(&other).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o600);
        fs::remove_file(&dest).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The reference replaces a destination that another program makes during the copy to another
/// file system, whatever the options say.
#[test]
fn a_destination_that_comes_during_a_move_is_no_exception() {
    static DEST: OnceLock<PathBuf> = OnceLock::new();
    static CAME: AtomicBool = AtomicBool::new(false);
    let dir = std::env::temp_dir().join(format!("bu-copy-late-{}", std::process::id()));
    fs::create_dir_all(dir.join("source/inner")).unwrap();
    let [source, dest, saved] = ["source", "dest", "dest~"].map(|name| dir.join(name));
    DEST.set(dest.clone()).unwrap();
    for (overwrite, backup) in [
        (Overwrite::NoClobber, Backup::None),
        (Overwrite::Refuse, Backup::None),
        (Overwrite::Interactive, Backup::None),
        (Overwrite::Replace, Backup::Simple("~".into())),
    ] {
        CAME.store(false, Ordering::Relaxed);
        let options = Options {
            overwrite,
            backup,
            // This is the other program, and it comes once.
            report: Some(|_, _, _, _| {
                if !CAME.swap(true, Ordering::Relaxed) {
                    fs::create_dir(DEST.get().unwrap()).unwrap()
                }
            }),
            ..Options::moving()
        };
        let mut asked = 0;
        let outcome = Engine::new(options).cross_device(&source, &dest, |_| {
            asked += 1;
            Ok(false)
        });
        let names = fs::read_dir(&dir).unwrap().count();
        assert_eq!(asked, usize::from(overwrite == Overwrite::Interactive));
        if overwrite == Overwrite::Replace {
            assert!(matches!(outcome, Ok(Outcome::Done { .. })), "{outcome:?}");
            assert!(dest.join("inner").is_dir() && !saved.join("inner").exists());
            assert_eq!(names, 2);
            break;
        }
        match overwrite {
            Overwrite::Refuse => {
                let error = outcome.unwrap_err().to_string();
                assert!(error.starts_with("not replacing"), "{error}");
            }
            _ => assert_eq!(outcome.unwrap(), Outcome::Skipped),
        }
        assert!(source.join("inner").is_dir() && !dest.join("inner").exists());
        assert_eq!(names, 2);
        fs::remove_dir(&dest).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The reference replaces a file that another program puts at the destination after the old one
/// has its backup, and then nothing has that file.
#[test]
fn a_destination_that_comes_after_the_backup_stays() {
    static DEST: OnceLock<PathBuf> = OnceLock::new();
    static CAME: AtomicBool = AtomicBool::new(false);
    let dir = std::env::temp_dir().join(format!("bu-copy-after-{}", std::process::id()));
    fs::create_dir_all(dir.join("source/inner")).unwrap();
    fs::write(dir.join("source/file"), "new").unwrap();
    let [source, dest, saved, first, second] =
        ["source", "dest", "dest~", "dest.~1~", "dest.~2~"].map(|name| dir.join(name));
    DEST.set(dest.clone()).unwrap();
    let is = |path: &Path, text| assert_eq!(fs::read_to_string(path).unwrap(), text);
    let attempt = |backup| {
        fs::write(&dest, "old").unwrap();
        CAME.store(false, Ordering::Relaxed);
        let options = Options {
            backup,
            // This is the other program, and it comes once.
            report: Some(|_, _, _, _| {
                if !CAME.swap(true, Ordering::Relaxed) {
                    fs::write(DEST.get().unwrap(), "other").unwrap()
                }
            }),
            ..Options::moving()
        };
        Engine::new(options).cross_device(&source, &dest, |_| Ok(true))
    };
    // The one name is taken by the only copy of the old file, so the move is refused.
    let error = attempt(Backup::Simple("~".into())).unwrap_err();
    assert!(error.to_string().contains("just-created"), "{error}");
    is(&dest, "other");
    is(&saved, "old");
    is(&source.join("file"), "new");
    fs::remove_file(&saved).unwrap();
    // A move that fails for another reason does not put the old file back over that one either.
    symlink("nowhere", dir.join("source/inner/link")).unwrap();
    let closed = source.join("inner");
    let mode = |mode| fs::set_permissions(&closed, fs::Permissions::from_mode(mode)).unwrap();
    if bu_sys::user_ids().1 != 0 {
        mode(0o000);
        attempt(Backup::Numbered).unwrap_err();
        mode(0o700);
        is(&dest, "other");
        is(&first, "old");
        fs::remove_file(&first).unwrap();
    }
    let outcome = attempt(Backup::Numbered).unwrap();
    assert!(matches!(outcome, Outcome::Done { backup: Some(path) } if path == second));
    is(&first, "old");
    is(&second, "other");
    is(&dest.join("file"), "new");
    assert!(!source.exists());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    fs::remove_dir_all(dir).unwrap();
}

/// The reference has put the new file in the place of the old one by the time that it is refused.
#[test]
fn an_owner_that_is_refused_keeps_the_old_file() {
    if bu_sys::user_ids().1 == 0 {
        return;
    }
    let dir = std::env::temp_dir().join(format!("bu-copy-owner-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest] = ["source", "dest"].map(|name| dir.join(name));
    fs::write(&source, "new").unwrap();
    fs::write(&dest, "old").unwrap();
    for backup in [Backup::None, Backup::Simple("~".into())] {
        let options = Options {
            operation: Operation::Install {
                mode: 0o755,
                owner: Some(0),
                group: None,
            },
            backup,
            ..Options::default()
        };
        let error = Engine::new(options).run(&source, &dest, |_| Ok(true));
        assert!(error.is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }
    fs::remove_dir_all(dir).unwrap();
}

/// On most Macs the two names are one file, and the second source would replace the first, which
/// has moved there.
#[test]
fn two_sources_that_get_one_name_both_stay() {
    let dir = std::env::temp_dir().join(format!("bu-copy-one-{}", std::process::id()));
    for name in ["a", "b", "out"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    for backup in [Backup::None, Backup::Simple("~".into())] {
        fs::write(dir.join("a/Case"), "first").unwrap();
        fs::write(dir.join("b/case"), "second").unwrap();
        fs::write(dir.join("out/Case"), "old").unwrap();
        let mut engine = Engine::new(Options {
            backup,
            ..Options::moving()
        });
        for name in ["a/Case", "b/case"] {
            let to = dir.join("out").join(Path::new(name).file_name().unwrap());
            let result = engine.run(&dir.join(name), &to, |_| Ok(true));
            if let Err(error) = result {
                assert!(error.to_string().contains("just-created"), "{error}");
            }
        }
        assert_eq!(fs::read(dir.join("out/Case")).unwrap(), b"first");
        let second = ["b/case", "out/case"].map(|name| fs::read(dir.join(name)).ok());
        assert!(second.contains(&Some(b"second".to_vec())));
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Where `a` and `A` are one name, the backup of a file has that of another one of the same tree,
/// and a second directory goes through the link of the first. Elsewhere all of them have a place.
#[test]
fn what_a_tree_brought_stays() {
    let dir = std::env::temp_dir().join(format!("bu-copy-tree-{}", std::process::id()));
    for name in ["src", "dst", "one/A", "two/a", "out/real"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    let write = |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
    let is = |name: &str, text| assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), text);
    write("src/A~", "first");
    write("src/a", "second");
    write("dst/a", "old");
    let options = Options {
        backup: Backup::Simple("~".into()),
        ..Options::recursive()
    };
    let _ = Engine::new(options).run(&dir.join("src"), &dir.join("dst"), |_| Ok(true));
    is("dst/A~", "first");

    write("one/A/file", "first");
    write("two/a/file", "second");
    symlink("real", dir.join("out/A")).unwrap();
    let mut engine = Engine::new(Options {
        keep_directory_symlink: true,
        ..Options::recursive()
    });
    for (from, to) in [("one/A", "out/A"), ("two/a", "out/a")] {
        let _ = engine.run(&dir.join(from), &dir.join(to), |_| Ok(true));
    }
    is("out/real/file", "first");
    fs::remove_dir_all(dir).unwrap();
}

/// A numbered backup counts in whatever letters the folder has it, where the disk does not care.
#[test]
fn a_simple_backup_stays_beside_numbered_ones() {
    let dir = std::env::temp_dir().join(format!("bu-copy-series-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for name in ["Foo", "FOO.~1~", "foo~", "source"] {
        fs::write(dir.join(name), name).unwrap();
    }
    let options = Options {
        backup: Backup::Existing("~".into()),
        ..Options::default()
    };
    let copied = Engine::new(options).run(&dir.join("source"), &dir.join("foo"), |_| Ok(true));
    copied.unwrap();
    assert_eq!(fs::read(dir.join("foo~")).unwrap(), b"foo~");
    fs::remove_dir_all(dir).unwrap();
}

/// Two links of one file are two names also in a folder that cannot be listed.
#[test]
fn links_in_a_folder_without_a_list_are_two_names() {
    let dir = std::env::temp_dir().join(format!("bu-copy-closed-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [a, b] = ["a", "b"].map(|name| dir.join(name));
    fs::write(&a, "text").unwrap();
    fs::hard_link(&a, &b).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o300)).unwrap();
    let options = Options {
        remove_destination: true,
        ..Options::default()
    };
    let copied = Engine::new(options).run(&a, &b, |_| Ok(true));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    copied.unwrap();
    assert_eq!(fs::read(&b).unwrap(), b"text");
    fs::remove_dir_all(dir).unwrap();
}
