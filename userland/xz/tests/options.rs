use std::process::Command;

#[test]
fn short_help() {
    let help = Command::new(env!("CARGO_BIN_EXE_xz"))
        .arg("-h")
        .output()
        .unwrap();
    assert!(help.status.success(), "{help:?}");
    assert!(help.stdout.starts_with(b"Usage: xz "));
}

#[test]
fn short_memlimit() {
    let input = "suite/inputs/crc64.in";
    let decoded = Command::new(env!("CARGO_BIN_EXE_xz"))
        .args(["-M", "100MiB", "-dc", input])
        .output()
        .unwrap();
    assert!(decoded.status.success(), "{decoded:?}");
    assert_eq!(decoded.stdout, include_bytes!("../suite/golden/crc64.out"));

    let limited = Command::new(env!("CARGO_BIN_EXE_xz"))
        .args(["-dcM1MiB", input])
        .output()
        .unwrap();
    assert_eq!(limited.status.code(), Some(1));
    assert!(limited.stdout.is_empty());
    assert!(String::from_utf8_lossy(&limited.stderr).contains("Memory usage limit reached"));
}

#[test]
fn large_dictionary() {
    // flip.in with LZMA2 property 32 (256 MiB) at byte 18 and a new block
    // header CRC32 over bytes 12..24. The payload expands to just 30 bytes.
    let decode = |limits: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_xz"))
            .arg("-dc")
            .args(limits)
            .arg("tests/dict256.xz")
            .output()
            .unwrap()
    };
    let default = decode(&[]);
    let reset = decode(&["--memlimit=256MiB", "--memlimit=0"]);
    assert!(
        default.status.success() && reset.status.success(),
        "{default:?} {reset:?}"
    );
    let expected = &include_bytes!("../suite/golden/crc64.out")[..30];
    assert_eq!(default.stdout, expected);
    assert_eq!(reset.stdout, expected);

    let limited = decode(&["--memlimit=256MiB"]);
    assert_eq!(limited.status.code(), Some(1));
    assert!(limited.stdout.is_empty());
    assert!(String::from_utf8_lossy(&limited.stderr).contains("257 MiB of memory is required"));
}

#[test]
fn names_from_a_pipe_are_read_once() {
    let dir = std::env::temp_dir().join(format!("xz-names-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("log"), b"first\n").unwrap();
    let pipe = dir.join("names");
    let made = Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_xz"))
        .args(["-k", "--files=names"])
        .current_dir(&dir)
        .spawn()
        .unwrap();
    // The only writer. A second reader would wait forever.
    std::fs::write(&pipe, b"log\n").unwrap();
    let start = std::time::Instant::now();
    let status = loop {
        let status = child.try_wait().unwrap();
        if status.is_some() || start.elapsed().as_secs() >= 20 {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    if status.is_none() {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    let packed = dir.join("log.xz").exists();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(status.is_some_and(|s| s.success()) && packed, "{status:?}");
}
