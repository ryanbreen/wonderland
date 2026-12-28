//! What the suite cannot hold: the reference refuses a file that is not a regular one.
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn look(args: &[&str], text: &str) -> (Option<i32>, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_look"));
    command.args(args).arg("/dev/stdin");
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut look = command.spawn().unwrap();
    look.stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let output = look.wait_with_output().unwrap();
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

#[test]
fn a_pipe_is_read_from_its_start() {
    assert_eq!(look(&["app"], "apple\npear\n"), (Some(0), "apple\n".into()));
    assert_eq!(look(&["zoo"], "apple\npear\n"), (Some(1), String::new()));
}
