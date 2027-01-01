//! The end of the log's reader. This test is alone in its process: a program that another test
//! starts at the same moment could have a copy of the reader, which keeps it open.
mod site;
use std::process::Command;

#[test]
fn the_run_ends_with_the_reader_of_the_log() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let run = Command::new(env!("CARGO_BIN_EXE_wget"))
        .args([
            "--no-config",
            "--no-hsts",
            "--no-proxy",
            "-O",
            "-",
            &site::site(),
        ])
        .stderr(writer)
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(1));
    assert!(run.stdout.is_empty());
}
