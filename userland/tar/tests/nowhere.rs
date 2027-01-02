//! An archive that goes to /dev/null.
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

/// The files are counted and not opened, as in GNU tar. So one that cannot be read is no error.
/// Root can read it, and then only the count is a proof.
#[test]
fn files_are_counted_and_stay_closed() {
    let dir = std::env::temp_dir().join(format!("tar-nowhere-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = fs::File::create(dir.join("closed")).unwrap();
    file.set_len(1_000_001).unwrap();
    file.set_permissions(fs::Permissions::from_mode(0)).unwrap();
    fs::write(dir.join("open"), "text").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tar"))
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .args(["-cf", "/dev/null", "--totals", "closed", "open"])
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(text.starts_with("Total bytes written: 1003520 ("), "{text}");
}

/// A snapshot counts a file as saved, and --remove-files takes it away. So there the files are read.
#[test]
fn files_are_read_where_more_than_the_archive_depends_on_them() {
    let dir = std::env::temp_dir().join(format!("tar-depends-{}", std::process::id()));
    for option in ["--listed-incremental=state", "--remove-files"] {
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("file"), "text").unwrap();
        fs::set_permissions(dir.join("file"), fs::Permissions::from_mode(0)).unwrap();
        let mut name = "file";
        if fs::read(dir.join("file")).is_ok() {
            // Root can read that one, but no file of this kind has as much data as it says.
            let short = "/sys/devices/system/cpu/online";
            if fs::metadata(short).map_or(0, |m| m.len()) < 4096 {
                fs::remove_dir_all(&dir).unwrap();
                return;
            }
            fs::remove_file(dir.join("file")).unwrap();
            std::os::unix::fs::symlink(short, dir.join("link")).unwrap();
            name = "link";
        }
        let out = Command::new(env!("CARGO_BIN_EXE_tar"))
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .args(["-chf", "/dev/null", option, name])
            .output()
            .unwrap();
        let (kept, state) = (
            dir.join(name).symlink_metadata().is_ok(),
            dir.join("state").exists(),
        );
        fs::remove_dir_all(&dir).unwrap();
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(!out.status.success(), "{option}: {text}");
        assert!(kept && !state, "{option}: {text}");
    }
}

/// A socket is in no archive, and tar says so, also where a snapshot is kept.
#[test]
fn a_socket_is_named_with_a_snapshot_too() {
    let dir = std::env::temp_dir().join(format!("tar-socket-{}", std::process::id()));
    fs::create_dir_all(dir.join("d")).unwrap();
    let socket = std::os::unix::net::UnixListener::bind(dir.join("d/s")).unwrap();
    for options in [&["-cf", "a.tar"][..], &["-cf", "a.tar", "--listed-incremental=state"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_tar"))
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .args(options)
            .arg("d")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8(out.stderr).unwrap(), "tar: d/s: socket ignored\n");
    }
    drop(socket);
    fs::remove_dir_all(dir).unwrap();
}
