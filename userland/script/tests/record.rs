//! Exercise artifacts the screen comparison cannot observe.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use std::{
    fs,
    io::Write,
    os::unix::process::ExitStatusExt,
    process::{Command, Stdio},
};

#[test]
fn append_keeps_old_bytes_and_times_only_new_data() {
    let dir = std::env::temp_dir().join(format!("record-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("log"), b"previous\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_script"))
        .current_dir(&dir)
        .env("SHELL", "/bin/sh")
        .args(["-qa", "-T", "times", "-c", "echo abc", "log"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"abc\r\n");
    let log = fs::read(dir.join("log")).unwrap();
    assert!(log.starts_with(b"previous\nScript started on "));
    assert!(log
        .windows(result.stdout.len())
        .any(|bytes| bytes == result.stdout));
    let times = fs::read_to_string(dir.join("times")).unwrap();
    let count: usize = times
        .lines()
        .map(|line| line.split_once(' ').unwrap().1.parse::<usize>().unwrap())
        .sum();
    assert_eq!(count, 5);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn hidden_input_and_output_share_one_timeline() {
    let dir = std::env::temp_dir().join(format!("streams-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_script"))
        .current_dir(&dir)
        .env("SHELL", "/bin/sh")
        .args([
            "-q",
            "-B",
            "both",
            "-T",
            "times",
            "-E",
            "never",
            "-c",
            "read line; echo ok",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"x\xff\n").unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"ok\r\n");
    let log = fs::read(dir.join("both")).unwrap();
    let mut body = log.splitn(2, |b| *b == b'\n').nth(1).unwrap();
    let mut input = Vec::new();
    let mut output = Vec::new();
    for line in fs::read_to_string(dir.join("times")).unwrap().lines() {
        let mut words = line.split_whitespace();
        let dest = match words.next() {
            Some("I") => &mut input,
            Some("O") => &mut output,
            _ => continue,
        };
        let n = words.nth(1).unwrap().parse::<usize>().unwrap();
        dest.extend_from_slice(&body[..n]);
        body = &body[n..];
    }
    assert_eq!(input, b"x\xff\n");
    assert_eq!(output, b"ok\r\n");
    assert!(body.starts_with(b"\nScript done on "));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn output_limit_reports_why_recording_ended() {
    let dir = std::env::temp_dir().join(format!("limit-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_script"))
        .current_dir(&dir)
        .env("SHELL", "/bin/sh")
        .args(["-o", "2", "-c", "echo over", "out"])
        .output()
        .unwrap();
    let log = fs::read_to_string(dir.join("out")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.ends_with(
        b"over\r\nScript terminated, max output files size 2 exceeded.\nScript done.\n"
    ));
    assert!(log.ends_with(" [<max output size exceeded>]\n"));
}

#[test]
fn terminating_recorder_does_not_report_cleanup_as_shell_exit() {
    use std::io::Read;
    let dir = std::env::temp_dir().join(format!("signal-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_script"))
        .current_dir(&dir)
        .env("SHELL", "/bin/sh")
        .args(["-qe", "-c", "printf ready; exec sleep 5", "out"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = [0; 5];
    child
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut ready)
        .unwrap();
    assert_eq!(&ready, b"ready");
    bu_sys::process::kill(child.id() as i32, bu_sys::signal::SIGTERM).unwrap();
    let result = child.wait_with_output().unwrap();
    let log = fs::read_to_string(dir.join("out")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        result.stderr,
        b"\nSession terminated, killing shell... ...killed.\n"
    );
    assert!(log.ends_with(" [COMMAND_EXIT_CODE=\"0\"]\n"));
}

#[test]
fn input_only_timing_identifies_the_stream() {
    let dir = std::env::temp_dir().join(format!("input-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_script"))
        .current_dir(&dir)
        .env("SHELL", "/bin/sh")
        .args(["-q", "-I", "in", "-T", "times", "-c", "read line"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"x\n").unwrap();
    assert!(child.wait().unwrap().success());
    let times = fs::read_to_string(dir.join("times")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(times.contains("H 0.000000 INPUT_LOG in\n"), "{times}");
    assert!(times
        .lines()
        .any(|s| s.starts_with("I ") && s.ends_with(" 2")));
    assert!(times.ends_with("H 0.000000 EXIT_CODE 0\n"));
}

#[test]
fn a_reader_that_leaves_gets_a_whole_log() {
    let dir = std::env::temp_dir().join(format!("reader-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let status = Command::new(env!("CARGO_BIN_EXE_script"))
        .current_dir(&dir)
        .env("SHELL", "/bin/sh")
        .args(["-q", "-c", "echo abc; exec sleep 60", "log"])
        .stdout(writer)
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(bu_sys::signal::SIGPIPE));
    let log = fs::read_to_string(dir.join("log")).unwrap();
    assert!(log.contains("abc\r\n\nScript done on "), "{log}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_timing_record_that_nobody_reads_is_a_failure() {
    let dir = std::env::temp_dir().join(format!("timing-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut script = Command::new(env!("CARGO_BIN_EXE_script"));
    script
        .current_dir(&dir)
        .env("SHELL", "/bin/sh")
        .args(["-q", "-t", "-c", "echo hello", "log"])
        .stderr(writer);
    // This process ignores SIGPIPE, as Rust sets it, and so does its child.
    let result = bu_sys::preserve_sigpipe(&mut script).output().unwrap();
    let log = fs::read_to_string(dir.join("log")).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(result.stdout, b"hello\r\n");
    assert!(log.contains("hello\r\n\nScript done on "), "{log}");
}

#[test]
fn the_first_line_names_the_terminal() {
    let dir = std::env::temp_dir().join(format!("terminal-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let program = env!("CARGO_BIN_EXE_script");
    let inside = format!("stty rows 33 cols 90; tty > name; '{program}' -qc true log");
    let status = Command::new(program)
        .current_dir(&dir)
        .env("SHELL", "/bin/sh")
        .env("TERM", "vt100")
        .args(["-qc", &inside, "/dev/null"])
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    let [log, name] = ["log", "name"].map(|file| fs::read_to_string(dir.join(file)).unwrap());
    let end = format!(
        "[COMMAND=\"true\" TERM=\"vt100\" TTY=\"{}\" COLUMNS=\"90\" LINES=\"33\"]",
        name.trim_end()
    );
    assert!(log.lines().next().unwrap().ends_with(&end), "{log}");
    fs::remove_dir_all(&dir).unwrap();
}
