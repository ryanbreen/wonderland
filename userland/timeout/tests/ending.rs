//! A parent program can tell a signal from a status above 128.
use std::{os::unix::process::ExitStatusExt, process::Command};

#[test]
fn ends_as_the_command_did() {
    let end = |args: &[&str]| {
        let status = Command::new(env!("CARGO_BIN_EXE_timeout")).args(args).status().unwrap();
        (status.signal(), status.code())
    };
    // As Debian's timeout, coreutils 9.7-3, was seen to end.
    assert_eq!(end(&["9", "sh", "-c", "kill -TERM $$"]), (Some(15), None));
    assert_eq!(end(&["-f", "9", "sh", "-c", "kill -SEGV $$"]), (Some(11), None));
    assert_eq!(end(&["-s", "KILL", ".1", "sleep", "9"]), (Some(9), None));
    // Past the time, a status says so.
    assert_eq!(end(&["-f", "-s", "KILL", ".1", "sleep", "9"]), (None, Some(137)));
    assert_eq!(end(&["-p", ".1", "sleep", "9"]), (None, Some(143)));
    // The command ends by KILL then, but not from here.
    let own = "trap 'kill -KILL $$' TERM; while :; do sleep .02; done";
    assert_eq!(end(&[".2", "sh", "-c", own]), (None, Some(137)));
}
