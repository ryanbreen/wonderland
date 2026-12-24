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

/// A program that does not read the settings is refused, also behind a script.
#[test]
fn other_programs_are_refused() {
    let root = std::env::temp_dir().join(format!("stdbuf-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let script = root.join("script");
    std::fs::write(&script, "#!/bin/sh\necho ran\n").unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&script, mode).unwrap();
    let run = |command: &std::ffi::OsStr| {
        Command::new(env!("CARGO_BIN_EXE_stdbuf"))
            .env("LC_ALL", "C.UTF-8")
            .arg("-oL")
            .arg(command)
            .arg("--version")
            .output()
            .unwrap()
    };
    for command in ["sh".as_ref(), script.as_os_str()] {
        let output = run(command);
        assert_eq!(output.status.code(), Some(125));
        assert_eq!(output.stdout, b"");
        let text = String::from_utf8(output.stderr).unwrap();
        let name = command.to_str().unwrap();
        assert_eq!(
            text,
            format!(
                "stdbuf: cannot set the buffering of ‘{name}’: it does not read the settings\n"
            )
        );
    }
    assert!(run(env!("CARGO_BIN_EXE_stdbuf").as_ref()).status.success());
    std::fs::remove_dir_all(root).unwrap();
}
