//! psh is sh and ash too, and login(1) puts a dash before the name of a shell.
use std::{os::unix::process::CommandExt, process::Command};

#[test]
fn each_name_starts_the_shell() {
    for name in ["psh", "-psh", "sh", "-sh", "ash", "/bin/sh"] {
        let mut shell = Command::new(env!("CARGO_BIN_EXE_psh"));
        let out = shell.arg0(name).args(["-c", "echo \"$0\""]).output().unwrap();
        assert!(out.status.success(), "{name}: {out:?}");
        assert_eq!(out.stdout, format!("{name}\n").as_bytes(), "{name}");
    }
}
