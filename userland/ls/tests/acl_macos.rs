//! macOS has access control lists of its own, which only its chmod writes.
#![cfg(target_os = "macos")]
use std::{fs, process::Command};

#[test]
fn a_list_shows_after_the_mode() {
    let root = std::env::temp_dir().join(format!("ls-acl-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for name in ["gone", "listed", "plain"] {
        fs::write(root.join(name), "").unwrap();
    }
    let chmod = |args: &[&str]| {
        let mut chmod = Command::new("/bin/chmod");
        assert!(chmod.args(args).current_dir(&root).status().unwrap().success());
    };
    chmod(&["+a", "everyone deny delete", "gone", "listed"]);
    chmod(&["-a#", "0", "gone"]);
    let output = Command::new(env!("CARGO_BIN_EXE_ls"))
        .arg("-l")
        .current_dir(&root)
        .output()
        .unwrap();
    chmod(&["-N", "listed"]);
    fs::remove_dir_all(&root).unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let marks: Vec<_> = text.lines().skip(1).map(|line| &line[10..11]).collect();
    assert_eq!(marks, [" ", "+", " "], "{text}");
}
