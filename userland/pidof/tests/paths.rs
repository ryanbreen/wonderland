//! A program that is asked for by its path is found by the file that runs, and that goes for each
//! name of a file of many programs too, as BusyBox is one. Debian's pidof answers in the same way,
//! but for the last line of the first test: of a link to a file that was replaced it finds only
//! what was started by the path of the link.
#![cfg(target_os = "linux")]
#[path = "../../crates/bu-proc/running.rs"]
mod running;
use running::Scratch;
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

fn find(scratch: &Scratch, path: &str) -> String {
    let program = env!("CARGO_BIN_EXE_pidof");
    let out = Command::new(program).arg(scratch.0.join(path)).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

fn replace(program: &Path) {
    let new = program.with_extension("new");
    fs::copy("/bin/sleep", &new).unwrap();
    fs::rename(new, program).unwrap();
}

#[test]
fn a_link_leads_to_the_file_that_runs() {
    let scratch = Scratch::new("nap");
    symlink("nap", scratch.0.join("doze")).unwrap();
    fs::copy("/bin/sleep", scratch.0.join("other")).unwrap();
    let running = scratch.start("doze", "anything");
    assert_eq!(find(&scratch, "doze"), running.id());
    assert_eq!(find(&scratch, "nap"), running.id());
    assert_eq!(find(&scratch, "other"), "");
    assert_eq!(find(&scratch, "missing"), "");
    replace(&scratch.0.join("nap"));
    assert_eq!(find(&scratch, "nap"), running.id());
    assert_eq!(find(&scratch, "doze"), running.id());
}

#[test]
fn every_link_to_a_file_means_all_that_run_it() {
    let scratch = Scratch::new("box");
    for name in ["tail", "cat"] {
        symlink("box", scratch.0.join(name)).unwrap();
    }
    fs::hard_link(scratch.0.join("box"), scratch.0.join("hard")).unwrap();
    let running = [scratch.start("box", "box"), scratch.start("tail", "tail")];
    // A second path of the file itself is another program.
    let hard = scratch.start("hard", "hard");
    let mut all = running.each_ref().map(|one| one.id());
    all.sort();
    for path in ["box", "tail", "cat"] {
        let found = find(&scratch, path);
        let mut found: Vec<_> = found.split(' ').collect();
        found.sort();
        assert_eq!(found, all, "{path}");
    }
    assert_eq!(find(&scratch, "hard"), hard.id());
}
