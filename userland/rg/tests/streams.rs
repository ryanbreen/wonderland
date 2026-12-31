//! What a suite of cases cannot hold: input from the middle of a file and in pieces, output into
//! the file that is searched, a program for --pre that fails, a line that is too much for -P, and
//! few descriptors or threads.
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
    // Threads read for -U too.
    assert_eq!(run(&["-j2", "-U", "HEADER", "-"]), (Some(1), String::new()));
    assert_eq!(run(&["-j3", "-U", "-c", r"x\nx", "-"]), (Some(0), format!("{}\n", lines - 1)));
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

/// What comes is searched while the one who writes it waits.
#[test]
fn input_is_searched_as_it_comes() {
    let here = Folder::new("live");
    let run = |args: &[&str], pieces: &[(&[u8], &str)]| {
        let mut rg = here.rg(args);
        let mut child = rg.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut answers = child.stdout.take().unwrap();
        for (piece, answer) in pieces {
            input.write_all(piece).unwrap();
            let mut got = vec![0; answer.len()];
            answers.read_exact(&mut got).unwrap();
            assert_eq!(String::from_utf8(got).unwrap(), *answer, "{args:?}");
        }
        (child, input)
    };
    // These know the answer, and end before the input does.
    for args in ["-m1 x -", "-m1 --line-buffered x -", "-m1 -E latin1 x -", "-l x -", "-m1 -P x -"] {
        let args: Vec<_> = args.split(' ').collect();
        let answer = if args[0] == "-l" { "<stdin>\n" } else { "x\n" };
        let (mut child, input) = run(&args, &[(b"x\n", answer)]);
        assert_eq!(child.wait().unwrap().code(), Some(0), "{args:?}");
        drop(input);
    }
    let (mut child, input) = run(&["-q", "x", "-"], &[(b"x\n", "")]);
    assert_eq!(child.wait().unwrap().code(), Some(0));
    drop(input);
    for (set, pieces) in [
        ("none", [(&b"x\n"[..], "x\n"), (b"a\nbx\n", "bx\n")]),
        ("auto", [(b"x\n", "x\n"), (b"\xc3\xa9x\n", "éx\n")]),
        ("latin1", [(b"x\n", "x\n"), (b"\xe9x\n", "éx\n")]),
        ("utf-16le", [(b"x\0\n\0", "x\n"), (b"\xe9\0x\0\n\0", "éx\n")]),
        ("euc-jp", [(b"x\n", "x\n"), (b"\xa4\xa2x\n", "あx\n")]),
        ("iso-2022-jp", [(b"x\n", "x\n"), (b"\x1b$B$\"\x1b(Bx\n", "あx\n")]),
    ] {
        let (mut child, input) = run(&["--line-buffered", "-E", set, "x", "-"], &pieces);
        drop(input);
        assert_eq!(child.wait().unwrap().code(), Some(0), "{set}");
    }
}

/// One thread reads standard input, however often it is named, so that no line is divided.
#[test]
fn input_has_one_reader() {
    let here = Folder::new("reader");
    for _ in 0..20 {
        let mut rg = here.rg(&["-j2", "-x", "needle", "-", "-"]);
        let mut child = rg.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        for piece in [b"nee", b"dle", b"\nx\n"] {
            input.write_all(piece).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(input);
        assert_eq!(told(&child.wait_with_output().unwrap()), (Some(0), "<stdin>:needle\n".into()));
    }
}

/// What a line that is too much for -P says comes after the matches before it, also where many
/// threads search a large file.
#[test]
fn an_error_comes_in_its_place() {
    let here = Folder::new("error");
    let line = format!("hit\n{}\n", "a".repeat(300_000));
    here.file("big", &format!("{line}{}hit\n", "\n".repeat(9 << 20)));
    for threads in ["-j1", "-j2", "-j6"] {
        let run = |way: &str| {
            let output = here.rg(&[threads, way, "-P", "hit|^(a)+\\1$", "big"]).output().unwrap();
            (told(&output), String::from_utf8(output.stderr).unwrap())
        };
        assert_eq!(run("-m1"), ((Some(0), "hit\n".into()), String::new()), "{threads}");
        assert_eq!(run("-q"), ((Some(0), String::new()), String::new()), "{threads}");
        let (told, error) = run("-n");
        assert_eq!(told, (Some(2), "1:hit\n".into()), "{threads}");
        assert!(error.starts_with("rg: big: PCRE2: error matching: "), "{threads}: {error}");
    }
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
        ("long", "#!/bin/sh\nyes | head -c 3000000 >&2\necho hit\nexit 7\n"),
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
    let output = here.rg(&["--pre=./long", "hit", "f"]).output().unwrap();
    assert_eq!(told(&output), (Some(2), "hit\n".into()));
    // Only the start of its messages is kept.
    assert!((1 << 16..1 << 17).contains(&output.stderr.len()), "{}", output.stderr.len());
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

/// A deep folder that goes away while its files are searched is an error with its name.
#[test]
fn a_folder_that_goes_is_told() {
    let here = Folder::new("gone");
    let deep = format!("tree{}", "/a".repeat(8));
    fs::create_dir_all(here.0.join(&deep).join("2")).unwrap();
    for name in ["1", "3"] {
        here.file(&format!("{deep}/{name}"), "hit\n");
    }
    here.file("3", "hit\n");
    let path = here.file("pre", &format!("#!/bin/sh\nmv {deep} away\ncat\n"));
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    let script = "ulimit -n 24; exec \"$0\" --no-config --sort=path --pre=./pre hit tree";
    let mut shell = Command::new("/bin/sh");
    let output = shell.args(["-c", script, env!("CARGO_BIN_EXE_rg")]).current_dir(&here.0).output().unwrap();
    assert_eq!(told(&output), (Some(2), format!("{deep}/1:hit\n")));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(&deep) && error.contains("No such file"), "{error}");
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
        (["-j4", "-Uc", r"no\nno", "large"], "1500000\n"),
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
