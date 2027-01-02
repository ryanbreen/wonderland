//! What the cases of the suite cannot show, because their programs run from a folder of their own.
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn a_program_is_found_without_a_path() {
    let mut make = Command::new(env!("CARGO_BIN_EXE_make"))
        .args(["-s", "-f", "-"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    make.stdin.take().unwrap().write_all(b"all: ; @echo one\n").unwrap();
    let done = make.wait_with_output().unwrap();
    assert!(done.status.success());
    assert_eq!(done.stdout, b"one\n");
}
