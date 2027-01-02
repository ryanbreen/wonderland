//! Extended attributes and access control lists go with a copy. Suites have no
//! fixtures with either.
use bu_acl::{Acl, GROUP_OBJ, UNDEFINED, USER};
use bu_copy::{Engine, Options, Preserve, Xattr};
use bu_sys::acl;
use bu_xattr::native::{get, set};
use std::{fs, io::Write, os::unix::fs::PermissionsExt, path::Path, sync};

/// An engine learns the umask of the process by a change to it, which the files of
/// another test in this process would feel.
fn alone() -> sync::MutexGuard<'static, ()> {
    static ALONE: sync::Mutex<()> = sync::Mutex::new(());
    ALONE.lock().unwrap_or_else(sync::PoisonError::into_inner)
}

fn attribute(path: &Path, name: &[u8]) -> Option<Vec<u8>> {
    let mut buffer = vec![0; 100_000];
    let length = get(path, false, name, &mut buffer).ok()?;
    buffer.truncate(length);
    Some(buffer)
}

fn copy(source: &Path, dest: &Path, preserve: Preserve) {
    let options = Options {
        preserve,
        ..Options::recursive()
    };
    let _ = fs::remove_file(dest);
    Engine::new(options)
        .run(source, dest, |_| Ok(true))
        .unwrap();
}

#[test]
fn attributes_go_with_a_copy() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("bu-copy-attributes-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest, tree, copied] = ["source", "dest", "tree", "copied"].map(|n| dir.join(n));
    fs::write(&source, "text").unwrap();
    // A file system without them, such as an old tmpfs, has nothing to test.
    if set(&source, false, b"user.test", b"1\0\xff").is_err() {
        return fs::remove_dir_all(&dir).unwrap();
    }
    // Longer than the first buffer, but within what ext4 keeps in a block.
    let long = vec![b'v'; 3000];
    set(&source, false, b"user.long", &long).unwrap();
    set(&source, false, b"user.Beagle.x", b"left out").unwrap();
    // The owner cannot write the copy when its attributes are due.
    fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).unwrap();
    let xattr = Preserve {
        xattr: Xattr::Require,
        ..Preserve::default()
    };
    for preserve in [Preserve::ALL, xattr] {
        copy(&source, &dest, preserve);
        assert_eq!(attribute(&dest, b"user.test").unwrap(), b"1\0\xff");
        assert_eq!(attribute(&dest, b"user.long").unwrap(), long);
        // xattr.conf(5) of Linux leaves it out. Elsewhere it is a user's.
        let left_out = cfg!(any(target_os = "linux", target_os = "breenix"));
        assert_eq!(attribute(&dest, b"user.Beagle.x").is_none(), left_out);
        let mode = fs::metadata(&dest).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o444);
    }
    copy(&source, &dest, Preserve::BASIC);
    assert_eq!(attribute(&dest, b"user.test"), None);
    fs::create_dir(&tree).unwrap();
    set(&tree, false, b"user.tree", b"2").unwrap();
    copy(&tree, &copied, Preserve::ALL);
    assert_eq!(attribute(&copied, b"user.tree").unwrap(), b"2");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_access_control_list_is_part_of_the_mode() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("bu-copy-acl-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest] = ["source", "dest"].map(|n| dir.join(n));
    fs::write(&source, "text").unwrap();
    let mut list = Acl::from_mode(0o640);
    list.put(USER, 1000, 7);
    list.put(bu_acl::MASK, UNDEFINED, 7);
    // macOS, FreeBSD, and some file systems keep no such lists.
    if acl::set(&source, false, true, &list.encode()).is_ok() {
        copy(&source, &dest, Preserve::BASIC);
        let value = acl::get(&dest, false, true).unwrap().unwrap();
        let copied = Acl::decode(&value).unwrap();
        assert_eq!(copied, list);
        assert_eq!(copied.get(GROUP_OBJ, UNDEFINED).unwrap().perm, 4);
        copy(&source, &dest, Preserve::default());
        assert_eq!(acl::get(&dest, false, true).unwrap(), None);
        // The mask, 7, is not for the group.
        let mode = fs::metadata(&dest).unwrap().permissions().mode();
        assert_eq!(mode & 0o070 & !0o040, 0);
        // A list that the source lacks does not stay on an old destination, or
        // come from its directory, for the users that it names could read on.
        acl::remove(&source, false, true).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o640)).unwrap();
        acl::set(&dest, false, true, &list.encode()).unwrap();
        let options = Options {
            preserve: Preserve {
                mode: true,
                xattr: Xattr::Require,
                ..Preserve::default()
            },
            ..Options::recursive()
        };
        let mut engine = Engine::new(options);
        engine.run(&source, &dest, |_| Ok(true)).unwrap();
        assert_eq!(acl::get(&dest, false, true).unwrap(), None);
        acl::set(&dir, true, true, &list.encode()).unwrap();
        copy(&source, &dest, Preserve::BASIC);
        assert_eq!(acl::get(&dest, false, true).unwrap(), None);
        let mode = fs::metadata(&dest).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// A program with a set-ID bit does not become one of the user who copies it.
#[test]
fn a_copy_of_another_owner_has_no_set_id_bits() {
    let _alone = alone();
    let dest = std::env::temp_dir().join(format!("bu-copy-set-id-{}", std::process::id()));
    let theirs = |path: &&Path| {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(path);
        m.is_ok_and(|m| m.mode() & 0o4000 != 0 && m.uid() != bu_sys::user_ids().1)
            && fs::File::open(path).is_ok()
    };
    let programs = ["/usr/bin/su", "/usr/bin/newgrp", "/usr/bin/crontab"];
    let Some(program) = programs.iter().map(Path::new).find(theirs) else {
        return;
    };
    let mode = Preserve {
        mode: true,
        ..Preserve::default()
    };
    copy(program, &dest, mode);
    let copied = fs::metadata(&dest).unwrap().permissions().mode();
    fs::remove_file(&dest).unwrap();
    assert_eq!(copied & 0o6000, 0);
}

/// The reference leaves an old file as open as it was until the end, and people
/// who may not read the source can read it there.
#[test]
fn a_copy_is_closed_until_it_is_finished() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("bu-copy-closed-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [pipe, dest] = ["pipe", "dest"].map(|n| dir.join(n));
    bu_sys::make_node(&pipe, 0o010600, 0).unwrap();
    fs::set_permissions(&pipe, fs::Permissions::from_mode(0o640)).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    let ownership = Preserve {
        ownership: true,
        ..Preserve::default()
    };
    for (preserve, old, after) in [
        (Preserve::BASIC, true, 0o640),
        (Preserve::BASIC, false, 0o640),
        (ownership, false, 0o640),
        (Preserve::default(), true, 0o666),
    ] {
        let _ = fs::remove_file(&dest);
        if old {
            fs::write(&dest, "old").unwrap();
            fs::set_permissions(&dest, fs::Permissions::from_mode(0o666)).unwrap();
        }
        std::thread::scope(|scope| {
            let copying = scope.spawn(|| {
                let options = Options {
                    preserve,
                    ..Options::default()
                };
                Engine::new(options)
                    .run(&pipe, &dest, |_| Ok(true))
                    .unwrap()
            });
            let mut input = fs::OpenOptions::new().write(true).open(&pipe).unwrap();
            input.write_all(b"secret").unwrap();
            while fs::read(&dest).unwrap_or_default() != b"secret" {
                assert!(!copying.is_finished());
                std::thread::yield_now();
            }
            let closed = preserve.mode || preserve.ownership;
            assert_eq!(mode(&dest), if closed { 0o600 } else { 0o666 });
            drop(input);
        });
        assert_eq!(mode(&dest), after);
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// Copy a source with a pipe in it, or that is one, and act while the first of
/// the data is in `out` and the copy waits for more.
fn during(
    options: Options,
    [pipe, source, dest, out]: [&Path; 4],
    act: impl FnOnce(),
) -> std::io::Result<bu_copy::Outcome> {
    std::thread::scope(|scope| {
        let copying = scope.spawn(|| Engine::new(options).run(source, dest, |_| Ok(true)));
        let mut input = fs::OpenOptions::new().write(true).open(pipe).unwrap();
        input.write_all(b"secret").unwrap();
        while fs::read(out).unwrap_or_default() != b"secret" {
            assert!(!copying.is_finished());
            std::thread::yield_now();
        }
        act();
        drop(input);
        copying.join().unwrap()
    })
}

fn tree_of(pipe: &Path) -> Options {
    assert!(pipe.exists());
    Options {
        copy_contents: true,
        preserve: Preserve::BASIC,
        ..Options::recursive()
    }
}

/// Whoever owns the directory can put a link to a file of someone else in place
/// of the copy, which must not get the owner, the mode, or the times.
#[test]
fn a_link_in_place_of_a_copy_leads_to_no_change() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("bu-copy-swapped-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [tree, dest, moved, other] = ["tree", "dest", "moved", "other"].map(|n| dir.join(n));
    let pipe = tree.join("pipe");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::write(tree.join("sub/new"), "new").unwrap();
    bu_sys::make_node(&pipe, 0o010600, 0).unwrap();
    let chmod = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    chmod(&pipe, 0o644).unwrap();
    chmod(&tree, 0o755).unwrap();
    let state = |path: &Path| {
        let now = fs::metadata(path).unwrap();
        (now.permissions().mode() & 0o7777, now.modified().unwrap())
    };
    let swap = || {
        fs::rename(&dest, &moved).unwrap();
        std::os::unix::fs::symlink(&other, &dest).unwrap();
    };
    let basic = Options {
        preserve: Preserve::BASIC,
        ..Options::default()
    };
    for (options, old, mode) in [
        (basic.clone(), false, 0o644),
        (basic, true, 0o644),
        (Options::install(), false, 0o755),
    ] {
        fs::write(&other, "other").unwrap();
        chmod(&other, 0o600).unwrap();
        bu_sys::set_file_times(&other, (1, 0), (1, 0), false).unwrap();
        let before = state(&other);
        if old {
            fs::write(&dest, "old").unwrap();
        }
        during(options, [&pipe, &pipe, &dest, &dest], swap).unwrap();
        assert_eq!(state(&other), before);
        assert_eq!(state(&moved).0, mode);
        for path in [&dest, &moved, &other] {
            fs::remove_file(path).unwrap();
        }
    }
    for old in [false, true] {
        fs::create_dir(&other).unwrap();
        chmod(&other, 0o700).unwrap();
        let before = state(&other);
        if old {
            fs::create_dir(&dest).unwrap();
        }
        let out = dest.join("pipe");
        let error = during(tree_of(&pipe), [&pipe, &tree, &dest, &out], swap).err();
        // What came after the swap went to the directory of the copy, and only an
        // old one is looked up again for its attributes.
        let text = error.map(|e| e.to_string());
        let taken = text.is_some_and(|text| text.contains("Another file has taken its name"));
        assert_eq!(taken, old);
        assert_eq!(state(&other), before);
        assert_eq!(fs::read(moved.join("sub/new")).unwrap(), b"new");
        assert_eq!(state(&moved.join("pipe")).0, 0o644);
        fs::remove_file(&dest).unwrap();
        fs::remove_dir_all(&moved).unwrap();
        fs::remove_dir(&other).unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// What a private directory keeps from others stays from them in an old copy
/// of it too, also before the end. One that people use stays open to them.
#[test]
fn an_old_directory_is_no_more_open_than_its_source() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("bu-copy-narrow-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [tree, dest] = ["tree", "dest"].map(|n| dir.join(n));
    let (pipe, out) = (tree.join("pipe"), dest.join("pipe"));
    fs::create_dir(&tree).unwrap();
    bu_sys::make_node(&pipe, 0o010600, 0).unwrap();
    let chmod = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    let mut list = Acl::from_mode(0o700);
    list.put(USER, 1000, 5);
    list.put(bu_acl::MASK, UNDEFINED, 5);
    for (keep, source, old, listed, between, after) in [
        (true, 0o700, 0o755, false, 0o700, 0o700),
        (true, 0o750, 0o777, false, 0o750, 0o750),
        (true, 0o755, 0o755, false, 0o755, 0o755),
        (true, 0o755, 0o700, false, 0o700, 0o755),
        (true, 0o750, 0o750, true, 0o700, 0o750),
        (false, 0o700, 0o755, false, 0o755, 0o755),
    ] {
        chmod(&tree, source).unwrap();
        fs::create_dir(&dest).unwrap();
        chmod(&dest, old).unwrap();
        // macOS, FreeBSD, and some file systems keep no such lists.
        if !listed || acl::set(&dest, false, true, &list.encode()).is_ok() {
            let mut options = tree_of(&pipe);
            options.preserve.mode = keep;
            let check = || assert_eq!(mode(&dest), between, "{source:o} {old:o}");
            during(options, [&pipe, &tree, &dest, &out], check).unwrap();
            assert_eq!(mode(&dest), after, "{source:o} {old:o}");
        }
        fs::remove_dir_all(&dest).unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The source of a move has the only copy of its attributes. The reference
/// gives a message and removes it.
#[test]
fn a_move_that_loses_an_attribute_keeps_the_source() {
    let _alone = alone();
    // tmpfs takes a value that ext4 and overlayfs over it have no room for.
    let from = Path::new("/dev/shm").join(format!("bu-copy-room-{}", std::process::id()));
    let to = std::env::temp_dir().join(format!("bu-copy-room-{}", std::process::id()));
    let long = vec![b'v'; 20_000];
    if fs::create_dir(&from).is_err() {
        return;
    }
    fs::create_dir(&to).unwrap();
    let [source, dest, probe] = [from.join("tree"), to.join("tree"), to.join("probe")];
    fs::create_dir(&source).unwrap();
    fs::write(source.join("file"), "text").unwrap();
    fs::write(&probe, "").unwrap();
    let kept = set(&source.join("file"), false, b"user.long", &long).is_ok();
    if kept && set(&probe, false, b"user.long", &long).is_err() {
        for name in ["file", ""] {
            let (source, dest) = (source.join(name), dest.with_file_name("moved"));
            let source = source.components().as_path().to_owned();
            let mut engine = Engine::new(Options::moving());
            let error = engine.cross_device(&source, &dest, |_| Ok(true));
            let error = error.unwrap_err().to_string();
            assert!(error.contains("setting attribute 'user.long'"), "{error}");
            assert!(source.exists() && !dest.exists());
        }
        assert_eq!(attribute(&source.join("file"), b"user.long").unwrap(), long);
        assert_eq!(fs::read_dir(&to).unwrap().count(), 1);
    }
    fs::remove_dir_all(&from).unwrap();
    fs::remove_dir_all(&to).unwrap();
}

/// A directory can let a user make files and still refuse their attributes. On
/// macOS the names of a program's attributes have no prefix that says so.
#[cfg(target_os = "macos")]
#[test]
fn a_refused_attribute_of_a_program_keeps_the_source() {
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("bu-copy-refused-{}", std::process::id()));
    let to = dir.join("to");
    fs::create_dir_all(&to).unwrap();
    let rule = "everyone deny writeextattr,file_inherit,directory_inherit";
    let chmod = std::process::Command::new("/bin/chmod")
        .args(["+a", rule])
        .arg(&to)
        .status();
    assert!(chmod.unwrap().success());
    let (source, dest) = (dir.join("source"), to.join("moved"));
    for name in ["com.example.note", "com.apple.metadata:kMDItemComment"] {
        fs::write(&source, "text").unwrap();
        set(&source, false, name.as_bytes(), b"the only copy").unwrap();
        let mut engine = Engine::new(Options::moving());
        let error = engine.cross_device(&source, &dest, |_| Ok(true));
        let error = error.unwrap_err().to_string();
        assert!(
            error.contains(&format!("setting attribute '{name}'")),
            "{error}"
        );
        assert_eq!(
            attribute(&source, name.as_bytes()).unwrap(),
            b"the only copy"
        );
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
        fs::remove_file(&source).unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// macOS has lists of its own kind, which no reference on Linux can show.
#[cfg(target_os = "macos")]
#[test]
fn a_list_of_macos_goes_with_the_mode() {
    let _alone = alone();
    let run = |program: &str, args: &[&str], path: &Path| {
        let command = std::process::Command::new(program)
            .args(args)
            .arg(path)
            .output();
        String::from_utf8(command.unwrap().stdout).unwrap()
    };
    // The lines after the first are the list.
    let list = |path: &Path| {
        let text = run("/bin/ls", &["-lde"], path);
        text.lines().skip(1).map(str::to_owned).collect::<Vec<_>>()
    };
    let dir = std::env::temp_dir().join(format!("bu-copy-list-{}", std::process::id()));
    let [source, dest] = ["source", "dest"].map(|n| dir.join(n));
    fs::create_dir_all(source.join("inner")).unwrap();
    fs::write(source.join("inner/file"), "text").unwrap();
    // The first rule would stop the changes that come before the list.
    for (rule, name) in [
        ("everyone deny writeattr,writeextattr,delete", "inner/file"),
        ("everyone deny add_file", "inner"),
        ("everyone allow list,file_inherit", ""),
    ] {
        run("/bin/chmod", &["+a", rule], &source.join(name));
    }
    let names = ["", "inner", "inner/file"];
    let copy = |options: Options, moving: bool| {
        let mut engine = Engine::new(options);
        if moving {
            return engine
                .cross_device(&source, &dest, |_| Ok(true))
                .map(|_| ());
        }
        engine.run(&source, &dest, |_| Ok(true)).map(|_| ())
    };
    let lists = names.map(|name| list(&source.join(name)));
    assert!(lists.iter().all(|list| list.len() == 1), "{lists:?}");
    let options = |preserve| Options {
        preserve,
        ..Options::recursive()
    };
    copy(options(Preserve::BASIC), false).unwrap();
    assert_eq!(names.map(|name| list(&dest.join(name))), lists);
    run("/bin/chmod", &["-RN"], &dest);
    run("/bin/chmod", &["-RN"], &source);
    run("/bin/chmod", &["+a", "everyone allow read"], &dest);
    copy(options(Preserve::default()), false).unwrap();
    assert_eq!(list(&dest).len(), 1);
    // A list that the source lacks does not stay on an old destination.
    copy(options(Preserve::BASIC), false).unwrap();
    assert_eq!(list(&dest).len(), 0);
    fs::remove_dir_all(&dest).unwrap();
    run(
        "/bin/chmod",
        &["+a", "everyone allow read,file_inherit"],
        &source,
    );
    copy(Options::moving(), true).unwrap();
    assert_eq!(list(&dest).len(), 1);
    assert!(!source.exists());
    fs::remove_dir_all(&dir).unwrap();
}

/// macOS sets the time of a file when its resource fork is written, as for its contents.
#[cfg(target_os = "macos")]
#[test]
fn a_resource_fork_leaves_the_times() {
    use std::time::{Duration, UNIX_EPOCH};
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("bu-copy-fork-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest] = ["source", "dest"].map(|n| dir.join(n));
    let old = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let fork = b"com.apple.ResourceFork";
    for moving in [false, true] {
        fs::write(&source, "text").unwrap();
        set(&source, false, fork, b"fork").unwrap();
        let file = fs::File::options().write(true).open(&source).unwrap();
        file.set_modified(old).unwrap();
        if moving {
            let mut engine = Engine::new(Options::moving());
            engine.cross_device(&source, &dest, |_| Ok(true)).unwrap();
        } else {
            copy(&source, &dest, Preserve::ALL);
        }
        assert_eq!(attribute(&dest, fork).unwrap(), b"fork");
        let now = fs::metadata(&dest).unwrap().modified().unwrap();
        assert_eq!(now, old, "moving: {moving}");
    }
    fs::remove_dir_all(&dir).unwrap();
}
