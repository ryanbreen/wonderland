//! A verbose listing shows the time of day for a member changed within the
//! last half year and the year otherwise, as the reference does. The times
//! are relative to now, so no captured golden can hold them.
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// A newc archive of empty regular files with these names and times, in whole blocks.
fn archive(members: &[(&str, i64)], block: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let trailer = [("TRAILER!!!", 0)];
    for (ino, (name, mtime)) in members.iter().chain(&trailer).enumerate() {
        let mode = if *name == "TRAILER!!!" { 0 } else { 0o100644 };
        let fields = [ino as i64, mode, 4242, 4243, 1, *mtime, 0, 0, 0, 0, 0];
        out.extend_from_slice(b"070701");
        for v in fields {
            out.extend_from_slice(format!("{v:08X}").as_bytes());
        }
        out.extend_from_slice(format!("{:08X}{:08X}", name.len() + 1, 0).as_bytes());
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out.resize(out.len().next_multiple_of(block), 0);
    out
}

#[test]
fn recent_members_show_the_time_of_day() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let half = 31_556_952 / 2;
    let day = 86_400;
    let members = [
        ("day", now - day),
        ("inside", now - half + day),
        ("outside", now - half - day),
        ("future", now + day),
    ];
    let input = archive(&members, 512);
    let mut child = Command::new(env!("CARGO_BIN_EXE_cpio"))
        .args(["-itv", "--quiet"])
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    let shows_clock: Vec<(&str, bool)> = text
        .lines()
        .map(|line| {
            let mut words = line.split_whitespace().rev();
            let name = words.next().unwrap();
            (name, words.next().unwrap().contains(':'))
        })
        .collect();
    assert_eq!(
        shows_clock,
        [
            ("day", true),
            ("inside", true),
            ("outside", false),
            ("future", false)
        ],
        "{text}"
    );
}

/// Two archives in one file, as an initial RAM disk holds them, are read by two
/// runs that share their standard input: the first stops behind the block that
/// its archive ends in. Without -H, it needs 512 bytes to tell the format. The last
/// block of the third pair is longer than what is read at first.
#[test]
fn a_run_leaves_the_next_archive_in_the_input() {
    let path = std::env::temp_dir().join(format!("cpio-two-{}", std::process::id()));
    for (block, blocks, count, args) in [
        (512, 1, 1, &["-it", "--quiet"][..]),
        (256, 1, 1, &["-it", "--quiet", "-H", "newc", "-C", "256"]),
        (4096, 3, 75, &["-it", "--quiet", "-C", "4096"]),
    ] {
        let both = ["first", "second"].map(|name| archive(&vec![(name, 0); count], block));
        assert_eq!(both[0].len(), blocks * block);
        std::fs::write(&path, both.concat()).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        for name in ["first\n", "second\n"] {
            let result = Command::new(env!("CARGO_BIN_EXE_cpio"))
                .args(args)
                .stdin(file.try_clone().unwrap())
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(result.stdout).unwrap(), name.repeat(count));
            assert!(result.status.success());
        }
    }
}
