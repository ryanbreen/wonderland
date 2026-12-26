use std::{
    fs::{self, File},
    io::Seek,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("diff3-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (file, bytes) in [
        ("mine", &b"1\n"[..]),
        ("base", b"2\n"),
        ("theirs", b"3\n"),
        ("stdin", b"stdin\n"),
    ] {
        fs::write(dir.join(file), bytes).unwrap();
    }
    dir
}

/// Run diff3 with stdin on a regular file and return how far it read.
fn stdin_offset(dir: &Path, args: &[&str]) -> (u64, i32) {
    let mut input = File::open(dir.join("stdin")).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_diff3"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::from(input.try_clone().unwrap()))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    (input.stream_position().unwrap(), status.code().unwrap())
}

// The reference compares BASE with THEIRS, then MINE with THEIRS, and opens
// both files of a comparison before reading either (black-box probe in the
// pinned bcapture image, diffutils 1:3.10-4).
#[test]
fn comparisons_open_both_files_before_reading() {
    let dir = scratch("order");
    let results = [
        stdin_offset(&dir, &["-", "base", "absent"]),
        stdin_offset(&dir, &["mine", "-", "absent"]),
        stdin_offset(&dir, &["absent", "-", "theirs"]),
        stdin_offset(&dir, &["absent", "base", "-"]),
    ];
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(results, [(0, 2), (0, 2), (6, 2), (6, 2)]);
}

/// A program that lists one change, or two, if its files differ. To open a pipe
/// that was read already would wait forever.
const PROGRAM: &str = "#!/bin/sh
while [ \"$1\" != -- ]; do shift; done
cmp -s \"$2\" \"$3\" && exit
echo 1c1
exit 1
";

fn with_program(dir: &Path, list: &str, args: &[&str]) -> (i32, String, String) {
    use std::os::unix::fs::PermissionsExt;
    let program = dir.join("program");
    fs::write(&program, list).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let got = Command::new(env!("CARGO_BIN_EXE_diff3"))
        .current_dir(dir)
        .args(["--diff-program=./program", "-m"])
        .args(args)
        .output()
        .unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        got.status.code().unwrap(),
        text(got.stdout),
        text(got.stderr),
    )
}

/// The reference reads a pipe a second time where a merge copies MINE, or where
/// both comparisons need THEIRS, and waits forever.
#[test]
fn another_program_gets_a_copy_of_what_a_pipe_gave() {
    let dir = scratch("pipes");
    let mut args = Vec::new();
    let mut writers = Vec::new();
    for name in ["mine", "base", "theirs"] {
        let pipe = dir.join(format!("{name}.pipe"));
        assert!(Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success());
        let text = fs::read(dir.join(name)).unwrap();
        args.push(pipe.to_str().unwrap().to_owned());
        writers.push(std::thread::spawn(move || fs::write(pipe, text).unwrap()));
    }
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    let (status, out, err) = with_program(&dir, PROGRAM, &args);
    for writer in writers {
        writer.join().unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!((status, err.as_str()), (1, ""));
    let [mine, base, theirs] = args[..] else {
        panic!()
    };
    assert_eq!(
        out,
        format!("<<<<<<< {mine}\n1\n||||||| {base}\n2\n=======\n3\n>>>>>>> {theirs}\n")
    );
}

/// The reference stops too: "diff3: input file shrank", with status 2.
#[test]
fn a_list_that_leaves_out_a_line_at_the_end_is_refused() {
    let dir = scratch("blank");
    fs::write(dir.join("mine"), "a\n").unwrap();
    fs::write(dir.join("base"), "a\n\n").unwrap();
    fs::write(dir.join("theirs"), "a\n\nb\n").unwrap();
    // What diff -B lists: nothing for MINE, and the b of THEIRS.
    let list = "#!/bin/sh
while [ \"$1\" != -- ]; do shift; done
[ \"$2\" = mine ] && exit
echo 3d2
exit 1
";
    let got = with_program(&dir, list, &["mine", "base", "theirs"]);
    fs::remove_dir_all(&dir).unwrap();
    let words = "diff3: diff failed: the changes do not fit the files\n";
    assert_eq!(got, (2, String::new(), words.into()));
}

/// The first comparison reads all of standard input, and MINE finds nothing there, also
/// where it is THEIRS too. So says diff3 of Debian 13 of a file that is a few seconds old.
/// Right after the file was written it can miss the difference.
#[test]
fn standard_input_that_is_the_third_file_is_read_once() {
    let dir = scratch("twice");
    let got = Command::new(env!("CARGO_BIN_EXE_diff3"))
        .current_dir(&dir)
        .args(["-", "-", "stdin"])
        .stdin(File::open(dir.join("stdin")).unwrap())
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(got.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(got.stdout).unwrap(),
        "====1\n1:0a\n2:1c\n3:1c\n  stdin\n"
    );
}
