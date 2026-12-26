#![cfg(not(target_os = "breenix"))]
use std::process::Command;

#[test]
fn other_systems_have_nothing_to_play_on() {
    let out = Command::new(env!("CARGO_BIN_EXE_tones")).output().unwrap();
    assert_eq!(
        out.stderr,
        b"tones: this needs Breenix and its sound device\n"
    );
    assert!(out.stdout.is_empty());
    assert_eq!(out.status.code(), Some(1));
}
