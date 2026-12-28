use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn loose_status_continues_after_an_error() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ed"))
        .args(["-l", "-s"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"a\none\n.\ns/zip/x/\n1s/one/X/p\nQ\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"?\nX\n");
}

/// Commands from a pipe go on after an error, and the status keeps it. The
/// same commands from a file stop. Both are what the original does.
#[test]
fn a_pipe_goes_on_after_an_error() {
    let commands = std::env::temp_dir().join(format!("ed-commands-{}", std::process::id()));
    std::fs::write(&commands, "a\none\n.\n9p\n1p\nQ\n").unwrap();
    let mut ed = Command::new("sh");
    let script = ed
        .args([
            "-c",
            "cat \"$1\" | \"$0\" -s; echo $?; \"$0\" -s < \"$1\"; echo $?",
        ])
        .arg(env!("CARGO_BIN_EXE_ed"))
        .arg(&commands);
    let output = script.stderr(Stdio::null()).output().unwrap();
    std::fs::remove_file(commands).unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "?\none\n1\n?\n1\n");
}

/// What stands behind q belongs to the next command that reads the pipe.
#[test]
fn a_pipe_keeps_what_follows_the_last_command() {
    let script = "printf 'a\\none\\n.\\n1p\\nQ\\nrest\\n' | { \"$0\" -s; cat; }";
    let mut ed = Command::new("sh");
    let output = ed.args(["-c", script, env!("CARGO_BIN_EXE_ed")]).output();
    assert_eq!(output.unwrap().stdout, b"one\nrest\n");
}

/// u goes back over the last command that can change the text, also when that one changed
/// nothing. Then there is nothing to undo.
#[test]
fn undo_does_not_reach_past_a_command_that_changed_nothing() {
    let run = |command: &str| {
        let mut ed = Command::new(env!("CARGO_BIN_EXE_ed"))
            .arg("-s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let script = format!("a\none\ntwo\nthree\n.\n1d\n{command}\nu\n1p\nQ\n");
        ed.stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        String::from_utf8(ed.wait_with_output().unwrap().stdout).unwrap()
    };
    for command in ["2i\n.", "2a\n.", "2,2j", "r /dev/null", "2m2", "g/none/d"] {
        assert_eq!(run(command), "?\ntwo\n", "{command}");
    }
    // These have an error of their own.
    for command in ["2s/none//", "r /dev/null/none"] {
        assert_eq!(run(command), "?\n?\ntwo\n", "{command}");
    }
    // These change nothing at any time, or were refused.
    for command in ["k a", "2y", "99d", "2jx"] {
        assert!(run(command).ends_with("one\n"), "{command}");
    }
}

/// A file that could not be read keeps its text, whether the command line or r named it,
/// until ed has read it. The original replaces it with the text of the buffer.
#[test]
fn a_file_that_was_not_read_is_not_replaced() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = std::env::temp_dir().join(format!("ed-unread-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("f");
    std::fs::write(&file, "old\n").unwrap();
    // Root reads every file.
    let root = std::fs::metadata(&file).unwrap().uid() == 0;
    for (operand, first) in [(Some("f"), ""), (None, "r f\n")] {
        for (more, text) in [
            ("", "old\n"),
            ("1w\n", "old\n"),
            ("!chmod 600 f\nr f\nw\n", "new\nold\n"),
        ] {
            std::fs::write(&file, "old\n").unwrap();
            std::fs::set_permissions(&file, PermissionsExt::from_mode(0o200)).unwrap();
            let mut ed = Command::new(env!("CARGO_BIN_EXE_ed"))
                .arg("-s")
                .args(operand)
                .current_dir(&dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let commands = format!("{first}0a\nnew\n.\nw\n{more}Q\n");
            let mut input = ed.stdin.take().unwrap();
            input.write_all(commands.as_bytes()).unwrap();
            drop(input);
            ed.wait().unwrap();
            std::fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).unwrap();
            let left = std::fs::read_to_string(&file).unwrap();
            assert!(root || left == text, "{operand:?} {more:?} {left:?}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
