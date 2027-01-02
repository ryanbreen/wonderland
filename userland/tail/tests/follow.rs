use std::fs;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A folder that takes the file's place is waited out. The words are the
/// original's when it reads the name at intervals.
#[test]
fn a_folder_in_the_place_of_the_file() {
    let root = std::env::temp_dir().join(format!("tail-follow-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let [file, log] = ["l", "log"].map(|name| root.join(name));
    fs::write(&file, "one\n").unwrap();
    let out = fs::File::create(&log).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tail"))
        .args(["-F", "-s0.02", "--max-unchanged-stats=1", "l"])
        .current_dir(&root)
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let wait = |text: &str| {
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            let mut seen = String::new();
            fs::File::open(&log)
                .unwrap()
                .read_to_string(&mut seen)
                .unwrap();
            if seen.ends_with(text) || Instant::now() > limit {
                return seen;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait("one\n");
    // Both changes are one for whoever looks at the name.
    let folder = root.join("folder");
    fs::create_dir(&folder).unwrap();
    fs::rename(&file, root.join("old")).unwrap();
    fs::rename(&folder, &file).unwrap();
    wait("untailable file\n");
    fs::remove_dir(&file).unwrap();
    fs::write(&file, "two\n").unwrap();
    let seen = wait("two\n");
    child.kill().unwrap();
    child.wait().unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(seen.starts_with("one\n"), "{seen}");
    assert!(
        seen.contains("tail: 'l' has been replaced with an untailable file\n"),
        "{seen}"
    );
    assert!(seen.ends_with("two\n"), "{seen}");
}

/// New data and a new file with the name are there long before the next look.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
#[test]
fn news_does_not_wait_for_the_interval() {
    use std::io::{BufRead, BufReader, Write};
    let root = std::env::temp_dir().join(format!("tail-news-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("log");
    fs::write(&file, "one\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tail"))
        .args(["-F", "-s3600", "log"])
        .current_dir(&root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(lines.next().unwrap().unwrap(), "one");
    let mut log = fs::File::options().append(true).open(&file).unwrap();
    log.write_all(b"two\n").unwrap();
    assert_eq!(lines.next().unwrap().unwrap(), "two");
    fs::rename(&file, root.join("log.1")).unwrap();
    fs::write(&file, "three\n").unwrap();
    assert_eq!(lines.next().unwrap().unwrap(), "three");
    child.kill().unwrap();
    child.wait().unwrap();
    fs::remove_dir_all(root).unwrap();
}

/// The reader of the output is slow, and the file is another one before its watch begins.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
#[test]
fn a_file_replaced_before_the_watch_is_seen() {
    use std::io::{BufRead, BufReader};
    let root = std::env::temp_dir().join(format!("tail-early-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("log");
    fs::write(&file, "one\n").unwrap();
    // More than a pipe holds.
    fs::write(root.join("large"), "much\n".repeat(400_000)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tail"))
        .args(["-qF", "-s3600", "-c+1", "log", "large"])
        .current_dir(&root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(Result::unwrap);
    assert_eq!(lines.next().unwrap(), "one");
    fs::write(root.join("new"), "two\n").unwrap();
    fs::rename(root.join("new"), &file).unwrap();
    assert_eq!(lines.find(|line| line != "much").unwrap(), "two");
    child.kill().unwrap();
    child.wait().unwrap();
    fs::remove_dir_all(root).unwrap();
}
