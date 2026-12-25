use std::{
    fs::{self, File},
    io::Seek,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sdiff-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("mine"), b"1\n").unwrap();
    fs::write(dir.join("stdin"), b"stdin\n").unwrap();
    dir
}

/// Run sdiff with stdin on a regular file and return how far it read.
fn stdin_offset(dir: &Path, args: &[&str]) -> (u64, i32) {
    let mut input = File::open(dir.join("stdin")).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_sdiff"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::from(input.try_clone().unwrap()))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    (input.stream_position().unwrap(), status.code().unwrap())
}

// The reference reports a missing operand without reading standard input
// (black-box probe in the pinned bcapture image, diffutils 1:3.10-4).
#[test]
fn missing_operand_leaves_stdin_unread() {
    let dir = scratch("missing");
    let after = stdin_offset(&dir, &["absent", "-"]);
    let before = stdin_offset(&dir, &["-", "absent"]);
    let present = stdin_offset(&dir, &["mine", "-"]);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(after, (0, 2));
    assert_eq!(before, (0, 2));
    assert_eq!(present, (6, 1));
}

/// -W and -t are patterns here, and not options. The results are those of
/// diffutils 1:3.10-4.
#[test]
fn a_merge_keeps_a_pattern_that_looks_like_an_option() {
    use std::io::Write;
    let dir = scratch("patterns");
    for (folder, line) in [("old", "--prefix=/usr\n"), ("new", "--prefix=/opt\n")] {
        fs::create_dir(dir.join(folder)).unwrap();
        fs::write(dir.join(folder).join("flags"), line).unwrap();
    }
    let merge = |args: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sdiff"))
            .current_dir(&dir)
            .args(["-o", "merged", "-I", "-W", "-I", "-t"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        // It asks nothing, and may have ended, if it finds no change.
        let _ = child.stdin.take().unwrap().write_all(b"r\n");
        let status = child.wait().unwrap().code();
        (status, fs::read_to_string(dir.join("merged")).unwrap())
    };
    let folder = merge(&["old/", "new/flags"]);
    let program = merge(&["--diff-program=diff", "old/flags", "new/flags"]);
    fs::remove_dir_all(&dir).unwrap();
    let expected = (Some(1), "--prefix=/opt\n".to_owned());
    assert_eq!(folder, expected);
    assert_eq!(program, expected);
}

/// A program that lists one change, or two, if its files differ. To open a pipe
/// that was read already would wait forever.
const PROGRAM: &str = "#!/bin/sh
while [ \"$1\" != -- ]; do shift; done
cmp -s \"$2\" \"$3\" && exit
echo 1c1
exit 1
";

#[test]
fn another_program_gets_a_copy_of_what_a_pipe_gave() {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let dir = scratch("pipes");
    fs::write(dir.join("program"), PROGRAM).unwrap();
    // This editor puts a new file in place of the one that it is given.
    let editor = "#!/bin/sh\necho new >\"$1.new\"\nmv \"$1.new\" \"$1\"\n";
    fs::write(dir.join("editor"), editor).unwrap();
    for name in ["program", "editor"] {
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let pipes = ["a", "b"].map(|name| {
        let pipe = dir.join(name);
        assert!(Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success());
        std::thread::spawn(move || fs::write(&pipe, pipe.as_os_str().as_encoded_bytes()).unwrap())
    });
    fs::create_dir(dir.join("tmp")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_sdiff"))
        .current_dir(&dir)
        .env("EDITOR", "./editor")
        .env("TMPDIR", dir.join("tmp"))
        .args(["--diff-program=./program", "-o", "out", "a", "b"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"eb\n").unwrap();
    let status = child.wait().unwrap();
    for pipe in pipes {
        pipe.join().unwrap();
    }
    let out = fs::read(dir.join("out")).unwrap();
    let left = fs::read_dir(dir.join("tmp")).unwrap().count();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!((status.code(), &out[..], left), (Some(1), &b"new\n"[..], 0));
}

/// Two binary files have no lines to merge. The original empties the output file all the
/// same, and what was in it is lost.
#[test]
fn an_output_keeps_its_text_when_there_is_nothing_to_merge() {
    let dir = scratch("binary");
    fs::write(dir.join("a"), b"one\0\n").unwrap();
    fs::write(dir.join("b"), b"two\0\n").unwrap();
    fs::write(dir.join("merged"), b"text\n").unwrap();
    let outputs = [
        ["merged", "a"],
        ["new", "a"],
        ["merged", "--diff-program=diff"],
    ];
    let runs = outputs.map(|[output, first]| {
        let run = Command::new(env!("CARGO_BIN_EXE_sdiff"))
            .current_dir(&dir)
            .args(["-o", output, first])
            .args(["a", "b"].iter().filter(|name| **name != first))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (run.status.code(), String::from_utf8(run.stdout).unwrap())
    });
    let texts = ["merged", "new"].map(|name| fs::read(dir.join(name)).unwrap());
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(texts, [&b"text\n"[..], b""]);
    for run in runs {
        assert_eq!(run, (Some(1), "Binary files a and b differ\n".into()));
    }
}
