use std::{
    fs::{self, File, OpenOptions},
    io::{Seek, SeekFrom},
    process::Command,
};

// Another open of /dev/fd/2 would empty a log, and one of /dev/fd/0 would
// start again at the beginning.
#[test]
fn a_descriptor_is_not_opened_again() {
    let folder = std::env::temp_dir().join(format!("gawk-descriptors-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let (log, input) = (folder.join("log"), folder.join("input"));
    fs::write(&log, "kept\n").unwrap();
    fs::write(&input, "one\ntwo\n").unwrap();
    let mut input = File::open(&input).unwrap();
    input.seek(SeekFrom::Start(4)).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .args([r#"{print "new", $0 > "/dev/fd/2"}"#, "/dev/fd/0"])
        .stdin(input)
        .stderr(OpenOptions::new().append(true).open(&log).unwrap())
        .status()
        .unwrap();
    let text = fs::read_to_string(&log).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    assert!(status.success());
    assert_eq!(text, "kept\nnew two\n");
}

// Standard output is held back in a block, and a warning is not.
#[test]
fn what_was_printed_comes_before_a_warning() {
    let log = std::env::temp_dir().join(format!("gawk-order-{}", std::process::id()));
    let file = File::create(&log).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .arg(r#"BEGIN { print "one"; x = log(-1); print "two" }"#)
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .status()
        .unwrap();
    let text = fs::read_to_string(&log).unwrap();
    fs::remove_file(&log).unwrap();
    assert!(status.success());
    let lines: Vec<_> = text.lines().collect();
    assert!(
        matches!(lines[..], ["one", warning, "two"] if warning.contains("warning: log")),
        "{text}"
    );
}

// A file that gave up its place goes on at its end, also from another folder.
#[test]
fn more_files_than_a_process_may_have() {
    let folder = std::env::temp_dir().join(format!("gawk-many-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let program = r#"BEGIN {
        for (i = 0; i < 40; i++) print i > ("f" i)
        "echo command" | getline said
        print system("cat f0 > copy"), said, chdir("/")
        for (i = 0; i < 40; i++) print "more" > ("f" i)
    }"#;
    let out = Command::new("/bin/sh")
        .args(["-c", r#"ulimit -n 20; exec "$0" -l filefuncs "$1""#])
        .args([env!("CARGO_BIN_EXE_gawk"), program])
        .current_dir(&folder)
        .output()
        .unwrap();
    let texts: Vec<_> = (0..40)
        .map(|i| fs::read_to_string(folder.join(format!("f{i}"))).unwrap_or_default())
        .collect();
    let copy = fs::read_to_string(folder.join("copy")).unwrap_or_default();
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "0 command 0\n");
    assert_eq!(copy, "0\n");
    for (i, text) in texts.iter().enumerate() {
        assert_eq!(*text, format!("{i}\nmore\n"));
    }
}
