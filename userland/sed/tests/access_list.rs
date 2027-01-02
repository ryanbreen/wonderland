//! sed -i and access control lists, as the reference leaves them on a file system that keeps such lists.
use bu_acl::{Acl, MASK, USER};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn a_file_keeps_its_list_and_gets_none_of_its_folder() {
    let dir = std::env::temp_dir().join(format!("sed-list-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let list = |id| {
        let mut list = Acl::from_mode(0o640);
        list.put(USER, id, 4);
        list.put(MASK, bu_acl::UNDEFINED, 4);
        list.sort();
        list.encode()
    };
    let (own, plain) = (dir.join("own"), dir.join("plain"));
    for file in [&own, &plain] {
        fs::write(file, "a\n").unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o640)).unwrap();
    }
    // macOS, FreeBSD, and some file systems keep no such lists.
    let kept = bu_sys::acl::set(&own, false, true, &list(4321)).is_ok() && bu_sys::acl::set(&dir, true, true, &list(1234)).is_ok();
    let out = Command::new(env!("CARGO_BIN_EXE_sed")).args(["-i", "s/a/b/"]).args([&own, &plain]).output().unwrap();
    let read = |file| (fs::read(file).unwrap(), bu_sys::acl::get(file, false, true).ok().flatten());
    let (one, two) = (read(&own), read(&plain));
    fs::remove_dir_all(&dir).unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(one, (b"b\n".to_vec(), kept.then(|| list(4321))));
    assert_eq!(two, (b"b\n".to_vec(), None));
}
