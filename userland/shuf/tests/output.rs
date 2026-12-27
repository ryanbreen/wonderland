use bu_sys::Signal;
use std::{
    fs,
    io::{Read, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The records of a file that is shuffled onto itself are nowhere else.
#[test]
fn an_interrupt_leaves_all_records() {
    let dir = std::env::temp_dir().join(format!("shuf-interrupt-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("rows");
    let old: String = (0..400_000)
        .map(|n| format!("{n:07} and some more\n"))
        .collect();
    fs::write(&file, &old).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_shuf"))
        .arg("-o")
        .args([&file, &file])
        .env("TMPDIR", &dir)
        .spawn()
        .unwrap();
    let begun = || {
        let mut start = [0; 64];
        let read = fs::File::open(&file).and_then(|mut file| file.read_exact(&mut start));
        read.is_err() || start != old.as_bytes()[..64]
    };
    while child.try_wait().unwrap().is_none() && !begun() {}
    let _ = bu_sys::process::kill(child.id() as i32, Signal::INT.number());
    child.wait().unwrap();
    let text = fs::read_to_string(&file).unwrap();
    let left = fs::read_dir(&dir).unwrap().count();
    fs::remove_dir_all(dir).unwrap();
    let mut rows: Vec<_> = text.lines().collect();
    rows.sort_unstable();
    assert!(rows.into_iter().eq(old.lines()));
    assert_eq!(left, 1);
}

/// There is no room for the result beside the file, or no end to it.
#[test]
fn the_file_stays_when_the_result_cannot_be_kept() {
    let dir = std::env::temp_dir().join(format!("shuf-kept-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("rows");
    fs::write(&file, "one\ntwo\n").unwrap();
    let mut found = Vec::new();
    for (options, temporary) in [(&["-o"][..], "missing"), (&["-r", "-o"], ".")] {
        let status = Command::new(env!("CARGO_BIN_EXE_shuf"))
            .args(options)
            .args(["rows", "-"])
            .stdin(fs::File::open(&file).unwrap())
            .stderr(Stdio::null())
            .current_dir(&dir)
            .env("TMPDIR", dir.join(temporary))
            .status()
            .unwrap();
        found.push((status.code(), fs::read_to_string(&file).unwrap()));
    }
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(found, vec![(Some(1), "one\ntwo\n".to_owned()); 2]);
}

/// A terminal goes on after an end of input, so shuf reads no more after the first one.
#[test]
fn one_end_of_input_is_enough_at_a_terminal() {
    // An end after a line, and one in a line, which takes the character twice.
    for (options, typed) in [
        (&["-r", "-n1"][..], &b"one\none\n\x04"[..]),
        (&["-r", "-n1"], b"one\none\x04\x04"),
        (&["-n1"], b"one\none\n\x04"),
        (&["-n1"], b"one\none\x04\x04"),
        (&[], b"one\x04\x04"),
    ] {
        let (mut master, slave) = bu_sys::process::terminal_pair().unwrap();
        // The terminal keeps what is typed until it is read.
        master.write_all(typed).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_shuf"))
            .args(options)
            .stdin(slave.try_clone().unwrap())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        while child.try_wait().unwrap().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let ended = child.try_wait().unwrap().is_some();
        let _ = child.kill();
        let text = child.wait_with_output().unwrap().stdout;
        assert!(ended, "{options:?} {typed:?} waits for more");
        assert_eq!(text, b"one\n", "{options:?}");
    }
}
