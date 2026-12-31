//! A terminal shows what is typed again, however the question on it ends.
#![cfg(not(target_os = "breenix"))]
use bu_sys::{
    identity::session::terminal_name,
    process::terminal_pair,
    signal::{kill, SIGTERM},
    terminal::lflag,
    terminal_attributes,
};
use std::{
    io::{Read, Write},
    os::fd::{AsFd, AsRawFd},
    path::Path,
    process::{Command, Stdio},
};

/// Read until these bytes come.
fn until(from: &mut impl Read, want: &[u8]) {
    let (mut all, mut byte) = (Vec::new(), [0]);
    while !all.ends_with(want) {
        assert_eq!(from.read(&mut byte).unwrap(), 1, "no {want:?} in {all:?}");
        all.push(byte[0]);
    }
}

#[test]
fn it_is_as_it_was() {
    let (master, slave) = terminal_pair().unwrap();
    let echoes = || terminal_attributes(slave.as_fd()).unwrap().c_lflag & lflag::ECHO != 0;
    let name = Path::new("/dev").join(terminal_name(slave.as_raw_fd()).unwrap());
    let mut screen = master.try_clone().unwrap();
    assert!(echoes());
    for signal in [None, Some(SIGTERM)] {
        let mut own = Command::new(env!("CARGO_BIN_EXE_pinentry"));
        own.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut own = own.spawn().unwrap();
        let mut to = own.stdin.take();
        let line = format!(
            "OPTION ttyname={}\nSETPROMPT Word\nGETPIN\n",
            name.display()
        );
        to.as_mut().unwrap().write_all(line.as_bytes()).unwrap();
        until(&mut screen, b"Word: ");
        assert!(!echoes());
        match signal {
            None => drop(to.take()),
            Some(signal) => kill(own.id() as i32, signal).unwrap(),
        }
        own.wait().unwrap();
        assert!(echoes(), "{signal:?}");
    }
}
