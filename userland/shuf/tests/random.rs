use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};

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

/// Of a pipe that is not small, only as many records are kept as there are draws, and each
/// of them can still come again.
#[test]
fn a_record_of_a_large_pipe_can_come_again() {
    let path = std::env::temp_dir().join(format!("shuf-again-{}", std::process::id()));
    let input: String = ["a", "b", "c"].map(|c| c.repeat(3 << 20) + "\n").concat();
    std::fs::write(&path, input).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..40 {
        let mut cat = Command::new("cat")
            .arg(&path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_shuf"))
            .args(["-r", "-n", "2"])
            .stdin(cat.stdout.take().unwrap())
            .output()
            .unwrap();
        assert!(run.status.success());
        cat.wait().unwrap();
        let records: Vec<_> = run.stdout.split_inclusive(|&b| b == b'\n').collect();
        assert_eq!([records[0].len(), records[1].len()], [(3 << 20) + 1; 2]);
        seen.insert(records[0][0] == records[1][0]);
    }
    std::fs::remove_file(path).unwrap();
    assert_eq!(seen.len(), 2);
}

/// A large file is read twice, and only what is drawn is kept. The records are those that the
/// same numbers would choose among all of them, also the last one, which has no end here.
#[test]
fn a_large_file_gives_the_records_of_the_numbers_drawn() {
    let base = std::env::temp_dir().join(format!("shuf-large-{}", std::process::id()));
    let [path, seed] = ["file", "seed"].map(|end| base.with_extension(end));
    let last = 1_300_000;
    let input: Vec<_> = (0..=last).map(|n| n.to_string()).collect();
    std::fs::write(&path, input.join("\n")).unwrap();
    let mut state = 580_u32;
    let bytes: Vec<u8> = std::iter::repeat_with(|| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state.to_be_bytes()[0]
    })
    .take(12 << 20)
    .collect();
    std::fs::write(&seed, bytes).unwrap();
    let source = [OsStr::new("--random-source"), seed.as_os_str()].join(OsStr::new("="));
    for count in ["7", "900000", "1300001"] {
        let run = |file: bool| {
            let mut shuf = Command::new(env!("CARGO_BIN_EXE_shuf"));
            shuf.arg(&source).args(["-r", "-n", count]);
            match file {
                true => shuf.arg(&path),
                false => shuf.arg("-i").arg(format!("0-{last}")),
            };
            let run = shuf.output().unwrap();
            assert!(run.status.success(), "{:?}", run.stderr);
            run.stdout
        };
        assert!(run(true) == run(false), "{count}");
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(seed).unwrap();
}
