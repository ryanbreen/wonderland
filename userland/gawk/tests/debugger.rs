//! The debugger at a terminal: the line editor, its history, the questions, and the files that a
//! session leaves. The suite has the rest, with commands from a file.
#![cfg(unix)]
use bu_sys::process::terminal_pair;
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
    process::{Command, Stdio},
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
fn session(folder: &PathBuf, arguments: &[&str], lines: &[&str]) -> (String, i32) {
    let (mut user, terminal) = terminal_pair().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .arg("-D")
        .args(arguments)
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
    let (shown, status) = session(&folder, &["-f", "p.awk"], &lines);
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
    let lines = ["option listsize\n", "\u{1b}[A\n", "\u{4}"];
    let (shown, status) = session(&folder, &["-f", "p.awk"], &lines);
    assert_eq!(status, 2, "{shown}");
    assert_eq!(shown.matches("listsize = 2").count(), 2, "{shown}");
}

/// What a session prints whose commands come from a pipe.
fn piped(folder: &PathBuf, arguments: &[&str], commands: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .arg("-D")
        .args(arguments)
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(commands.as_bytes()).unwrap();
    drop(input);
    String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
}

/// The commands come from a file first and from the terminal then, while standard output is the new
/// file.
#[test]
fn an_edited_file_gets_only_what_the_program_prints() {
    let folder = folder("inplace");
    fs::write(folder.join("copy.awk"), "{ print }\n").unwrap();
    fs::write(folder.join("in.txt"), "one\ntwo\nthree\n").unwrap();
    fs::write(folder.join("start"), "break 1\nrun\n").unwrap();
    let lines = [
        "source start\n",
        "eval \"while ((getline t) > 0) n++\"\n",
        "delete 1\n",
        "continue\n",
        "quit\n",
    ];
    let arguments = ["-i", "inplace", "-f", "copy.awk", "in.txt"];
    let (shown, status) = session(&folder, &arguments, &lines);
    assert_eq!(status, 0, "{shown}");
    assert!(shown.contains("`getline' not allowed"), "{shown}");
    let text = fs::read_to_string(folder.join("in.txt")).unwrap();
    assert_eq!(text, "one\ntwo\nthree\n");
}

#[test]
fn a_session_writes_only_its_own_files() {
    let folder = folder("files");
    let program = "@load \"filefuncs\"\n{ print \"in \" $0 }\nEND { chdir(\"other\") }\n";
    fs::write(folder.join("move.awk"), program).unwrap();
    fs::write(folder.join("in.txt"), "first\n").unwrap();
    fs::create_dir(folder.join("other")).unwrap();
    fs::write(folder.join("other/in.txt"), "second\n").unwrap();
    fs::write(folder.join("other/.gawk_history"), "kept\n").unwrap();
    fs::write(folder.join(".gawk_history"), "help\n").unwrap();
    let open = fs::Permissions::from_mode(0o644);
    fs::set_permissions(folder.join(".gawk_history"), open).unwrap();
    symlink("other/victim", folder.join(".gawkrc")).unwrap();
    fs::write(folder.join("other/victim"), "option listsize = 3\n").unwrap();

    let lines = ["run\n", "run\n", "quit\n"];
    let (shown, status) = session(&folder, &["-f", "move.awk", "in.txt"], &lines);
    assert_eq!(status, 0, "{shown}");
    // A new run finds the files where the first one did.
    assert_eq!(shown.matches("in first").count(), 2, "{shown}");
    assert!(shown.contains("cannot write `.gawkrc'"), "{shown}");
    let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
    assert_eq!(read("other/.gawk_history"), "kept\n");
    assert_eq!(read("other/victim"), "option listsize = 3\n");
    assert_eq!(read(".gawk_history"), "help\nrun\nrun\nquit\n");
    let mode = fs::metadata(folder.join(".gawk_history")).unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_condition_leaves_the_program_where_it_stands() {
    let folder = folder("condition");
    let program = "function f() { getline; next; exit 3 }\n{ print }\n";
    fs::write(folder.join("f.awk"), program).unwrap();
    fs::write(folder.join("in.txt"), "one\ntwo\nthree\n").unwrap();
    let commands = "break 2 \"f()\"\nrun\nquit\n";
    let shown = piped(&folder, &["-f", "f.awk", "in.txt"], commands);
    for word in ["getline", "next", "exit"] {
        let refused = format!("`{word}' not allowed in current context; statement ignored\n");
        assert_eq!(shown.matches(&refused).count(), 3, "{shown}");
    }
    assert!(shown.contains("exit value: 0"), "{shown}");
    for line in ["one\n", "two\n", "three\n"] {
        assert!(shown.contains(line), "{shown}");
    }
}

/// The names that only the user has get other places in a new run.
#[test]
fn a_new_run_watches_the_same_names() {
    let folder = folder("restart");
    let commands = "eval \"a = 1; b = 2\"\nwatch b\ndisplay a\nbreak 3\nrun\nrun\n\
                    eval \"b = 7\"\ncontinue\nquit\n";
    let shown = piped(&folder, &["-f", "p.awk"], commands);
    let last = shown.rsplit("Restarting ...").next().unwrap();
    let change = "Old value: untyped variable\n  New value: 7\n";
    assert!(last.contains(change), "{shown}");
    assert!(last.ends_with("1: a = untyped variable\n"), "{shown}");
}

/// Also where the user went to another folder before the first one.
#[test]
fn every_run_starts_where_the_session_did() {
    let folder = folder("start");
    let program = "@load \"filefuncs\"\n{ print \"in \" $0 }\n";
    fs::write(folder.join("move.awk"), program).unwrap();
    fs::write(folder.join("in.txt"), "first\n").unwrap();
    fs::create_dir(folder.join("other")).unwrap();
    fs::write(folder.join("other/in.txt"), "second\n").unwrap();
    let commands = "eval \"print 1 > \\\"note\\\"; chdir(\\\"other\\\")\"\nrun\nrun\nquit\n";
    let shown = piped(&folder, &["-f", "move.awk", "in.txt"], commands);
    assert_eq!(shown.matches("in first").count(), 2, "{shown}");
    assert_eq!(fs::read_to_string(folder.join("note")).unwrap(), "1\n");
}

#[test]
fn a_session_writes_no_formatted_program() {
    let folder = folder("formatted");
    for option in ["-oout", "-pout"] {
        let shown = piped(&folder, &[option, "-f", "p.awk"], "run\nquit\n");
        assert!(shown.contains("exit value: 0"), "{shown}");
        assert!(!folder.join("out").exists(), "{option}");
    }
}

const CALLS: &str = "function add(a, b) {\n    return a + b\n}\nBEGIN {\n    print add(1, 2)\n}\n";

/// Steps of one instruction go into a function or over it, and `trace` shows each of them.
#[test]
fn single_instructions() {
    let folder = folder("instructions");
    fs::write(folder.join("calls.awk"), CALLS).unwrap();
    let steps = |commands: &str| {
        let shown = piped(&folder, &["-f", "calls.awk"], commands);
        // The place in the program is not of interest.
        let lines = shown.lines().filter_map(|line| line.split_once("] "));
        let words = lines.map(|(_, rest)| rest.split_whitespace().collect::<Vec<_>>().join(" "));
        words.collect::<Vec<_>>()
    };
    let into = steps("break 5\nrun\nstepi 2\nstepi\nstepi\nstepi\nquit\n");
    assert_eq!(
        into,
        ["call : add, 2", "local : a", "local : b", "math : add"]
    );
    let over = steps("break 5\nrun\nnexti 3\nnexti\nquit\n");
    assert_eq!(over, ["print : 1, stdout", "end"]);
    let all = [
        "num : 1",
        "num : 2",
        "call : add, 2",
        "local : a",
        "local : b",
        "math : add",
    ];
    let traced = steps("break 5\nrun\ntrace on\nbreak 2\ncontinue\ntrace off\ncontinue\nquit\n");
    assert_eq!(traced, all[..3]);
    // A function can be left between two of them.
    let shown = piped(
        &folder,
        &["-f", "calls.awk"],
        "break 2\nrun\nstepi\nreturn 7\ncontinue\nquit\n",
    );
    assert!(shown.contains("\n7\n"), "{shown}");
    // The listing goes to a file as to the screen, and has every part.
    let listing = steps("dump\nquit\n");
    assert!(
        all.iter()
            .all(|step| listing.iter().any(|line| line == step)),
        "{listing:?}"
    );
    piped(&folder, &["-f", "calls.awk"], "dump all\nquit\n");
    let kept = fs::read_to_string(folder.join("all")).unwrap();
    assert!(
        kept.contains("\t# BEGIN\n") && kept.contains("\t# Function: add(a, b)\n"),
        "{kept}"
    );
}

#[test]
fn a_trace_names_what_runs() {
    let run = |program: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_gawk"))
            .args(["-I", program])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"no\nyes\n").unwrap();
        let output = child.wait_with_output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (text(output.stdout), text(output.stderr))
    };
    let (printed, trace) = run("BEGIN { print 1 }");
    assert_eq!((&*printed, &*trace), ("1\n", "+ num\n+ print\n+ end\n"));
    // Records that the program would pass over at once are there too.
    let (printed, trace) = run("/yes/");
    assert_eq!(printed, "yes\n");
    assert_eq!(trace.matches("+ match_record\n").count(), 2, "{trace}");
}
