//! What is not saved stays when the program that reads a copy of some bytes goes before its end.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
use bu_sys::{launch, process};
use std::{
    fs,
    io::{Read, Write},
    process::Command,
    thread,
    time::Duration,
};

#[test]
fn a_reader_that_goes_leaves_the_changed_bytes() {
    let folder = std::env::temp_dir().join(format!("hexedit-reader-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    // More than a pipe holds, so that the reader goes before the end.
    fs::write(folder.join("data"), vec![b'a'; 1 << 20]).unwrap();
    let fifo = folder.join("fifo");
    assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    let (mut terminal, theirs) = process::terminal_pair().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_hexedit"));
    command
        .arg("data")
        .env("TERM", "xterm")
        .current_dir(&folder)
        .stdin(theirs.try_clone().unwrap())
        .stdout(theirs.try_clone().unwrap())
        .stderr(theirs);
    launch::new_session(&mut command, true);
    let mut child = command.spawn().unwrap();
    let mut keys = terminal.try_clone().unwrap();
    // The terminal's reader ends with the terminal.
    let (tell, told) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut seen = Vec::<u8>::new();
        let mut bytes = [0; 4096];
        while let Ok(count @ 1..) = terminal.read(&mut bytes) {
            seen.extend(&bytes[..count]);
            let _ = tell.send(seen.clone());
        }
    });
    let until = |text: &str| loop {
        let seen = told.recv_timeout(Duration::from_secs(10)).expect(text);
        if seen.windows(text.len()).any(|at| at == text.as_bytes()) {
            break;
        }
    };
    until("0x0/0x100000");
    // One byte changes, and the whole file is copied.
    keys.write_all(b"62<\0>\x1bw\x1by").unwrap();
    until("File name:");
    keys.write_all(b"fifo\r").unwrap();
    until("File exists");
    keys.write_all(b"y").unwrap();
    fs::File::open(&fifo).unwrap().read_exact(&mut [0]).unwrap();
    until("Broken pipe");
    // A key for the message, one to save, and one to leave.
    keys.write_all(b" \x17\x18").unwrap();
    assert!(child.wait().unwrap().success());
    assert!(fs::read(folder.join("data")).unwrap().starts_with(b"baaa"));
    fs::remove_dir_all(&folder).unwrap();
}
