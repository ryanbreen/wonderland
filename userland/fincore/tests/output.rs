#![forbid(unsafe_code)]
use std::{io::Write, path::Path, process::Command};

/// A page of a file that was just written is in memory. Linux counts the pages of a file on an
/// overlay as zero, so the file is in the shared memory there.
#[test]
fn a_new_page_is_in_memory_and_other_counts_are_known_or_empty() {
    let folder = if cfg!(target_os = "linux") { Path::new("/dev/shm").into() } else { std::env::temp_dir() };
    let path = folder.join(format!("fincore-{}", std::process::id()));
    let (scratch, mut writer) = bu_sys::ScratchFile::create(path).unwrap();
    writer.write_all(b"x").unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_fincore")).args(args).arg(scratch.path()).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let page = bu_sys::page_size().unwrap();
    assert_eq!(run(&["-bnro", "PAGES,RES,SIZE"]), format!("1 {page} 1\n"));
    let columns = "DIRTY_PAGES,DIRTY,WRITEBACK_PAGES,WRITEBACK,EVICTED_PAGES,EVICTED,RECENTLY_EVICTED_PAGES,RECENTLY_EVICTED";
    let all = run(&["-Jbo", columns]);
    let counts: Vec<_> = all.lines().filter_map(|line| line.split_once("\": ")).map(|(_, n)| n.trim_end_matches(',')).collect();
    assert_eq!(counts.len(), 9, "{all}");
    if cfg!(target_os = "linux") {
        // All or none, for a kernel without cachestat(2).
        assert!(counts[1..].iter().all(|n| *n == "null") || counts[1..].iter().all(|n| n.parse::<u64>().is_ok()), "{all}");
    } else {
        assert!(counts[1..].iter().all(|n| *n == "null"), "{all}");
    }
}
