//! What comes of a line that never ends, while it still comes.
use std::io::{Read, Write};
use std::process::{Command, Stdio};

#[test]
fn a_line_without_an_end_goes_on_as_it_comes() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fold"))
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // The input stays open until the first part has come back.
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let sent = std::thread::spawn(move || {
        input
            .write_all("\u{e9}a\tb ".repeat(200_000).as_bytes())
            .unwrap();
        input
    });
    let mut first = [0; 16];
    output.read_exact(&mut first).unwrap();
    let mut all = first.to_vec();
    let rest = std::thread::spawn(move || {
        let mut rest = Vec::new();
        output.read_to_end(&mut rest).unwrap();
        rest
    });
    drop(sent.join().unwrap());
    all.extend(rest.join().unwrap());
    assert!(child.wait().unwrap().success());
    let text = String::from_utf8(all).unwrap();
    assert_eq!(text.matches('\u{e9}').count(), 200_000);
    assert!(text.starts_with("\u{e9}a\tb \u{e9}a") && text.lines().count() > 10_000);
}

/// Every carriage return begins again in the first column: no line is ever full.
#[test]
fn what_is_settled_does_not_wait() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fold"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let sent = std::thread::spawn(move || {
        input.write_all(&b"tick\r".repeat(40_000)).unwrap();
        input
    });
    let mut first = [0; 5];
    output.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"tick\r");
    let rest =
        std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()).unwrap());
    drop(sent.join().unwrap());
    rest.join().unwrap();
    assert!(child.wait().unwrap().success());
}
