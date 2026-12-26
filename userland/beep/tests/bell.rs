//! macOS and FreeBSD have no device that plays, so beep rings the terminal's bell there.
#![cfg(any(target_os = "macos", target_os = "freebsd"))]
use std::process::Command;

#[test]
fn the_bell_rings_once_for_each_tone() {
    let out = Command::new(env!("CARGO_BIN_EXE_beep"))
        .args(["-f", "523.25", "-l", "1", "-r", "3", "-d", "0"])
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"\x07\x07\x07");
    assert!(out.stderr.is_empty() && out.status.success());
}
