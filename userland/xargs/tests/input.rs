//! What xargs does while its input stays open.
use std::{
    io::Write,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

#[test]
fn a_command_that_aborts_ends_xargs_before_more_input_comes() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xargs"))
        .args(["-n1", "sh", "-c", "exit 255"])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"job\n").unwrap();
    let start = Instant::now();
    let mut status = None;
    while status.is_none() && start.elapsed() < Duration::from_secs(20) {
        sleep(Duration::from_millis(5));
        status = child.try_wait().unwrap();
    }
    drop(input);
    child.wait().unwrap();
    assert_eq!(status.and_then(|status| status.code()), Some(124));
}
