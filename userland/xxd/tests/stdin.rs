use std::io::{Read, Seek, SeekFrom, Write};
use std::{
    fs,
    process::{Command, Stdio},
};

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

/// What xxd 9.1 of Debian 13 does with a pipe that has a name.
#[test]
fn named_pipes() {
    let forward = "abcdef";
    let reverse = "00000002: 6162\n00000006: 6364\n";
    let cases: [(&[&str], &str, &[u8], i32); 8] = [
        (&["-p", "-s0", "/dev/stdin"], forward, b"616263646566\n", 0),
        (&["-p", "-s2", "/dev/stdin"], forward, b"63646566\n", 0),
        (&["-p", "-s", "+2", "/dev/stdin"], forward, b"63646566\n", 0),
        (&["-p", "-s9", "/dev/stdin"], forward, b"", 4),
        (&["-p", "-s-2", "/dev/stdin"], forward, b"", 4),
        (&["-r", "-", "/dev/stdout"], reverse, b"\0\0ab\0\0cd", 0),
        (&["-r", "-p", "-", "/dev/stdout"], "61626364\n", b"abcd", 0),
        (
            &["-r", "-p", "-s2", "-", "/dev/stdout"],
            "61626364\n",
            b"\0\0abcd",
            0,
        ),
    ];
    for (args, input, expected, status) in cases {
        let mut child = Command::new(env!("CARGO_BIN_EXE_xxd"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // A run that refuses the position may close the pipe first.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let mut output = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut output)
            .unwrap();
        assert_eq!(output, expected, "{args:?}");
        assert_eq!(child.wait().unwrap().code(), Some(status), "{args:?}");
    }
}
