//! A signal while dd waits for input, a device that is full, and input that
//! cannot be read. The expected text was recorded from the reference with the
//! same arguments. The suite cannot hold these cases: its runner closes /dev
//! and /proc, and a case of it cannot send a signal between two blocks.
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

#[test]
fn a_question_does_not_end_the_copy() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dd"))
        .args(["bs=4", "status=noxfer"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let mut messages = child.stderr.take().unwrap();
    input.write_all(b"abcd").unwrap();
    let mut block = [0; 4];
    output.read_exact(&mut block).unwrap();
    // dd counts the block after writing it, and answers before the next read.
    std::thread::sleep(std::time::Duration::from_millis(200));
    bu_sys::signal::kill(child.id() as i32, bu_sys::signal::SIGUSR1).unwrap();
    let mut answer = vec![0; b"1+0 records in\n1+0 records out\n".len()];
    messages.read_exact(&mut answer).unwrap();
    assert_eq!(answer, b"1+0 records in\n1+0 records out\n");

    input.write_all(b"ef").unwrap();
    drop(input);
    let mut rest = String::new();
    output.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "ef");
    rest.clear();
    messages.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "1+1 records in\n1+1 records out\n");
    assert!(child.wait().unwrap().success());
}

#[cfg(target_os = "linux")]
#[test]
fn a_full_device_is_named_by_how_the_block_was_written() {
    for (size, words) in [("bs=2", "error writing"), ("obs=2", "writing to")] {
        let got = Command::new(env!("CARGO_BIN_EXE_dd"))
            .args([
                "if=/dev/zero",
                "of=/dev/full",
                "count=1",
                size,
                "status=noxfer",
            ])
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(got.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(got.stderr).unwrap(),
            format!("dd: {words} '/dev/full': No space left on device\n1+0 records in\n0+0 records out\n")
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_read_error_leaves_its_place_in_the_output() {
    // The process has no memory at the address 0, where this input begins.
    let run = |args: &[&str]| {
        let got = Command::new(env!("CARGO_BIN_EXE_dd"))
            .args(["if=/proc/self/mem", "bs=4096"])
            .args(args)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        (
            got.status.code(),
            got.stdout,
            String::from_utf8(got.stderr).unwrap(),
        )
    };
    let error = "dd: error reading '/proc/self/mem': Input/output error\n";
    assert_eq!(
        run(&["count=2", "conv=noerror,sync", "status=noxfer"]),
        (
            Some(0),
            vec![0; 8192],
            format!(
                "{error}0+0 records in\n0+0 records out\n\
                 {error}0+1 records in\n1+0 records out\n\
                 0+2 records in\n2+0 records out\n"
            )
        )
    );
    assert_eq!(
        run(&["count=8B", "conv=noerror,sync", "status=none"]),
        (Some(0), vec![0; 4096], String::new())
    );
    assert_eq!(
        run(&["count=2", "status=noxfer"]),
        (
            Some(1),
            vec![],
            format!("{error}0+0 records in\n0+0 records out\n")
        )
    );
}

/// The reference drops the bytes that it read before the error, unless it pads
/// them.
#[test]
fn what_a_pipe_gave_before_it_ran_dry_goes_out() {
    for (conversion, expected) in [
        ("conv=noerror", &b"abc"[..]),
        ("conv=noerror,sync", b"abc\0\0\0\0\0"),
        ("conv=sync", b"abc\0\0\0\0\0"),
    ] {
        let (input, mut keep) = std::io::pipe().unwrap();
        keep.write_all(b"abc").unwrap();
        let got = Command::new(env!("CARGO_BIN_EXE_dd"))
            .args([
                "iflag=fullblock,nonblock",
                "bs=8",
                conversion,
                "status=none",
            ])
            .stdin(input)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(got.stdout, expected, "{conversion}");
        assert_eq!(got.status.code(), Some(1));
    }
}

/// The reference empties the output before it says that it copies nothing.
#[test]
fn a_skip_that_no_file_can_hold_keeps_the_output() {
    let dir = std::env::temp_dir().join(format!("dd-skip-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("src"), "abc").unwrap();
    for extra in ["seek=0", "seek=1B", "oflag=append"] {
        std::fs::write(dir.join("existing"), "keep").unwrap();
        let got = Command::new(env!("CARGO_BIN_EXE_dd"))
            .current_dir(&dir)
            .args([
                "if=src",
                "of=existing",
                "bs=1M",
                "skip=16T",
                "status=noxfer",
            ])
            .arg(extra)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(got.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(got.stderr).unwrap(),
            "dd: src: cannot skip: Value too large for defined data type\n\
             0+0 records in\n0+0 records out\n"
        );
        assert_eq!(std::fs::read(dir.join("existing")).unwrap(), b"keep");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
