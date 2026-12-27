//! The debugger at a terminal: the line editor, its history, the questions, and the files that a
//! session leaves. The suite has the rest, with commands from a file.
#![cfg(unix)]
use bu_sys::process::terminal_pair;
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    process::Command,
};

const PROGRAM: &str =
    "BEGIN {\n    total = 1\n    print total\n    total = 2\n    print total\n}\n";

/// A new folder with the program.
fn folder(name: &str) -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("gawk-debugger-{name}"));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("p.awk"), PROGRAM).unwrap();
    folder
}
/// Type each of the LINES at a prompt of a session there. The result is what the terminal showed,
/// and the status.
fn session(folder: &PathBuf, lines: &[&str]) -> (String, i32) {
    let (mut user, terminal) = terminal_pair().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .args(["-D", "-f", "p.awk"])
        .current_dir(folder)
        .env("HOME", folder)
        .env("TERM", "xterm")
        .env_remove("INPUTRC")
        .stdin(terminal.try_clone().unwrap())
        .stdout(terminal.try_clone().unwrap())
        .stderr(terminal)
        .spawn()
        .unwrap();
    let (mut shown, mut part) = (String::new(), [0; 4096]);
    let mut lines = lines.iter();
    let mut prompts = 0;
    // The end of a terminal is an error on Linux.
    while let Ok(n @ 1..) = user.read(&mut part) {
        shown += &String::from_utf8_lossy(&part[..n]);
        // The editor lets the terminal mark pastes while it reads.
        if shown.matches("\u{1b}[?2004h").count() > prompts {
            prompts += 1;
            let line = lines.next().expect(&shown);
            user.write_all(line.as_bytes()).unwrap();
        }
    }
    (shown, child.wait().unwrap().code().unwrap())
}

#[test]
fn a_session_at_a_terminal() {
    let folder = folder("session");
    let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
    // The settings of this folder count, and its commands do not.
    fs::write(folder.join(".gawkrc"), "option listsize = 2\nsave gone\n").unwrap();
    let lines = [
        "tbreak 2\n",
        "r\n",
        "n\n",
        "\n",
        "p tot\t\n",
        "run\n",
        "no\n",
        "save kept\n",
        "quit\n",
        "n\n",
        "quit\n",
        "y\n",
    ];
    let (shown, status) = session(&folder, &lines);
    assert_eq!(status, 0, "{shown}");
    for text in [
        "Breakpoint 1, main() at `p.awk':2",
        // An empty line repeats the step.
        "\n4           total = 2",
        "p total \r",
        "total = 1\r",
        "Restart from beginning (y/n)? ",
        "Program not restarted",
        "Exit anyway (y/n)? ",
    ] {
        assert!(shown.contains(text), "no {text:?} in {shown}");
    }
    let typed = "tbreak 2\nr\nn\nn\np total \nrun\n";
    assert_eq!(read("kept"), typed);
    assert_eq!(
        read(".gawk_history"),
        typed.to_owned() + "save kept\nquit\nquit\n"
    );
    assert!(read(".gawkrc").contains("option listsize = 2\n"));
    assert!(!folder.join("gone").exists());

    // The arrow brings back the last line, and the end of input asks nothing.
    let (shown, status) = session(&folder, &["option listsize\n", "\u{1b}[A\n", "\u{4}"]);
    assert_eq!(status, 2, "{shown}");
    assert_eq!(shown.matches("listsize = 2").count(), 2, "{shown}");
}
