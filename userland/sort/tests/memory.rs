//! Sorting a file in place with little memory. GNU sort 9.7 in the Debian 13
//! capture image gives the same results within the same limits.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn fixture(name: &str, data: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sort-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("data"), data).unwrap();
    dir
}
/// Numbers of seven digits, in no order.
fn numbers(count: u64) -> Vec<String> {
    (0..count)
        .map(|i| format!("{:07}\n", i * 7_654_321 % 9_999_991))
        .collect()
}
fn sort(dir: &Path, limit: &str, args: &[&str]) -> Output {
    Command::new("/bin/sh")
        .args(["-c", &format!("{limit} exec \"$@\""), "sh"])
        .arg(env!("CARGO_BIN_EXE_sort"))
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("LC_ALL", "C")
        .env("TMPDIR", ".")
        .output()
        .unwrap()
}

#[test]
fn a_small_buffer_sorts_a_file_in_place() {
    let mut rows = numbers(5000);
    let dir = fixture("buffer", rows.concat().as_bytes());
    let out = sort(&dir, "", &["-S1000b", "-o", "data", "data"]);
    assert!(out.status.success(), "{out:?}");
    rows.sort();
    assert!(fs::read(dir.join("data")).unwrap() == rows.concat().as_bytes());
    fs::remove_dir_all(dir).unwrap();
}

// Linux is the host that holds a process to its address space.
#[cfg(target_os = "linux")]
#[test]
fn a_file_larger_than_memory_is_sorted_in_place() {
    let mut rows = numbers(1 << 20);
    let dir = fixture("limit", rows.concat().as_bytes());
    let out = sort(&dir, "ulimit -v 40000;", &["-S80M", "-o", "data", "data"]);
    assert!(out.status.success(), "{out:?}");
    rows.sort();
    assert!(fs::read(dir.join("data")).unwrap() == rows.concat().as_bytes());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_row_larger_than_memory_leaves_the_file_alone() {
    let data = [b"b\n".as_slice(), &vec![b'a'; 50_000_000]].concat();
    let dir = fixture("row", &data);
    let out = sort(&dir, "ulimit -v 40000;", &["-o", "data", "data"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "sort: memory exhausted\n"
    );
    assert!(fs::read(dir.join("data")).unwrap() == data);
    fs::remove_dir_all(dir).unwrap();
}
