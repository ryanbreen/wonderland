//! The + of a file with an access control list. The suite cannot make one,
//! because its files are in a filesystem without them.
#![cfg(target_os = "linux")]
use std::{fs, process::Command};

#[test]
fn a_list_shows_after_the_mode() {
    let root = std::env::current_dir().unwrap();
    let root = root.join(format!("ls-acl-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for name in ["n", "p"] {
        fs::write(root.join(name), "").unwrap();
    }
    fs::create_dir(root.join("d")).unwrap();
    // Version 2 of acl(5)'s layout: user::rw-, user:1:r--, group::r--,
    // mask::r--, and other::r--.
    let mut list = 2u32.to_le_bytes().to_vec();
    for (tag, mode, id) in [
        (1u16, 6u16, u32::MAX),
        (2, 4, 1),
        (4, 4, u32::MAX),
        (16, 4, u32::MAX),
        (32, 4, u32::MAX),
    ] {
        list.extend(tag.to_le_bytes());
        list.extend(mode.to_le_bytes());
        list.extend(id.to_le_bytes());
    }
    let set = bu_sys::acl::set(&root.join("n"), false, true, &list)
        .and_then(|()| bu_sys::acl::set(&root.join("d"), true, true, &list));
    let output = Command::new(env!("CARGO_BIN_EXE_ls"))
        .arg("-l")
        .current_dir(&root)
        .output()
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
    if set
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::Unsupported)
    {
        eprintln!("the filesystem of this folder keeps no lists");
        return;
    }
    set.unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let marks: Vec<_> = text.lines().skip(1).map(|line| &line[10..11]).collect();
    assert_eq!(marks, ["+", "+", " "], "{text}");
}
