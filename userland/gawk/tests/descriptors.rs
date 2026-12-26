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
