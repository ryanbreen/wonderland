//! What the suite cannot give: input that does not wait.
use std::{
    io::{Read, Write},
    os::fd::AsFd,
    process::{Command, Stdio},
    thread::sleep,
    time::Duration,
};

/// Another program can leave the standard input so that a read with nothing there fails. The
/// commands that come later run all the same.
#[test]
fn commands_come_from_input_that_does_not_wait() {
    let (input, mut commands) = std::io::pipe().unwrap();
    bu_sys::nonblocking(input.as_fd()).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_dash"))
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    commands.write_all(b"echo one; ec").unwrap();
    sleep(Duration::from_millis(100));
    commands.write_all(b"ho two\nexit 3\n").unwrap();
    let mut output = String::new();
    let mut shown = child.stdout.take().unwrap();
    shown.read_to_string(&mut output).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(3), "{output}");
    assert_eq!(output, "one\ntwo\n");
}
