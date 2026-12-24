use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A FIFO that nobody reads is an error at once, as in the original.
#[test]
fn a_fifo_is_not_waited_for() {
    let path = std::env::temp_dir().join(format!("truncate-fifo-{}", std::process::id()));
    assert!(Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_truncate"))
        .args(["-s", "0"])
        .arg(&path)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let limit = Instant::now() + Duration::from_secs(20);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(status) => break Some(status),
            None if Instant::now() > limit => break None,
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let _ = child.kill();
    std::fs::remove_file(path).unwrap();
    assert_eq!(status.and_then(|s| s.code()), Some(1));
}
