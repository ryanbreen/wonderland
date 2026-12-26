//! What the suite cannot set up: a reader that has gone, and the second name of the program.
use std::{
    io::Read,
    os::unix::{fs::symlink, process::CommandExt},
    process::{Command, Stdio},
};

const PROGRAM: &str = env!("CARGO_BIN_EXE_dos2unix");

#[test]
fn a_reader_that_has_gone_is_a_failure_also_when_quiet() {
    let text = std::env::temp_dir().join(format!("dos2unix-status-{}", std::process::id()));
    std::fs::write(&text, "a line of text\r\n".repeat(100_000)).unwrap();
    for option in ["-qO", "-qi"] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut child = Command::new("sh")
            .args(["-c", "trap '' PIPE; exec \"$@\"", "sh", PROGRAM, option])
            .arg(&text)
            .stdout(writer)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        let mut messages = child.stderr.take().unwrap();
        messages.read_to_string(&mut said).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(1), "{option}");
        assert_eq!(said, "dos2unix: write error: Broken pipe\n", "{option}");
    }
    std::fs::remove_file(text).unwrap();
}

#[test]
fn mac2unix_converts_the_line_breaks_of_a_mac() {
    let input = std::env::temp_dir().join(format!("mac2unix-{}", std::process::id()));
    let link = input.with_extension("link");
    std::fs::write(&input, "a\rb\r\nc\n").unwrap();
    symlink(PROGRAM, &link).unwrap();
    for name in ["mac2unix", "/usr/bin/mac2unix"] {
        let output = Command::new(&link).arg0(name).arg("-vO").arg(&input).output().unwrap();
        assert_eq!(output.stdout, b"a\nb\r\nc\n");
        let said = String::from_utf8(output.stderr).unwrap();
        assert!(said.starts_with("mac2unix: Converted 1 out of 3 line breaks.\n"), "{said}");
    }
    std::fs::remove_file(input).unwrap();
    std::fs::remove_file(link).unwrap();
}
