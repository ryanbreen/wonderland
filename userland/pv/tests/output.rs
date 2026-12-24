#![forbid(unsafe_code)]
use std::{
    fs,
    io::{Read, Write},
    process::Command,
};

#[test]
fn forced_rate_for_empty_input() {
    let output = Command::new(env!("CARGO_BIN_EXE_pv"))
        .arg("-fr")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stderr, b"[0.00  B/s]\r\n");
}

/// An output that is also the input stays whole: the reference empties it first.
#[test]
fn an_output_that_is_the_input_is_left_alone() {
    let dir = std::env::temp_dir().join(format!("pv-output-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("data"), "abcdef").unwrap();
    fs::hard_link(dir.join("data"), dir.join("again")).unwrap();
    for (option, name) in [
        ("-o", "data"),
        ("-o", "again"),
        ("-U", "data"),
        ("-U", "again"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_pv"))
            .args(["-q", option, name, "data"])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(4), "{option} {name}");
        assert_eq!(output.stderr, b"pv: input file is output file: data\n");
        assert_eq!(fs::read(dir.join("data")).unwrap(), b"abcdef");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_stop_leaves_the_rest_of_the_input() {
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"abcdef").unwrap();
    drop(writer);
    let output = Command::new(env!("CARGO_BIN_EXE_pv"))
        .args(["-q", "-S", "-s", "4"])
        .stdin(reader.try_clone().unwrap())
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"abcd");
    let mut rest = Vec::new();
    { reader }.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b"ef");
}
