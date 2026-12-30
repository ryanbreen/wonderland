//! What a suite of cases cannot hold: input from the middle of a file and in pieces, output into
//! the file that is searched, a program for --pre that fails, and few descriptors or
//! threads.
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::Duration,
};

/// A folder of a test, which goes when the test ends.
struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("rg-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path
    }
    fn rg(&self, args: &[&str]) -> Command {
        let mut rg = Command::new(env!("CARGO_BIN_EXE_rg"));
        rg.arg("--no-config").args(args).current_dir(&self.0).stdin(Stdio::null());
        rg
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn told(output: &Output) -> (Option<i32>, String) {
    (output.status.code(), String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A shell has read the first line of a large file, and rg gets the rest.
#[test]
fn input_starts_where_it_stands() {
    let here = Folder::new("start");
    let lines = 140_000;
    let path = here.file("big", &format!("HEADER\n{}", format!("{}\n", "x".repeat(70)).repeat(lines)));
    let run = |args: &[&str]| {
        let mut file = File::open(&path).unwrap();
        file.read_exact(&mut [0; 7]).unwrap();
        told(&here.rg(args).stdin(file).output().unwrap())
    };
    assert_eq!(run(&["-j2", "-x", "HEADER", "-"]), (Some(1), String::new()));
    assert_eq!(run(&["-j2", "-c", "x", "-"]), (Some(0), format!("{lines}\n")));
    assert_eq!(run(&["-j2", "-n", "-o", "-m1", "^x", "-"]), (Some(0), "1:x\n".into()));
}

/// The mark at the start of a text comes in pieces.
#[test]
fn input_in_pieces_is_one_text() {
    let here = Folder::new("pieces");
    let run = |args: &[&str], pieces: &[&[u8]]| {
        let mut rg = here.rg(args);
        let mut child = rg.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        for piece in pieces {
            input.write_all(piece).unwrap();
            std::thread::sleep(Duration::from_millis(100));
        }
        drop(input);
        told(&child.wait_with_output().unwrap())
    };
    let hit = |text: &str| (Some(0), format!("{text}\n"));
    assert_eq!(run(&["^hit", "-"], &[b"\xef", b"\xbb\xbfhit\n"]), hit("hit"));
    assert_eq!(run(&["-b", "^hit", "-"], &[b"\xef\xbb\xbf", b"hit\n"]), hit("0:hit"));
    assert_eq!(run(&["^hit", "-"], &[b"\xff", b"\xfeh\0", b"i\0t\0\n\0"]), hit("hit"));
}

/// Lines that rg writes are not searched again.
#[test]
fn output_is_not_input() {
    let here = Folder::new("output");
    let run = |args: &[&str]| {
        let path = here.file("hits", "hit\n");
        let file = File::options().append(true).open(&path).unwrap();
        let code = here.rg(args).stdout(file).status().unwrap().code();
        (code, fs::read_to_string(path).unwrap())
    };
    assert_eq!(run(&["-j1", "--line-buffered", "hit", "hits"]), (Some(0), "hit\nhit\n".into()));
    for way in ["-n hit", "-C1 hit", "-v x", "-l hit", "-c hit", "-U hit", "--passthru hit"] {
        for threads in ["-j1", "-j4"] {
            let mut args = vec![threads, "--line-buffered"];
            args.extend(way.split(' ').chain(["."]));
            assert_eq!(run(&args), (Some(1), "hit\n".into()), "{args:?}");
        }
    }
}

/// A program for --pre that fails after rg has left it is no failure, unless it says more.
#[test]
fn a_filter_may_fail_after_the_answer() {
    let here = Folder::new("pre");
    here.file("f", "a\n");
    for (name, text) in [
        ("quiet", "#!/bin/sh\necho hit\nexit 7\n"),
        ("loud", "#!/bin/sh\necho hit\nyes | head -c 3000000\necho oops >&2\nexit 7\n"),
    ] {
        let path = here.file(name, text);
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = |args: &[&str]| told(&here.rg(args).output().unwrap());
    assert_eq!(run(&["-l", "--pre=./quiet", "hit", "f"]), (Some(0), "f\n".into()));
    assert_eq!(run(&["-m1", "--pre=./quiet", "hit", "f"]), (Some(0), "hit\n".into()));
    assert_eq!(run(&["--pre=./quiet", "hit", "f"]), (Some(2), "hit\n".into()));
    assert_eq!(run(&["-l", "--pre=./loud", "hit", "f"]), (Some(2), "f\n".into()));
    assert_eq!(run(&["-c", "--pre=./loud", "hit", "f"]), (Some(2), String::new()));
}

/// With 64 descriptors, a tree of 80 folders, each with a file before the next and one after it.
#[test]
fn a_deep_tree_needs_few_descriptors() {
    let here = Folder::new("deep");
    let mut path = here.0.join("tree");
    for _ in 0..80 {
        fs::create_dir(&path).unwrap();
        fs::write(path.join("b"), "").unwrap();
        fs::write(path.join("z"), "").unwrap();
        path.push("a");
    }
    for order in ["--sort=path", "-j1", "-j4"] {
        let script = "ulimit -n 64; exec \"$0\" --no-config --files \"$1\" tree";
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", script, env!("CARGO_BIN_EXE_rg"), order]).current_dir(&here.0);
        let (code, files) = told(&shell.output().unwrap());
        assert_eq!((code, files.lines().count()), (Some(0), 160), "{order}");
    }
}

/// Where no thread can start, the one that there is does it all. Root may start them.
#[test]
fn one_thread_is_enough() {
    let here = Folder::new("threads");
    here.file("a", "hit\n");
    here.file("b", "hit\n");
    here.file("large", &"no\n".repeat(3_000_000));
    for (args, answer) in [
        (["-j4", "--count", "hit", "."], "a:1\nb:1\n"),
        (["-j4", "--count", "no", "large"], "3000000\n"),
    ] {
        let script = "ulimit -u 1; exec \"$0\" --no-config \"$@\"";
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", script, env!("CARGO_BIN_EXE_rg")]).args(args).current_dir(&here.0);
        let (code, text) = told(&shell.output().unwrap());
        let mut lines: Vec<_> = text.lines().map(|line| line.trim_start_matches("./")).collect();
        lines.sort();
        assert_eq!((code, lines.join("\n") + "\n"), (Some(0), answer.into()), "{args:?}");
    }
}
