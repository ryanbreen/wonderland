use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

#[test]
fn default_source_preserves_raw_records() {
    // Multiple records force a draw. Check the permutation without assuming an order.
    let records = [b"\xff".as_slice(), b"a\nb", b"", b"\xff"];
    let result = Command::new(env!("CARGO_BIN_EXE_shuf"))
        .arg("-ez")
        .args(records.map(OsStr::from_bytes))
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    let bytes = result.stdout.strip_suffix(&[0]).unwrap();
    let mut actual: Vec<_> = bytes.split(|&byte| byte == 0).collect();
    actual.sort_unstable();
    assert_eq!(actual, [b"".as_slice(), b"a\nb", b"\xff", b"\xff"]);
}

/// Of an input that is not small, only as many records are kept as there are draws, and each
/// of them can still come again.
#[test]
fn a_record_of_a_large_input_can_come_again() {
    let path = std::env::temp_dir().join(format!("shuf-again-{}", std::process::id()));
    let input: String = ["a", "b", "c"].map(|c| c.repeat(3 << 20) + "\n").concat();
    std::fs::write(&path, input).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..40 {
        let run = std::process::Command::new(env!("CARGO_BIN_EXE_shuf"))
            .args(["-r", "-n", "2"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(run.status.success());
        let records: Vec<_> = run.stdout.split_inclusive(|&b| b == b'\n').collect();
        assert_eq!([records[0].len(), records[1].len()], [(3 << 20) + 1; 2]);
        seen.insert(records[0][0] == records[1][0]);
    }
    std::fs::remove_file(path).unwrap();
    assert_eq!(seen.len(), 2);
}
