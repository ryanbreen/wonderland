use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn loose_status_continues_after_an_error() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ed"))
        .args(["-l", "-s"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"a\none\n.\ns/zip/x/\n1s/one/X/p\nQ\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"?\nX\n");
}

/// Commands from a pipe go on after an error, and the status keeps it. The
/// same commands from a file stop. Both are what the original does.
#[test]
fn a_pipe_goes_on_after_an_error() {
    let commands = std::env::temp_dir().join(format!("ed-commands-{}", std::process::id()));
    std::fs::write(&commands, "a\none\n.\n9p\n1p\nQ\n").unwrap();
    let mut ed = Command::new("sh");
    let script = ed
        .args(["-c", "cat \"$1\" | \"$0\" -s; echo $?; \"$0\" -s < \"$1\"; echo $?"])
        .arg(env!("CARGO_BIN_EXE_ed"))
        .arg(&commands);
    let output = script.stderr(Stdio::null()).output().unwrap();
    std::fs::remove_file(commands).unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "?\none\n1\n?\n1\n");
}
