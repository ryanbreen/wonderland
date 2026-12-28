//! Who runs a program that is a link to a file of many commands, such as `bu`: only the processes of
//! the command that the link names, so that -k does not end the shell too. The file's own name
//! stands for all of them. Debian's fuser names all of them for each link too.
#![cfg(target_os = "linux")]
#[path = "../../crates/bu-proc/running.rs"]
mod running;
use running::Scratch;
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
fn a_link_means_the_command_of_its_name() {
    let scratch = Scratch::new("bu");
    for name in ["cron", "tail", "xz"] {
        symlink("bu", scratch.0.join(name)).unwrap();
    }
    let mut cron = scratch.start("cron", "cron");
    let mut tail = scratch.start("tail", "tail");
    let all = users(&scratch, &[], "bu");
    assert!(all.len() == 2 && all.contains(&cron.id()) && all.contains(&tail.id()));
    assert_eq!(users(&scratch, &[], "cron"), [cron.id()]);
    assert!(users(&scratch, &[], "xz").is_empty());
    // Whoever has the file open uses it, whatever it runs.
    let reader = {
        let file = fs::File::open(scratch.0.join("bu")).unwrap();
        running::Running(Command::new("sleep").arg("60").stdin(file).spawn().unwrap())
    };
    assert_eq!(users(&scratch, &[], "xz"), [reader.id()]);
    drop(reader);
    assert_eq!(users(&scratch, &["-k", "-TERM"], "tail"), [tail.id()]);
    assert_eq!(tail.0.wait().unwrap().signal(), Some(15));
    assert!(cron.0.try_wait().unwrap().is_none());
}

#[test]
fn a_link_to_any_other_program_means_all_that_run_it() {
    let scratch = Scratch::new("nap");
    symlink("nap", scratch.0.join("doze")).unwrap();
    fs::hard_link(scratch.0.join("nap"), scratch.0.join("rest")).unwrap();
    let nap = scratch.start("nap", "anything");
    for path in ["nap", "doze", "rest"] {
        assert_eq!(users(&scratch, &[], path), [nap.id()]);
    }
}
