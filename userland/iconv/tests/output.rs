use bu_sys::Signal;
use std::{
    fs,
    io::Read,
    process::{Command, Stdio},
    time::Duration,
};

#[test]
fn redirected_input_survives_an_output_alias() {
    let dir = std::env::temp_dir().join(format!("iconv-output-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("source");
    let alias = dir.join("result");
    fs::write(&input, b"keep \xe9").unwrap();
    fs::hard_link(&input, &alias).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_iconv"))
        .args(["-f", "LATIN1", "-t", "UTF-8", "-o"])
        .arg(&alias)
        .stdin(fs::File::open(&input).unwrap())
        .output()
        .unwrap();
    let remaining = fs::read(&input).unwrap();
    fs::remove_dir_all(dir).unwrap();
    // All of it is read before the first byte is written.
    assert_eq!(remaining, "keep \u{e9}".as_bytes());
    assert!(result.status.success());
}

#[test]
fn a_cut_character_at_the_end_is_reported() {
    let file = std::env::temp_dir().join(format!("iconv-cut-{}", std::process::id()));
    fs::write(&file, "abc+AK").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_iconv"))
        .args(["-f", "UTF-7", "-t", "UTF-8"])
        .arg(&file)
        .output()
        .unwrap();
    fs::remove_file(file).unwrap();
    assert_eq!(
        (result.status.code(), &result.stdout[..]),
        (Some(1), &b"abc"[..])
    );
    let said = "iconv: incomplete character or shift sequence at end of buffer\n";
    assert_eq!(String::from_utf8(result.stderr).unwrap(), said);
}

/// The limits leave no descriptor for the second input, or none for the input beside the
/// output. The original has emptied the output by then.
#[test]
fn an_input_that_does_not_open_leaves_the_output() {
    let dir = std::env::temp_dir().join(format!("iconv-limit-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut found = Vec::new();
    for script in [
        "ulimit -n 4; exec \"$0\" -o old new",
        "ulimit -n 5; exec \"$0\" -c -o old old",
    ] {
        fs::write(dir.join("old"), "old").unwrap();
        fs::write(dir.join("new"), "new").unwrap();
        let result = Command::new("/bin/sh")
            .args(["-c", script, env!("CARGO_BIN_EXE_iconv")])
            .current_dir(&dir)
            .env("TMPDIR", &dir)
            .output()
            .unwrap();
        let text = fs::read_to_string(dir.join("old")).unwrap();
        found.push((script, result.status.code(), text));
    }
    fs::remove_dir_all(dir).unwrap();
    for (script, status, text) in found {
        assert_eq!((status, &*text), (Some(1), "old"), "{script}");
    }
}

/// More files than there are descriptors, which can be read one at a time.
#[test]
fn many_inputs_need_few_descriptors() {
    let dir = std::env::temp_dir().join(format!("iconv-many-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let names: Vec<String> = (0..40).map(|i| format!("{i:02}")).collect();
    for name in &names {
        fs::write(dir.join(name), format!("{name}\n")).unwrap();
    }
    let mut found = Vec::new();
    for (limit, old) in [(32, ""), (32, "old"), (8, "old"), (64, "old")] {
        fs::write(dir.join("out"), old).unwrap();
        let script = format!("ulimit -n {limit}; exec \"$0\" -o out \"$@\"");
        let result = Command::new("/bin/sh")
            .args(["-c", &script, env!("CARGO_BIN_EXE_iconv")])
            .args(&names)
            .current_dir(&dir)
            .env("TMPDIR", &dir)
            .output()
            .unwrap();
        let said = String::from_utf8(result.stderr).unwrap();
        found.push((said, fs::read_to_string(dir.join("out")).unwrap()));
    }
    fs::remove_dir_all(dir).unwrap();
    let whole: String = names.iter().map(|name| format!("{name}\n")).collect();
    assert_eq!(found, vec![(String::new(), whole); 4]);
}

/// The look at standard input needs a descriptor, and so do the files before it.
#[test]
fn a_file_and_standard_input_need_few_descriptors() {
    let dir = std::env::temp_dir().join(format!("iconv-few-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut found = Vec::new();
    for limit in [5, 6, 7, 8] {
        fs::write(dir.join("one"), "one\n").unwrap();
        fs::write(dir.join("two"), "two\n").unwrap();
        let script = format!("ulimit -n {limit}; exec \"$0\" -o out one -");
        let result = Command::new("/bin/sh")
            .args(["-c", &script, env!("CARGO_BIN_EXE_iconv")])
            .current_dir(&dir)
            .env("TMPDIR", &dir)
            .stdin(fs::File::open(dir.join("two")).unwrap())
            .output()
            .unwrap();
        let said = String::from_utf8(result.stderr).unwrap();
        let text = fs::read_to_string(dir.join("out")).unwrap_or_default();
        let _ = fs::remove_file(dir.join("out"));
        found.push((said, text));
    }
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(found, vec![(String::new(), "one\ntwo\n".into()); 4]);
}

/// One program fills the first pipe before it opens the second.
#[test]
fn pipes_are_opened_in_turn() {
    let dir = std::env::temp_dir().join(format!("iconv-pipes-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let script = "mkfifo a b; echo old > out
        { head -c 200000 /dev/zero > a; head -c 200000 /dev/zero > b; } &
        exec \"$0\" -o out a b";
    let mut child = Command::new("/bin/sh")
        .args(["-c", script, env!("CARGO_BIN_EXE_iconv")])
        .current_dir(&dir)
        .env("TMPDIR", &dir)
        .spawn()
        .unwrap();
    let mut left = 200;
    while child.try_wait().unwrap().is_none() && left > 0 {
        std::thread::sleep(Duration::from_millis(100));
        left -= 1;
    }
    let _ = child.kill();
    let status = child.wait().unwrap();
    let length = fs::metadata(dir.join("out")).unwrap().len();
    fs::remove_dir_all(dir).unwrap();
    assert!(status.success(), "{status}");
    assert_eq!(length, 400_000);
}

/// Ctrl-C while the result goes over the only copy of the text.
#[test]
fn a_signal_leaves_a_whole_copy() {
    let dir = std::env::temp_dir().join(format!("iconv-signal-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let new = b"text\n".repeat(4 << 20);
    let old: Vec<u8> = new.iter().flat_map(|&b| [b, 0]).collect();
    let file = dir.join("file");
    fs::write(&file, &old).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_iconv"))
        .args(["-f", "UTF-16LE", "-t", "UTF-8", "-o"])
        .args([&file, &file])
        .env("TMPDIR", &dir)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let begun = || {
        let mut start = [0; 2];
        let read = fs::File::open(&file).and_then(|mut file| file.read_exact(&mut start));
        read.is_ok() && start == *b"te"
    };
    while child.try_wait().unwrap().is_none() && !begun() {}
    let _ = bu_sys::process::kill(child.id() as i32, Signal::INT.number());
    child.wait().unwrap();
    let whole = fs::read_dir(&dir).unwrap().any(|entry| {
        let text = fs::read(entry.unwrap().path()).unwrap();
        text == old || text == new
    });
    fs::remove_dir_all(dir).unwrap();
    assert!(whole);
}
