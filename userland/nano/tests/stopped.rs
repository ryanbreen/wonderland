//! What happens to the text when the shell ends a nano that is stopped, and when a command reads
//! only a part of it.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
use bu_sys::{
    launch, process,
    signal::{kill, SIGCONT, SIGHUP, SIGTERM},
};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(10);

/// A new folder with this text in `doc`, and a nano that shows it: what types into its terminal, and
/// what waits until the terminal gets a text.
fn open(name: &str, text: &str) -> (PathBuf, Child, fs::File, impl FnMut(&str)) {
    let folder = std::env::temp_dir().join(format!("nano-{name}-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("doc"), text).unwrap();
    let (mut terminal, theirs) = process::terminal_pair().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_nano"));
    command
        .args(["-I", "doc"])
        .env("TERM", "xterm")
        .current_dir(&folder)
        .stdin(theirs.try_clone().unwrap())
        .stdout(theirs.try_clone().unwrap())
        .stderr(theirs);
    launch::new_session(&mut command, true);
    let child = command.spawn().unwrap();
    // The terminal's reader ends with the terminal.
    let keys = terminal.try_clone().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut seen = Vec::new();
        let mut bytes = [0; 4096];
        while let Ok(count @ 1..) = terminal.read(&mut bytes) {
            seen.extend(&bytes[..count]);
            let _ = tell.send(seen.clone());
        }
    });
    let until = move |text: &str| {
        let shown = |seen: &Vec<u8>| seen.windows(text.len()).any(|at| at == text.as_bytes());
        while !shown(&told.recv_timeout(LIMIT).unwrap()) {}
    };
    (folder, child, keys, until)
}

/// Type into a new nano, stop it, and end it by this signal.
fn end_while_stopped(signal: i32) {
    let (folder, mut child, mut keys, mut until) = open(&format!("stopped-{signal}"), "first\n");
    let pid = child.id() as i32;
    until("Read 1 line");
    keys.write_all(b"new \x14\x1a").unwrap();
    until("return to nano.");
    // The message comes right before the stop.
    thread::sleep(Duration::from_millis(200));
    kill(pid, signal).unwrap();
    kill(pid, SIGCONT).unwrap();
    let end = Instant::now() + LIMIT;
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "nano did not end");
        thread::sleep(Duration::from_millis(10));
    }
    let kept = fs::read(folder.join("doc.save"));
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(kept.unwrap(), b"new first\n");
}

#[test]
fn a_shell_that_ends_a_stopped_nano_leaves_its_text() {
    end_while_stopped(SIGHUP);
    end_while_stopped(SIGTERM);
}

#[test]
fn a_command_that_reads_no_more_leaves_nano_and_its_text() {
    // More than a pipe holds, so that the command ends before nano has written it all.
    let (folder, mut child, mut keys, mut until) = open("filter", &"some text\n".repeat(100_000));
    until("Read 100000 lines");
    // The command, its end undone, and a save.
    keys.write_all(b"\x14|head -n 2\r\x1bu\x13").unwrap();
    until("Wrote 100000 lines");
    keys.write_all(b"\x18").unwrap();
    assert!(child.wait().unwrap().success());
    fs::remove_dir_all(&folder).unwrap();
}
