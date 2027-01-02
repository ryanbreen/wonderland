//! -m and a default access control list. The modes were recorded from the reference on a file
//! system that keeps such lists.
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn a_mode_of_the_command_line_counts_under_a_default_list() {
    let dir = std::env::temp_dir().join(format!("mknod-default-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let list = bu_acl::Acl::from_mode(0o750).encode();
    // macOS, FreeBSD, and some file systems keep no such lists.
    let kept = bu_sys::acl::set(&dir, true, true, &list).is_ok();
    let mode = |name: &str, args: &[&str]| {
        let path = dir.join(name);
        let out = Command::new(env!("CARGO_BIN_EXE_mknod")).args(args).arg(&path).arg("p").output().unwrap();
        assert!(out.status.success(), "{out:?}");
        fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o7777
    };
    let named = mode("named", &["-m", "0666"]);
    let plain = mode("plain", &[]);
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(named, 0o666);
    assert!(!kept || plain == 0o640, "{plain:o}");
}
