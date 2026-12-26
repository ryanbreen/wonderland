//! A log that gets its own last lines. The sizes are those that GNU tail 9.7 leaves.
use std::process::Command;

#[test]
fn a_file_can_get_its_own_last_lines() {
    let log = std::env::temp_dir().join(format!("tail-itself-{}", std::process::id()));
    for (args, size) in [("-n 1", 12), ("-c 3", 13), ("-n +2", 18)] {
        std::fs::write(&log, "1\n2\n3\n4\n5\n").unwrap();
        // Without an end, this stops at the limit.
        let status = Command::new("sh")
            .args([
                "-c",
                &format!("ulimit -f 8; \"$0\" {args} \"$1\" >> \"$1\""),
            ])
            .arg(env!("CARGO_BIN_EXE_tail"))
            .arg(&log)
            .status()
            .unwrap();
        assert!(status.success(), "{args}: {status}");
        assert_eq!(std::fs::metadata(&log).unwrap().len(), size, "{args}");
    }
    std::fs::remove_file(&log).unwrap();
}
