//! Who runs a program: every process of its file, whatever name it was started by. That goes for a
//! file of many programs too, as BusyBox is one. Debian's fuser answers in the same way.
#![cfg(target_os = "linux")]
#[path = "../../crates/bu-proc/running.rs"]
mod running;
use running::{Running, Scratch};
use std::{
    fs,
    os::unix::{fs::symlink, process::ExitStatusExt},
    process::Command,
};

fn users(scratch: &Scratch, options: &[&str], path: &str) -> Vec<String> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fuser"));
    let out = command.args(options).arg(scratch.0.join(path)).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(i32::from(text.is_empty())));
    assert_eq!(out.stderr.is_empty(), text.is_empty());
    text.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn every_name_of_a_file_means_all_that_run_it() {
    let scratch = Scratch::new("box");
    symlink("box", scratch.0.join("tail")).unwrap();
    symlink("box", scratch.0.join("cat")).unwrap();
    fs::hard_link(scratch.0.join("box"), scratch.0.join("hard")).unwrap();
    let mut running = ["box", "tail", "hard"].map(|name| scratch.start(name, name));
    // Whoever has the file open uses it, whatever it runs.
    let file = fs::File::open(scratch.0.join("box")).unwrap();
    let reader = Running(Command::new("sleep").arg("60").stdin(file).spawn().unwrap());
    let mut all: Vec<_> = running.iter().chain([&reader]).map(Running::id).collect();
    all.sort();
    for path in ["box", "tail", "cat", "hard"] {
        let mut found = users(&scratch, &[], path);
        found.sort();
        assert_eq!(found, all, "{path}");
    }
    users(&scratch, &["-k", "-TERM"], "cat");
    for one in &mut running {
        assert_eq!(one.0.wait().unwrap().signal(), Some(15));
    }
}
