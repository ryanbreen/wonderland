//! Archives whose parts do not agree with each other.
use std::{fs, process::Command};

/// An archive with one stored member.
fn archive(central_flags: u16, size_off: u32, comment: u16) -> Vec<u8> {
    let common = |flags: u16| {
        let mut b = vec![10, 0];
        b.extend(flags.to_le_bytes());
        b.extend([0, 0, 0, 0, 33, 0]);
        b.extend(0x8cdc_1683u32.to_le_bytes());
        b.extend([1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
        b
    };
    let local = [b"PK\x03\x04", &common(0)[..], b"ax"].concat();
    let central = [b"PK\x01\x02\x14\0", &common(central_flags)[..], &[0; 14], b"a"].concat();
    let mut all = [&local[..], &central, b"PK\x05\x06\0\0\0\0\x01\0\x01\0"].concat();
    all.extend((central.len() as u32 + size_off).to_le_bytes());
    all.extend((local.len() as u32).to_le_bytes());
    all.extend(comment.to_le_bytes());
    all
}

#[test]
fn parts_that_do_not_agree_are_told() {
    let file = std::env::temp_dir().join(format!("unzip-damaged-{}", std::process::id()));
    for (bytes, status, text) in [
        (archive(0, 0, 0), 0, "No errors"),
        (archive(0, 0, 9), 1, "comment truncated"),
        (archive(1 << 11, 0, 0), 1, "GPF bit 11"),
        (archive(0, 3, 0), 2, "too long"),
    ] {
        fs::write(&file, &bytes).unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_unzip"))
            .arg("-t")
            .arg(&file)
            .output()
            .unwrap();
        let all = String::from_utf8_lossy(&[run.stdout, run.stderr].concat()).into_owned();
        assert!(run.status.code() == Some(status) && all.contains(text), "{status} {text}: {all}");
    }
    fs::remove_file(file).unwrap();
}
