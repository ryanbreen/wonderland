//! What happens to the text when the shell ends a nano that is stopped.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
use bu_sys::{
    launch, process,
    signal::{kill, SIGCONT, SIGHUP, SIGTERM},
};
use std::{
    fs,
    io::{Read, Write},
    process::Command,
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(10);

/// Type into a new nano, stop it, and end it by this signal.
fn end_while_stopped(signal: i32) {
    let folder = std::env::temp_dir().join(format!("nano-stopped-{signal}-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("doc"), "first\n").unwrap();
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
    let mut child = command.spawn().unwrap();
    let pid = child.id() as i32;
    // The terminal's reader ends with the terminal.
    let mut keys = terminal.try_clone().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut seen = Vec::new();
        let mut bytes = [0; 4096];
        while let Ok(count @ 1..) = terminal.read(&mut bytes) {
            seen.extend(&bytes[..count]);
            let _ = tell.send(seen.clone());
        }
    });
    let until = |text: &str| {
        let shown = |seen: &Vec<u8>| seen.windows(text.len()).any(|at| at == text.as_bytes());
        while !shown(&told.recv_timeout(LIMIT).unwrap()) {}
    };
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
