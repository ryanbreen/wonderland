//! The suite's worker cannot tell whether a number came along with a signal, so
//! this only checks that -q sends the signal. macOS has no sigqueue(3).
#![cfg(not(target_os = "macos"))]
use std::{os::unix::process::ExitStatusExt, process::Command};

#[test]
fn a_queued_signal_arrives() {
    for args in [
        &["-USR1", "-q", "4"][..],
        &["-USR1", "--queue=4"],
        &["-q4", "-s", "USR1"],
    ] {
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let status = Command::new(env!("CARGO_BIN_EXE_kill"))
            .args(args)
            .arg(child.id().to_string())
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
        let signal = child.wait().unwrap().signal();
        assert_eq!(signal, Some(bu_sys::signal::SIGUSR1), "{args:?}");
    }
}
