//! Start, signal, and stop real processes, and compare what happens with what
//! Debian's start-stop-daemon did with the same script: tests/processes/ORACLE.
//! safer.txt is what ours does on purpose where the original does harm.
#![cfg(target_os = "linux")]
use std::{fs, os::unix::fs::MetadataExt, path::PathBuf, process::Command};

const PROGRAM: &str = env!("CARGO_BIN_EXE_start-stop-daemon");

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let name = format!("start-stop-daemon-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn is_roots(&self) -> bool {
        fs::metadata(&self.0).unwrap().uid() == 0
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compare(script: &str, golden: &str, scratch: &Scratch) {
    compare_in("sh", script, golden, scratch);
}

fn compare_in(shell: &str, script: &str, golden: &str, scratch: &Scratch) {
    let output = Command::new(shell)
        .args(["-c", script, "sh", PROGRAM])
        .current_dir(&scratch.0)
        .output()
        .unwrap();
    let shown = String::from_utf8(output.stdout).unwrap();
    for (number, (ours, theirs)) in shown.lines().zip(golden.lines()).enumerate() {
        assert_eq!(ours, theirs, "line {} of\n{shown}", number + 1);
    }
    assert_eq!(shown.lines().count(), golden.lines().count(), "{shown}");
}

#[test]
fn processes_of_the_caller() {
    let scratch = Scratch::new("user");
    let script = include_str!("processes/user.sh");
    compare(script, include_str!("processes/user.txt"), &scratch);
}

/// The last section needs root, as the test after this one does.
#[test]
fn processes_that_the_original_would_harm() {
    let scratch = Scratch::new("safer");
    let expected = include_str!("processes/safer.txt");
    let end = expected.find("== a root directory").unwrap();
    let expected = &expected[..if scratch.is_roots() {
        expected.len()
    } else {
        end
    }];
    compare(include_str!("processes/safer.sh"), expected, &scratch);
}

/// To stop one command of a file that holds many, such as `bu`, must not stop the others.
#[test]
fn commands_that_share_a_file() {
    let scratch = Scratch::new("many");
    let script = include_str!("processes/many.sh");
    compare_in("bash", script, include_str!("processes/many.txt"), &scratch);
}

/// Other users' processes need root, which a throwaway container gives.
#[test]
fn processes_of_other_users() {
    let scratch = Scratch::new("root");
    if !scratch.is_roots() {
        eprintln!("not root, so no process of another user was started");
        return;
    }
    let script = include_str!("processes/root.sh");
    compare(script, include_str!("processes/root.txt"), &scratch);
}
