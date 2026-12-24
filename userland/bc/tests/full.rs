//! /dev/full, whose writes fail, is Linux's.
#![cfg(target_os = "linux")]
use std::io::{Read, Write};
use std::process::{Command, Stdio};

/// A loop that prints ends when its output cannot be written.
#[test]
fn failed_output_ends_a_loop() {
    let full = std::fs::File::options()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_bc"))
        .stdin(Stdio::piped())
        .stdout(full)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"while(1) 1\n")
        .unwrap();
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed().as_secs() > 20 {
            child.kill().unwrap();
            panic!("bc goes on after its output failed");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let mut errors = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut errors)
        .unwrap();
    assert_eq!(status.code(), Some(1));
    assert_eq!(errors.lines().count(), 1, "{errors}");
}
