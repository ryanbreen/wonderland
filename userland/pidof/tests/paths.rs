//! A program that is asked for by its path is found by the file that runs, and a command of a
//! file that holds many, such as `bu`, by the name of its link too. Debian's pidof answers the
//! first test in the same way, but for its last line: of a link to a file that was replaced it
//! finds only what was started by the path of the link.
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
fn commands_of_one_file_are_told_apart() {
    let scratch = Scratch::new("bu");
    for name in ["cron", "syslogd", "xz"] {
        symlink("bu", scratch.0.join(name)).unwrap();
    }
    let cron = scratch.start("cron", "cron");
    let syslogd = scratch.start("syslogd", "/usr/sbin/syslogd");
    for _ in 0..2 {
        assert_eq!(find(&scratch, "cron"), cron.id());
        assert_eq!(find(&scratch, "syslogd"), syslogd.id());
        assert_eq!(find(&scratch, "xz"), "");
        // An upgrade changes nothing of that.
        replace(&scratch.0.join("bu"));
    }
}
