//! What sort reads and writes at the same time.
use std::{
    fs,
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    process::{Command, Stdio},
    time::Duration,
};

/// GNU sort 9.7 in the Debian 13 capture image gives the same files.
#[test]
fn a_merge_can_add_to_one_of_its_inputs() {
    let dir = std::env::temp_dir().join(format!("sort-append-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let rows: String = (0..60_000).map(|i| format!("{i:07}\n")).collect();
    let both: String = rows.lines().map(|row| format!("{row}\n{row}\n")).collect();
    for command in [
        "-m one all >> all",
        "-m one - < all >> all",
        "-m one /dev/stdin < all >> all",
    ] {
        fs::write(dir.join("one"), &rows).unwrap();
        fs::write(dir.join("all"), &rows).unwrap();
        // The limit ends a merge that reads what it writes.
        let out = Command::new("/bin/sh")
            .args(["-c", &format!("ulimit -f 20000; exec \"$0\" {command}")])
            .arg(env!("CARGO_BIN_EXE_sort"))
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert!(out.status.success(), "{command} {out:?}");
        let all = fs::read_to_string(dir.join("all")).unwrap();
        assert!(all == rows.clone() + &both, "{command} {}", all.len());
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The original has already written over the file by then.
#[test]
fn a_merge_that_fails_keeps_the_old_result() {
    let dir = std::env::temp_dir().join(format!("sort-keeps-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let rows: String = (0..60_000).map(|i| format!("{i:07}\n")).collect();
    for name in ["one", "two"] {
        fs::write(dir.join(name), &rows).unwrap();
    }
    fs::write(dir.join("result"), "old").unwrap();
    // The limit lets the first inputs' rows through, and not all of them.
    let out = Command::new("/bin/sh")
        .args(["-c", "ulimit -f 200; exec \"$0\" -m -T . -o result one two"])
        .arg(env!("CARGO_BIN_EXE_sort"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(fs::read_to_string(dir.join("result")).unwrap(), "old");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_check_ends_at_the_first_disorder() {
    for (option, stderr) in [("-c", "sort: -:2: disorder: a\n"), ("-C", "")] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sort"))
            .arg(option)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The input stays open.
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"z\na\n").unwrap();
        let mut left = 100;
        while child.try_wait().unwrap().is_none() && left > 0 {
            std::thread::sleep(Duration::from_millis(100));
            left -= 1;
        }
        let _ = child.kill();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{option} {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stderr), stderr);
        drop(input);
    }
}

/// Ctrl-C while the rows go over the only copy of them, which the terminal sends to the
/// programs that unpack the runs too. The original leaves a part.
#[test]
fn a_signal_waits_for_a_file_sorted_onto_itself() {
    let dir = std::env::temp_dir().join(format!("sort-signal-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let rows: Vec<String> = (0..1_000_000).map(|i| format!("{i:07}\n")).collect();
    let file = dir.join("rows");
    let pack = dir.join("pack");
    fs::write(&pack, "#!/bin/sh\nexec cat\n").unwrap();
    fs::set_permissions(&pack, fs::Permissions::from_mode(0o755)).unwrap();
    let sorted: String = rows.iter().rev().map(String::as_str).collect();
    let mut lengths = Vec::new();
    for options in [&[][..], &["-S1M", "-T.", "--compress-program=./pack"]] {
        fs::write(&file, rows.concat()).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_sort"))
            .args(options)
            .args(["-r", "-o", "rows", "rows"])
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .process_group(0)
            .spawn()
            .unwrap();
        let begun = || {
            let mut start = [0; 7];
            let read = fs::File::open(&file).and_then(|mut file| file.read_exact(&mut start));
            read.is_err() || start != *b"0000000"
        };
        while child.try_wait().unwrap().is_none() && !begun() {}
        let _ = bu_sys::process::kill(-(child.id() as i32), bu_sys::Signal::INT.number());
        child.wait().unwrap();
        let text = fs::read_to_string(&file).unwrap();
        lengths.push((text.len(), text == sorted));
    }
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(lengths, [(sorted.len(), true); 2]);
}

/// The rows of a file with those of another one need more room than it has, so they are all
/// in a temporary file before it changes. The original has overwritten a part by then.
#[test]
fn a_file_sorted_with_another_onto_itself_stays_until_the_result_is_whole() {
    let dir = std::env::temp_dir().join(format!("sort-grows-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let rows: String = (0..60_000).map(|i| format!("{i:07}\n")).collect();
    for name in ["one", "two"] {
        fs::write(dir.join(name), &rows).unwrap();
    }
    let run = |limit: &str| {
        let script = format!("ulimit -f {limit}; exec \"$0\" -r -T . -o one one two");
        let out = Command::new("/bin/sh")
            .args(["-c", &script])
            .arg(env!("CARGO_BIN_EXE_sort"))
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        (
            out.status.success(),
            fs::read_to_string(dir.join("one")).unwrap(),
        )
    };
    // The first limit, in blocks of 512 or 1024 bytes, is too low for both files.
    let found = [run("900"), run("20000")];
    fs::remove_dir_all(&dir).unwrap();
    let both: String = rows
        .lines()
        .rev()
        .map(|row| format!("{row}\n{row}\n"))
        .collect();
    assert!(found == [(false, rows), (true, both)]);
}
