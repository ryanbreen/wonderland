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

/// Text of several pieces, whose last lines are longer than one.
#[test]
fn what_is_left_out_stays_for_the_next_reader() {
    let name = std::env::temp_dir().join(format!("head-rest-{}", std::process::id()));
    let long = "x".repeat(70_000);
    let text = format!("skipped\n{}{long}\n\n{long}", "a line\n".repeat(20_000));
    std::fs::write(&name, &text).unwrap();
    // How many lines are left out, and where they start.
    let body = text.len() - 8;
    for (count, shown) in [
        ("-0", body),
        ("-1", body - 70_000),
        ("-2", body - 70_001),
        ("-3", 140_000),
        ("-4", 139_993),
        ("-20002", 7),
        ("-20003", 0),
        ("-99999999999999999999", 0),
    ] {
        let mut file = std::fs::File::open(&name).unwrap();
        file.read_exact(&mut [0; 8]).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_head"))
            .args(["-n", count])
            .stdin(file.try_clone().unwrap())
            .output()
            .unwrap();
        assert!(
            out.status.success() && out.stdout == text.as_bytes()[8..8 + shown],
            "{count}"
        );
        let mut rest = Vec::new();
        file.read_to_end(&mut rest).unwrap();
        assert!(rest == text.as_bytes()[8 + shown..], "{count}");
    }
    std::fs::remove_file(&name).unwrap();
}

#[test]
fn a_pipe_is_read_by_eight_kib() {
    let script = "\"$1\" -n 1 > /dev/null; wc -c";
    let mut shell = Command::new("sh")
        .args(["-c", script, "sh", env!("CARGO_BIN_EXE_head")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // A pipe holds at least this much, so it is all there before head reads.
    let _ = shell.stdin.take().unwrap().write_all(&[b'\n'; 12_000]);
    let left = String::from_utf8(shell.wait_with_output().unwrap().stdout).unwrap();
    assert_eq!(left.trim(), "3808");
}
