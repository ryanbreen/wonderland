//! A path means the processes that run its file, whatever name each was started by. That goes for a
//! file of many programs too, as BusyBox is one. Debian's killall answers in the same way.
#![cfg(target_os = "linux")]
#[path = "../../crates/bu-proc/running.rs"]
mod running;
use running::{Running, Scratch};
use std::{
    fs,
    os::unix::{fs::symlink, process::ExitStatusExt},
    process::Command,
};

/// What killall says of a signal to the processes of a path. Signal 0 only looks.
fn killall(scratch: &Scratch, signal: &str, path: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_killall"))
        .args(["-v", signal])
        .arg(scratch.0.join(path))
        .output()
        .unwrap();
    let said = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.success(), said.starts_with("Killed"), "{said}");
    said.replace(&format!("{}/", scratch.0.display()), "")
}
fn found(name: &str, process: &Running) -> String {
    format!("Killed {name}({}) with signal 0\n", process.id())
}

#[test]
fn every_name_of_a_file_means_all_that_run_it() {
    let scratch = Scratch::new("box");
    symlink("box", scratch.0.join("tail")).unwrap();
    symlink("box", scratch.0.join("cat")).unwrap();
    fs::hard_link(scratch.0.join("box"), scratch.0.join("hard")).unwrap();
    let running = ["box", "tail", "hard"].map(|name| scratch.start(name, "anything"));
    let names = ["box", "tail", "hard"].iter().zip(&running);
    let mut all: Vec<_> = names.map(|(name, one)| found(name, one)).collect();
    all.sort();
    for path in ["box", "tail", "cat", "hard"] {
        let said = killall(&scratch, "-0", path);
        let mut said: Vec<_> = said.split_inclusive('\n').collect();
        said.sort();
        assert_eq!(said, all, "{path}");
    }
}

#[test]
fn another_program_goes_on() {
    let scratch = Scratch::new("nap");
    fs::copy("/bin/sleep", scratch.0.join("other")).unwrap();
    let mut nap = scratch.start("nap", "other");
    let mut other = scratch.start("other", "nap");
    let said = killall(&scratch, "-TERM", "nap");
    assert_eq!(said, found("nap", &nap).replace("signal 0", "signal 15"));
    assert_eq!(nap.0.wait().unwrap().signal(), Some(15));
    assert!(other.0.try_wait().unwrap().is_none());
    assert_eq!(killall(&scratch, "-0", "nap"), "nap: no process found\n");
}
