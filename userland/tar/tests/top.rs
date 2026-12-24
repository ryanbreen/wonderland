//! The lists of the archived top directory. No golden can hold them, because a tree
//! record has no access control lists.
#[cfg(target_os = "linux")]
#[test]
fn the_top_directory_gets_its_lists() {
    use std::{fs, path::Path, process::Command};
    // The reference made this archive for the acls case. Its directory d has an access
    // list and a default one.
    let given = Path::new(env!("CARGO_MANIFEST_DIR")).join("suite/inputs/acls.in");
    let dir = std::env::temp_dir().join(format!("tar-top-{}", std::process::id()));
    let copy = dir.join("copy");
    fs::create_dir_all(&copy).unwrap();
    let tar = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tar"))
            .args(["--acls", "--numeric-owner"])
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    let lists = |archive: &str| {
        let text = String::from_utf8(tar(&["-tvvf", archive]).stdout).unwrap();
        let mut lines = text.lines();
        let mode = lines.next().unwrap().split(' ').next().unwrap().to_owned();
        (mode, lines.next().unwrap().trim().to_owned())
    };
    let first = tar(&["-xf", given.to_str().unwrap()]);
    let runs = [
        tar(&["-cf", "from.tar", "-C", "d", "."]),
        tar(&["-xf", "from.tar", "-C", "copy"]),
        tar(&["-cf", "to.tar", "-C", "copy", "."]),
    ];
    let (wanted, found) = (lists("from.tar"), lists("to.tar"));
    fs::remove_dir_all(&dir).unwrap();
    if String::from_utf8_lossy(&first.stderr).contains("Cannot set POSIX ACLs") {
        return; // The temporary directory's file system has no lists.
    }
    assert!(runs.iter().all(|out| out.status.success()), "{runs:?}");
    assert!(
        wanted.0.ends_with('+') && wanted.1.contains("default:"),
        "{wanted:?}"
    );
    assert_eq!(found, wanted);
}

/// A host without these lists stores none, and --acls does no harm there.
#[cfg(not(target_os = "linux"))]
#[test]
fn a_host_without_lists_stores_none() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tar"))
        .args(["--acls", "-cf", "-", "Cargo.toml"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
}

/// The reference removes all that is in the extraction directory first.
#[test]
fn the_top_directory_keeps_its_other_files() {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let dir = std::env::temp_dir().join(format!("tar-keep-{}", std::process::id()));
    for name in ["from", "to/sub"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    fs::write(dir.join("from/new"), "new").unwrap();
    fs::write(dir.join("to/sub/other"), "other").unwrap();
    let mode = |mode| fs::set_permissions(dir.join("from"), fs::Permissions::from_mode(mode));
    // The directory is closed to writing only after its files are there.
    mode(0o555).unwrap();
    let tar = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tar"));
        cmd.args(args).current_dir(&dir).output().unwrap()
    };
    let made = tar(&["-cf", "a.tar", "-C", "from", "."]);
    let read = tar(&["--recursive-unlink", "-U", "-xvpf", "a.tar", "-C", "to"]);
    let bits = fs::metadata(dir.join("to")).unwrap().permissions().mode() & 0o777;
    let texts = ["to/new", "to/sub/other"].map(|f| fs::read_to_string(dir.join(f)).ok());
    for name in ["from", "to"] {
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
    assert!(made.status.success() && read.status.success(), "{read:?}");
    assert_eq!(read.stdout, b"./\n./new\n");
    assert_eq!(bits, 0o555);
    assert_eq!(texts, ["new", "other"].map(|t| Some(t.to_owned())));
}
