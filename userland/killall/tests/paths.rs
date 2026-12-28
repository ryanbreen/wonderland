//! A path means the processes that run its file. Of a file that holds many commands, such as `bu`,
//! it means those of the command that the path names: to end one must not end the shell too.
//! Debian's killall answers the last test in the same way, and in the others ends them all.
#![cfg(target_os = "linux")]
#[path = "../../crates/bu-proc/running.rs"]
mod running;
use running::{Running, Scratch};
use std::{
    fs,
    io::Write,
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
fn one_command_of_many_ends_alone() {
    let scratch = Scratch::new("bu");
    for name in ["cron", "start-stop-daemon", "xz"] {
        symlink("bu", scratch.0.join(name)).unwrap();
    }
    let mut cron = scratch.start("cron", "/usr/sbin/cron");
    let mut long = scratch.start("start-stop-daemon", "start-stop-daemon");
    assert_eq!(killall(&scratch, "-0", "xz"), "xz: no process found\n");
    assert_eq!(killall(&scratch, "-0", "bu"), "bu: no process found\n");
    let name = "start-stop-daemon";
    assert_eq!(killall(&scratch, "-0", name), found(name, &long));
    let said = killall(&scratch, "-TERM", "cron");
    assert_eq!(said, found("cron", &cron).replace("signal 0", "signal 15"));
    assert_eq!(cron.0.wait().unwrap().signal(), Some(15));
    assert!(long.0.try_wait().unwrap().is_none());
}

#[test]
fn a_file_that_says_that_it_holds_many() {
    let scratch = Scratch::new("cron");
    let program = scratch.0.join("cron");
    let mut file = fs::OpenOptions::new().append(true).open(&program).unwrap();
    writeln!(file, "\nrefusing, because this file holds every command").unwrap();
    drop(file);
    // A link of either kind, to a file that is not called bu.
    symlink("cron", scratch.0.join("xz")).unwrap();
    assert_eq!(killall(&scratch, "-0", "xz"), "xz: no process found\n");
    let xz = scratch.start("xz", "xz");
    fs::hard_link(&program, scratch.0.join("tail")).unwrap();
    let cron = scratch.start("cron", "cron");
    let tail = scratch.start("tail", "tail");
    assert_eq!(killall(&scratch, "-0", "cron"), found("cron", &cron));
    assert_eq!(killall(&scratch, "-0", "tail"), found("tail", &tail));
    assert_eq!(killall(&scratch, "-0", "xz"), found("xz", &xz));
}

#[test]
fn links_to_any_other_program_mean_all_that_run_it() {
    let scratch = Scratch::new("nap");
    symlink("nap", scratch.0.join("doze")).unwrap();
    fs::hard_link(scratch.0.join("nap"), scratch.0.join("rest")).unwrap();
    let nap = scratch.start("nap", "anything");
    for path in ["nap", "doze", "rest"] {
        assert_eq!(killall(&scratch, "-0", path), found("nap", &nap));
    }
}
