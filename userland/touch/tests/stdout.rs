//! What - names when standard output is closed, which no case of the suite can do: its
//! closed output is open for reading.
use std::process::Command;

#[test]
fn a_closed_output_has_no_times() {
    let run = |args: &str| {
        let script = format!("exec \"$0\" {args} - >&-");
        let touch = env!("CARGO_BIN_EXE_touch");
        let done = Command::new("sh")
            .args(["-c", &script, touch])
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        (done.status.code(), String::from_utf8(done.stderr).unwrap())
    };
    let (status, said) = run("");
    assert_eq!(status, Some(1));
    assert_eq!(said, "touch: setting times of '-': Bad file descriptor\n");
    assert_eq!(run("-c"), (Some(0), String::new()));
}
