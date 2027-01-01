//! A hard link never takes the place of the file that it needs.
use std::{fs, process::Command};

fn run(dir: &std::path::Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_tar"))
        .current_dir(dir)
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stderr).unwrap();
    (out.status.code(), text)
}

/// Without its directory, second/f has the name of its own target. The original removes
/// the file first, and has nothing to link then.
#[test]
fn a_link_to_its_own_name() {
    let dir = std::env::temp_dir().join(format!("tar-own-name-{}", std::process::id()));
    fs::create_dir_all(dir.join("first")).unwrap();
    fs::create_dir(dir.join("second")).unwrap();
    fs::write(dir.join("first/f"), "archived\n").unwrap();
    fs::hard_link(dir.join("first/f"), dir.join("second/f")).unwrap();
    assert_eq!(run(&dir, &["-cf", "all", "first/f", "second/f"]).0, Some(0));
    // The link alone.
    assert_eq!(run(&dir, &["--delete", "-f", "all", "first/f"]).0, Some(0));
    for option in ["-U", "--recursive-unlink", "--backup", "--keep-newer-files"] {
        fs::write(dir.join("f"), "kept\n").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH;
        let file = fs::File::options().write(true).open(dir.join("f"));
        file.unwrap().set_modified(old).unwrap();
        let result = run(&dir, &["-xf", "all", "--strip-components=1", option]);
        assert_eq!(result, (Some(0), String::new()), "{option}");
        assert_eq!(fs::read(dir.join("f")).unwrap(), b"kept\n", "{option}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// On a file system that takes no account of case, README and readme are one file.
#[test]
fn a_link_that_differs_in_case() {
    let dir = std::env::temp_dir().join(format!("tar-case-{}", std::process::id()));
    fs::create_dir_all(dir.join("out")).unwrap();
    fs::write(dir.join("README"), "text\n").unwrap();
    fs::hard_link(dir.join("README"), dir.join("b")).unwrap();
    let rename = "--transform=s/^b$/readme/";
    assert_eq!(run(&dir, &["-cf", "all", rename, "README", "b"]).0, Some(0));
    for option in ["-x", "-xU", "-x"] {
        let result = run(&dir, &["-C", "out", option, "-f", "all"]);
        assert_eq!(result, (Some(0), String::new()), "{option}");
        for name in ["README", "readme"] {
            assert_eq!(fs::read(dir.join("out").join(name)).unwrap(), b"text\n");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The same with a letter outside ASCII, a file that has another link, and a backup.
#[test]
fn a_backup_of_a_linked_file_under_another_spelling() {
    let dir = std::env::temp_dir().join(format!("tar-spelling-{}", std::process::id()));
    fs::create_dir_all(dir.join("out")).unwrap();
    fs::write(dir.join("\u{c9}"), "text\n").unwrap();
    let one_name = dir.join("\u{e9}").exists();
    fs::hard_link(dir.join("\u{c9}"), dir.join("b")).unwrap();
    let rename = "--transform=s/^b$/\u{e9}/";
    let create = ["-cf", "all", rename, "\u{c9}", "b"];
    assert_eq!(run(&dir, &create).0, Some(0));
    assert_eq!(run(&dir, &["--delete", "-f", "all", "\u{c9}"]).0, Some(0));
    fs::write(dir.join("out/\u{c9}"), "kept\n").unwrap();
    fs::hard_link(dir.join("out/\u{c9}"), dir.join("out/other")).unwrap();
    let extract = ["-C", "out", "-x", "--backup", "-f", "all"];
    assert_eq!(run(&dir, &extract), (Some(0), String::new()));
    for name in ["\u{c9}", "\u{e9}", "other"] {
        assert_eq!(fs::read(dir.join("out").join(name)).unwrap(), b"kept\n");
    }
    // Two links in one directory are two names, so the one that is replaced gets a backup.
    let rename = "--transform=s/^b$/other/";
    let create = ["-cf", "all", rename, "\u{c9}", "b"];
    assert_eq!(run(&dir, &create).0, Some(0));
    assert_eq!(run(&dir, &["--delete", "-f", "all", "\u{c9}"]).0, Some(0));
    assert_eq!(run(&dir, &extract), (Some(0), String::new()));
    for name in ["\u{c9}", "other", "other~"] {
        assert_eq!(fs::read(dir.join("out").join(name)).unwrap(), b"kept\n");
    }
    // They are two names also when the archive spells the first one in another way.
    fs::remove_file(dir.join("out/other~")).unwrap();
    let rename = "--transform=s/^b$/other/;s/\u{c9}/\u{e9}/";
    let create = ["-cf", "all", rename, "\u{c9}", "b"];
    assert_eq!(run(&dir, &create).0, Some(0));
    assert_eq!(run(&dir, &["--delete", "-f", "all", "\u{e9}"]).0, Some(0));
    if one_name {
        assert_eq!(run(&dir, &extract), (Some(0), String::new()));
        for name in ["\u{c9}", "other", "other~"] {
            assert_eq!(fs::read(dir.join("out").join(name)).unwrap(), b"kept\n");
        }
        assert_eq!(fs::read_dir(dir.join("out")).unwrap().count(), 3);
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The numbered backup of README stays when the next archive says readme.
#[test]
fn numbered_backups_of_a_name_in_two_spellings() {
    let dir = std::env::temp_dir().join(format!("tar-numbers-{}", std::process::id()));
    fs::create_dir_all(dir.join("out")).unwrap();
    for (name, text) in [("README", "1\n"), ("README", "2\n"), ("readme", "3\n")] {
        fs::write(dir.join("f"), text).unwrap();
        let rename = format!("--transform=s/f/{name}/");
        assert_eq!(run(&dir, &["-cf", "all", &rename, "f"]).0, Some(0));
        let extract = ["-C", "out", "-x", "--backup=numbered", "-f", "all"];
        assert_eq!(run(&dir, &extract), (Some(0), String::new()));
    }
    let entries = fs::read_dir(dir.join("out")).unwrap();
    let mut kept: Vec<_> = entries
        .map(|e| fs::read(e.unwrap().path()).unwrap())
        .collect();
    kept.sort();
    assert_eq!(kept, [b"1\n", b"2\n", b"3\n"]);
    fs::remove_dir_all(dir).unwrap();
}

/// A pax header can give any number of seconds.
#[test]
fn a_time_beyond_all_others() {
    let dir = std::env::temp_dir().join(format!("tar-far-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for name in ["one", "two"] {
        fs::write(dir.join(name), "text\n").unwrap();
    }
    let time = "--pax-option=mtime:=9223372036854775807";
    let create = ["-cf", "all", "--format=pax", time, "one", "two"];
    assert_eq!(run(&dir, &create), (Some(0), String::new()));
    for name in ["one", "two"] {
        fs::remove_file(dir.join(name)).unwrap();
    }
    let (status, text) = run(&dir, &["-xf", "all"]);
    assert_eq!(text.matches(" s in the future\n").count(), 2, "{text}");
    // Some file systems cannot hold such a time.
    assert!(status.is_some(), "{text}");
    for name in ["one", "two"] {
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"text\n");
    }
    fs::remove_dir_all(dir).unwrap();
}
