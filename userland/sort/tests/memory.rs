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

// GNU sort 9.7 loses the file when it runs out of memory after it opened it.
#[cfg(target_os = "linux")]
#[test]
fn too_little_memory_never_costs_the_file() {
    let row = |i: usize| [vec![b"abAB"[i % 4]; 3_000_000 + i], vec![b'\n']].concat();
    let data: Vec<u8> = [2, 5, 1, 3, 0, 4].into_iter().flat_map(row).collect();
    let dir = fixture("rows", &data);
    let mut done = [0, 0];
    for limit in (8_000..56_000).step_by(6_000) {
        for args in [&["-f"][..], &["-V"], &["-s", "-k1.2f"], &["--parallel=4"]] {
            fs::write(dir.join("data"), &data).unwrap();
            let args = [args, &["-o", "data", "data"]].concat();
            let out = sort(&dir, &format!("ulimit -v {limit};"), &args);
            let now = fs::read(dir.join("data")).unwrap();
            if out.status.success() {
                assert_eq!(now.len(), data.len(), "{limit} {args:?}");
            } else {
                assert!(now == data, "{limit} {args:?} {out:?}");
            }
            done[usize::from(out.status.success())] += 1;
        }
    }
    assert!(done[0] != 0 && done[1] != 0, "{done:?}");
    fs::remove_dir_all(dir).unwrap();
}

// GNU sort 9.7 leaves the first row of the merge in the file.
#[cfg(target_os = "linux")]
#[test]
fn a_merge_that_runs_out_of_memory_leaves_its_output_alone() {
    let data = [b"a\n".as_slice(), &vec![b'b'; 50_000_000]].concat();
    let dir = fixture("merge", &data);
    fs::write(dir.join("results"), "kept\n").unwrap();
    let args = ["-m", "-o", "results", "data", "data"];
    let out = sort(&dir, "ulimit -v 40000;", &args);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "sort: memory exhausted\n"
    );
    assert_eq!(fs::read(dir.join("results")).unwrap(), b"kept\n");
    fs::remove_dir_all(dir).unwrap();
}
