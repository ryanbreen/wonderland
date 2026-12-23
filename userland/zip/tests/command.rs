//! What the suite cannot capture: logs that hold the time, a named pipe, text
//! that names this program, prompts that the reference repeats without end, and
//! failures that leave its own archives in another state.
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("zip-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zip"));
        cmd.env_remove("ZIPOPT").env_remove("ZIP");
        cmd.args(args).current_dir(&self.0);
        cmd
    }
    fn zip(&self, args: &[&str]) -> Output {
        self.command(args).stdin(Stdio::null()).output().unwrap()
    }
    fn answer(&self, args: &[&str], input: &str) -> Output {
        let mut cmd = self.command(args);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = cmd.stderr(Stdio::piped()).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        child.wait_with_output().unwrap()
    }
    fn write(&self, name: &str, data: &[u8]) {
        fs::write(self.0.join(name), data).unwrap();
    }
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }
    fn exists(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn a_log_holds_the_command_and_on_request_its_messages() {
    let dir = Scratch::new("log");
    dir.write("text", b"text\n");
    let lines = |name: &str| {
        text(&dir.read(name))
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert!(dir
        .zip(&["-X0", "-lf", "log", "a.zip", "text"])
        .status
        .success());
    let first = lines("log.log");
    assert!(first[1].starts_with("Zip log opened "), "{first:?}");
    assert_eq!(first[3], " -X0 -lf log a.zip text ");
    assert_eq!(first[4], "Total 1 entries (5 bytes)");
    assert!(first[5].starts_with("Done "));

    let args = ["-X0", "-lf", "log", "-la", "-li", "a.zip", "text"];
    assert!(dir.zip(&args).status.success());
    let both = lines("log.log");
    assert_eq!(both[..first.len()], first);
    assert!(both[first.len()..].contains(&"updating: text (stored 0%)".into()));
}

#[test]
fn a_named_pipe_is_read_only_on_request() {
    let dir = Scratch::new("fifo");
    let pipe = dir.0.join("pipe");
    assert!(Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    let out = dir.zip(&["a.zip", "pipe"]);
    assert_eq!(out.status.code(), Some(12));
    assert!(text(&out.stdout).contains("ignoring FIFO (Named Pipe) - use -FI to read: pipe"));

    let writer = std::thread::spawn(move || fs::write(pipe, b"through a pipe\n"));
    let out = dir.zip(&["-0", "-FI", "a.zip", "pipe"]);
    writer.join().unwrap().unwrap();
    assert!(out.status.success());
    let archive = dir.read("a.zip");
    assert!(archive.windows(15).any(|w| w == b"through a pipe\n"));
}

#[test]
fn a_failed_test_keeps_the_archive_and_the_files() {
    let dir = Scratch::new("test");
    dir.write("a", b"first\n");
    dir.write("b", b"second\n");
    assert!(dir.zip(&["-q", "old.zip", "a"]).status.success());
    let old = dir.read("old.zip");
    for archive in ["old.zip", "new.zip"] {
        let out = dir.zip(&["-m", "-T", "-TT", "false", archive, "b"]);
        assert_eq!(out.status.code(), Some(8));
        assert_eq!(dir.read("b"), b"second\n");
    }
    assert_eq!(dir.read("old.zip"), old);
    assert!(!dir.exists("new.zip"));
}

#[test]
fn moving_keeps_a_file_that_cannot_be_read() {
    let dir = Scratch::new("move");
    dir.write("a", b"first\n");
    dir.write("b", b"second\n");
    let b = dir.0.join("b");
    fs::set_permissions(&b, fs::Permissions::from_mode(0)).unwrap();
    if fs::read(&b).is_ok() {
        // The superuser can read everything.
        return;
    }
    let out = dir.zip(&["-m", "-0", "a.zip", "a", "b"]);
    assert_eq!(out.status.code(), Some(18));
    // The archive holds the other file, which can go.
    assert!(dir.exists("b") && !dir.exists("a"));
    assert!(dir.read("a.zip").windows(6).any(|w| w == b"first\n"));
}

#[test]
fn volumes_join_into_the_whole_archive() {
    let dir = Scratch::new("volumes");
    let data: Vec<u8> = (0..200_000u32)
        .map(|n| (n.wrapping_mul(2654435761) >> 24) as u8)
        .collect();
    dir.write("data", &data);
    dir.write("text", b"text\n");
    assert!(dir
        .zip(&["-qX0", "whole.zip", "data", "text"])
        .status
        .success());
    let split = ["-qX0", "-s", "64k", "split.zip", "data", "text"];
    assert!(dir.zip(&split).status.success());
    assert_eq!(dir.read("split.z01").len(), 65536);
    assert!(dir.exists("split.z03"));
    let join = ["-q", "-s", "0", "split.zip", "--out", "joined.zip"];
    assert!(dir.zip(&join).status.success());
    assert!(dir.read("joined.zip") == dir.read("whole.zip"));

    fs::remove_file(dir.0.join("split.z02")).unwrap();
    fs::remove_file(dir.0.join("joined.zip")).unwrap();
    assert_eq!(dir.zip(&join).status.code(), Some(18));
    assert!(!dir.exists("joined.zip"));
}

#[test]
fn salvage_reads_what_is_left() {
    let dir = Scratch::new("salvage");
    dir.write("a", b"first\n");
    dir.write("b", b"second\n");
    assert!(dir.zip(&["-qX0", "two.zip", "a", "b"]).status.success());
    let two = dir.read("two.zip");
    // Each entry has 31 bytes in front of its data.
    let (first, second) = (31 + 6, 31 + 6 + 31 + 7);
    for (cut, answer, whole) in [
        (second, "y\n", second),
        (second, "n\n", second),
        (second - 1, "", first),
    ] {
        dir.write("cut.zip", &two[..cut]);
        let out = dir.answer(&["-FF", "cut.zip", "--out", "out.zip"], answer);
        assert!(out.status.success(), "{}", text(&out.stdout));
        let lost = text(&out.stdout).contains("could not find split: cut.z01");
        assert_eq!(lost, answer == "n\n");
        let made = dir.read("out.zip");
        assert_eq!(made[..whole], two[..whole]);
        assert_eq!(made[whole..whole + 4], *b"PK\x01\x02");
    }
}

#[test]
fn information_about_the_program() {
    let dir = Scratch::new("about");
    let options = text(&dir.zip(&["-so"]).stdout);
    assert!(options.contains(" TT  unzip-command       req   "));
    assert!(text(&dir.zip(&["-h2"]).stdout).contains("Patterns:\n"));
    assert!(text(&dir.zip(&["-L"]).stdout).contains("MIT"));
    let out = dir.zip(&["-sc", "-X", "a.zip", "text"]);
    assert_eq!(out.status.code(), Some(9));
    assert!(text(&out.stdout).starts_with("command line:\n'zip'  '-sc'"));
}
