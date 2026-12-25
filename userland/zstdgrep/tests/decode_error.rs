//! zstdgrep classifies a failure from the decode error itself. A name that
//! disappears after the input was opened must not turn a damaged stream into
//! zstd's missing-input report with grep's status.
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn damaged_stream_is_a_decode_failure_even_after_its_name_is_gone() {
    let dir = std::env::temp_dir().join(format!("zstdgrep-fifo-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fifo = dir.join("in.zst");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let child = Command::new(env!("CARGO_BIN_EXE_zstdgrep"))
        .env("GREP", "/usr/bin/grep")
        .arg("x")
        .arg("in.zst")
        .current_dir(&dir)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Opening blocks until zstdgrep opens the read end. The decoder then
    // waits for the frame header, which arrives only after the unlink.
    let mut writer = fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    writer.write_all(&[0x28, 0xb5, 0x2f, 0xfd]).unwrap();
    fs::remove_file(&fifo).unwrap();
    // The rest of the header, and a block of the kind that is reserved.
    writer.write_all(&[0x00, 0x50, 0xff, 0xff, 0xff]).unwrap();
    drop(writer);
    let out = child.wait_with_output().unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "in.zst : Decoding error (36) : Data corruption detected \n"
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn patterns_that_cannot_be_read_are_not_a_search_without_a_match() {
    let out = Command::new(env!("CARGO_BIN_EXE_zstdgrep"))
        .env("TMPDIR", "/absent")
        .args(["-f", "-", "log.zst"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stderr.starts_with(b"zstdgrep: "));
}
