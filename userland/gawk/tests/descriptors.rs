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
