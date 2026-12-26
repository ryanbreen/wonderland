//! All but the last lines, of a pipe that is still open and of a file that grows.
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

#[test]
fn a_line_comes_as_soon_as_enough_lines_follow() {
    let mut head = Command::new(env!("CARGO_BIN_EXE_head"))
        .args(["-n", "-1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = head.stdin.take().unwrap();
    let mut output = head.stdout.take().unwrap();
    let mut line = [0; 2];
    for text in ["a\nb\n", "c\n", "d\ne"] {
        input.write_all(text.as_bytes()).unwrap();
        output.read_exact(&mut line).unwrap();
    }
    assert_eq!(&line, b"c\n");
    drop(input);
    let mut rest = Vec::new();
    output.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b"d\n");
    assert!(head.wait().unwrap().success());
}

#[test]
fn a_file_can_get_its_own_lines() {
    let log = std::env::temp_dir().join(format!("head-itself-{}", std::process::id()));
    std::fs::write(&log, "a line\n".repeat(20_000)).unwrap();
    // Without an end, this stops at the limit.
    let status = Command::new("sh")
        .args(["-c", "ulimit -f 2048; \"$0\" -n -1 \"$1\" >> \"$1\""])
        .arg(env!("CARGO_BIN_EXE_head"))
        .arg(&log)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    assert_eq!(std::fs::metadata(&log).unwrap().len(), 7 * 39_999);
    std::fs::remove_file(&log).unwrap();
}
