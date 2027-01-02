//! `--run-tests` with a file of tests that goes on.
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn a_limit_ends_tests_that_still_come() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_jq"))
        .args(["--run-tests", "--skip", "1", "--take", "1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // The input stays open until the program has ended.
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(b".\n1\n1\n\n.\n2\n2\n\n.\n3\n3\n\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    drop(input);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.starts_with("Skipped 1 tests\nTest #2: '.' at line number 5\n"),
        "{text}"
    );
    assert!(
        text.ends_with("1 of 1 tests passed (0 malformed, 1 skipped)\n"),
        "{text}"
    );
}
