//! Status 125 is also what a failed container gives, so these outputs of
//! Debian 13's stdbuf are compared here and not in the suite.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn wrong_modes_are_named() {
    let hint = "Try 'stdbuf --help' for more information.\n";
    for (args, message) in [
        (
            &["-o", "1Q", "true"][..],
            "stdbuf: invalid mode ‘1Q’: Value too large for defined data type\n".to_string(),
        ),
        (
            &["-o", "X", "true"],
            "stdbuf: invalid mode ‘X’\n".to_string(),
        ),
        (
            &["-i", "L", "true"],
            format!("stdbuf: line buffering stdin is meaningless\n{hint}"),
        ),
        (&["-o", "0"], format!("stdbuf: missing operand\n{hint}")),
        (&[], format!("stdbuf: missing operand\n{hint}")),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_stdbuf"))
            .env("LC_ALL", "C.UTF-8")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(125), "{args:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert_eq!(text, message, "{args:?}");
    }
}

/// A pipe is no program, and nobody writes to this one.
#[test]
fn a_fifo_is_not_waited_for() {
    let path = std::env::temp_dir().join(format!("stdbuf-fifo-{}", std::process::id()));
    let mut make = Command::new("mkfifo");
    let made = make.args(["-m", "755"]).arg(&path).status();
    assert!(made.unwrap().success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_stdbuf"))
        .arg("-oL")
        .arg(&path)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let limit = Instant::now() + Duration::from_secs(20);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(status) => break Some(status),
            None if Instant::now() > limit => break None,
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let _ = child.kill();
    std::fs::remove_file(path).unwrap();
    assert_eq!(status.and_then(|s| s.code()), Some(126));
}

/// Debian 13's programs take the settings through their own loader and C library, and
/// so does a program that another one starts after it closed its descriptors. That one
/// needs the file in the home folder. Without the settings, cut writes its first line at
/// its end.
#[cfg(target_os = "linux")]
#[test]
fn other_programs_obey() {
    use std::io::{BufRead, BufReader, Write};
    let home = std::env::var_os("HOME").unwrap();
    let closing = "(exec 900>&-; exec cut -c1); true";
    for (home, command) in [
        ("/nowhere".as_ref(), &["cut", "-c1"][..]),
        ("/nowhere".as_ref(), &["sh", "-c", "cut -c1"]),
        (home.as_os_str(), &["cut", "-c1"]),
        (home.as_os_str(), &["bash", "-c", closing]),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_stdbuf"))
            .env("HOME", home)
            .arg("-oL")
            .args(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"xyz\n").unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (sent, first) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            let _ = sent.send(line);
        });
        let line = first.recv_timeout(Duration::from_secs(10));
        drop(input);
        let end = child.wait_with_output().unwrap();
        reader.join().unwrap();
        assert_eq!(line.as_deref(), Ok("x\n"), "{command:?}");
        assert!(end.status.success());
    }
}

/// A program that does not read the settings runs after a warning, also behind a script.
#[cfg(not(target_os = "linux"))]
#[test]
fn other_programs_run_after_a_warning() {
    let root = std::env::temp_dir().join(format!("stdbuf-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let script = root.join("script");
    std::fs::write(&script, "#!/bin/sh\necho $_STDBUF_O; exit 3\n").unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&script, mode).unwrap();
    let run = |command: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_stdbuf"))
            .env("LC_ALL", "C.UTF-8")
            .arg("-oL")
            .args(command)
            .output()
            .unwrap()
    };
    let script = script.to_str().unwrap();
    for command in [&["sh", script][..], &[script]] {
        let output = run(command);
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"L\n");
        let text = String::from_utf8(output.stderr).unwrap();
        let name = command[0];
        assert_eq!(
            text,
            format!(
                "stdbuf: warning: ‘{name}’ does not read the settings, and buffers as it \
                 always does\n"
            )
        );
    }
    let ours = run(&[env!("CARGO_BIN_EXE_stdbuf"), "--version"]);
    assert!(ours.status.success() && ours.stderr.is_empty());
    // Breenix's loader gives a program the C library that reads them.
    std::fs::write(script, b"\x7fELF /lib/ld-breenix.so").unwrap();
    let linked = run(&[script]);
    let text = String::from_utf8(linked.stderr).unwrap();
    assert!(!text.contains("does not read the settings"), "{text}");
    std::fs::remove_dir_all(root).unwrap();
}
