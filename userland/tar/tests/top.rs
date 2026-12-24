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
