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
