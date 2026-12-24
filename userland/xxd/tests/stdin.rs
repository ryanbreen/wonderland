use std::io::{Seek, SeekFrom};
use std::{fs, process::Command};

/// -s 0 goes back to the start of a file that something read before, and without
/// -s the dump begins where the file is.
#[test]
fn explicit_start_rewinds_standard_input() {
    let path = std::env::temp_dir().join(format!("xxd-stdin-{}", std::process::id()));
    fs::write(&path, "abcdef").unwrap();
    for (args, expected) in [
        (&["-p", "-s0"][..], "616263646566\n"),
        (&["-p", "-s", " 0"], "616263646566\n"),
        (&["-p", "-s", "+0"], "6566\n"),
        (&["-p"], "6566\n"),
    ] {
        let mut input = fs::File::open(&path).unwrap();
        input.seek(SeekFrom::Start(4)).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_xxd"))
            .args(args)
            .stdin(input)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            expected,
            "{args:?}"
        );
    }
    fs::remove_file(path).unwrap();
}
