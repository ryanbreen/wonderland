//! What chpst gives the program, where no captured case can show it.
use std::process::{Command, Output, Stdio};

fn chpst(args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chpst"));
    cmd.args(args).stdin(Stdio::null());
    cmd
}

fn text(out: Output) -> String {
    String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
}

#[test]
fn argument_zero_and_closed_input() {
    let out = chpst(&["-b", "zero", "sh", "-c", "echo $0"])
        .output()
        .unwrap();
    assert_eq!(text(out), "zero\n");
    // Without its input, the program's first new descriptor is 0.
    let out = chpst(&["-0", "sh", "-c", "read a 2>/dev/null || echo closed"]);
    assert_eq!(text({ out }.output().unwrap()), "closed\n");
}

#[test]
fn the_program_holds_the_lock() {
    let path = std::env::temp_dir().join(format!("chpst-lock-{}", std::process::id()));
    let lock = path.to_str().unwrap();
    let mut first = chpst(&["-l", lock, "cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // An answer from cat shows that it runs, and so that chpst has the lock.
    use std::io::{Read, Write};
    let mut input = first.stdin.take().unwrap();
    input.write_all(b"x").unwrap();
    first.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
    let out = chpst(&["-L", lock, "echo", "ran"]).output().unwrap();
    assert_eq!(out.status.code(), Some(111));
    assert_eq!(
        text(out),
        format!("chpst: fatal: unable to lock: {lock}: temporary failure\n")
    );
    let second = chpst(&["-l", lock, "echo", "ran"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(input);
    assert!(first.wait().unwrap().success());
    assert_eq!(text(second.wait_with_output().unwrap()), "ran\n");
    std::fs::remove_file(path).unwrap();
}

/// Only root may change the user. For anyone else this must stop the program.
#[test]
fn a_refused_user_runs_nothing() {
    if bu_sys::user_ids().1 == 0 {
        let out = chpst(&["-u", ":54321:54322", "id", "-G"]).output().unwrap();
        return assert_eq!(text(out), "54322\n");
    }
    for user in [":0:0", "root"] {
        let out = chpst(&["-u", user, "echo", "ran"]).output().unwrap();
        assert_eq!((out.status.code(), out.stdout.len()), (Some(111), 0));
    }
}
