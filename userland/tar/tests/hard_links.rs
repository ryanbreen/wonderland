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
