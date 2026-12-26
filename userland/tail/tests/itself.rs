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

/// GNU tail 9.7 goes on until the disk is full.
#[test]
fn a_file_can_get_all_its_lines_by_standard_input() {
    let log = std::env::temp_dir().join(format!("tail-input-{}", std::process::id()));
    let text = "1234567\n".repeat(20_000);
    for (args, more) in [("-n +2", text.len() - 8), ("-c +3", text.len() - 2)] {
        std::fs::write(&log, &text).unwrap();
        let status = Command::new("sh")
            .args([
                "-c",
                &format!("ulimit -f 4096; \"$0\" {args} < \"$1\" >> \"$1\""),
            ])
            .arg(env!("CARGO_BIN_EXE_tail"))
            .arg(&log)
            .status()
            .unwrap();
        assert!(status.success(), "{args}: {status}");
        let size = std::fs::metadata(&log).unwrap().len();
        assert_eq!(size as usize, text.len() + more, "{args}");
    }
    std::fs::remove_file(&log).unwrap();
}
