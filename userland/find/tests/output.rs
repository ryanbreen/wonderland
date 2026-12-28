//! /dev/full, whose writes fail, is Linux's.
#![cfg(target_os = "linux")]
use std::{fs::File, process::Command};

/// The other actions go on without standard output, and that is told once and not for each
/// file. As the original does, find then says at its end that a write failed.
#[test]
fn an_output_that_fails_stops_no_other_action() {
    let root = std::env::temp_dir().join(format!("find-full-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    // More names than one block of output holds.
    for i in 0..2000 {
        File::create(root.join(format!("a-name-of-some-length-{i}"))).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_find"))
        .arg(&root)
        .args(["-type", "f", "-print", "-delete"])
        .env("LC_ALL", "C.UTF-8")
        .stdout(File::options().write(true).open("/dev/full").unwrap())
        .output()
        .unwrap();
    let left = std::fs::read_dir(&root).unwrap().count();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!((output.status.code(), left), (Some(1), 0));
    let told = "find: ‘standard output’: No space left on device\n\
                find: write error: No space left on device\n";
    assert_eq!(String::from_utf8_lossy(&output.stderr), told);
}
