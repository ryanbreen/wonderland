//! What split keeps when its input, its report, or a filter fails. The expected results are
//! those of GNU split 9.7 in the Debian 13 capture image, run with the same input.
use std::{
    fs::{self, File},
    path::PathBuf,
    process::{Command, Output},
};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("split-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("xab"), "1\n2\n3\n4\n5\n").unwrap();
    dir
}
fn split(dir: &PathBuf, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_split"));
    command
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("LC_ALL", "C");
    command
}
fn check(out: &Output, status: i32, stderr: &str, case: &str) {
    assert_eq!(out.status.code(), Some(status), "{case}: {out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{case}");
}

#[test]
fn a_file_on_standard_input_is_not_replaced() {
    let dir = folder("input");
    for args in [&["-l2"][..], &["-b3", "-"], &["-C3"], &["-n2"], &["-nr/2"]] {
        let case = format!("{args:?}");
        let input = File::open(dir.join("xab")).unwrap();
        let out = split(&dir, args).stdin(input).output().unwrap();
        check(
            &out,
            1,
            "split: 'xab' would overwrite input; aborting\n",
            &case,
        );
        assert_eq!(
            fs::read(dir.join("xab")).unwrap(),
            b"1\n2\n3\n4\n5\n",
            "{case}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_signal_that_ends_a_filter_is_named() {
    let dir = folder("signal");
    let out = split(&dir, &["--filter=kill -TERM $$", "xab"])
        .output()
        .unwrap();
    let text = "split: with FILE=xaa, signal TERM from command: kill -TERM $$\n";
    check(&out, 143, text, "TERM");
    // A filter that no longer reads is no error.
    let out = split(&dir, &["--filter=kill -PIPE $$", "xab"])
        .output()
        .unwrap();
    check(&out, 0, "", "PIPE");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(target_os = "linux")]
fn a_report_that_is_lost_does_not_stop_the_pieces() {
    let dir = folder("report");
    let full = File::options().write(true).open("/dev/full").unwrap();
    let out = split(&dir, &["--verbose", "-l3", "xab", "p"])
        .stdout(full)
        .output()
        .unwrap();
    check(
        &out,
        1,
        "split: write error: No space left on device\n",
        "full",
    );
    assert_eq!(fs::read(dir.join("pab")).unwrap(), b"4\n5\n");
    fs::remove_dir_all(dir).unwrap();
}
