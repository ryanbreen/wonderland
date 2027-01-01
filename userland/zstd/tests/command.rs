//! What the suites cannot capture: text that names this program, frames that
//! depend on the encoder and on a second file, holes in a restored file, and
//! refusals where the reference loses data.
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("zstd-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn zstd(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zstd"));
        cmd.env_remove("ZSTD_CLEVEL").env_remove("ZSTD_NBTHREADS");
        cmd.args(args).current_dir(&self.0).output().unwrap()
    }
    fn write(&self, name: &str, data: &[u8]) {
        fs::write(self.0.join(name), data).unwrap();
    }
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }
    fn exists(&self, name: &str) -> bool {
        self.0.join(name).symlink_metadata().is_ok()
    }
    fn directories(&self, names: &[&str]) {
        for name in names {
            fs::create_dir(self.0.join(name)).unwrap();
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn numbered(lines: std::ops::Range<u32>) -> Vec<u8> {
    let line = |n: u32| {
        format!(
            "line {n} of the sample, {}\n",
            n.wrapping_mul(2654435761) >> 7
        )
    };
    lines.map(line).collect::<String>().into_bytes()
}

#[test]
fn a_verbose_listing_describes_each_file() {
    let dir = Scratch::new("list");
    dir.write("text", b"Three\nfour\nTHREE\n");
    assert!(dir.zstd(&["-q", "text"]).status.success());
    let out = dir.zstd(&["-lv", "text.zst"]);
    // zstd 1.5.7 prints the same after a line with its own version.
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "text.zst \n# Zstandard Frames: 1\nDictID: 0\nWindow Size: 17 B (17 B)\n\
         Compressed Size: 30 B (30 B)\nDecompressed Size: 17 B (17 B)\nRatio: 0.5667\n\
         Check: XXH64 5fefd3ab\n\n"
    );
}

#[test]
fn an_older_version_makes_a_small_patch() {
    let dir = Scratch::new("patch");
    let old = numbered(0..60_000);
    let new = [&old[..700_000], b"a new line\n", &old[700_000..]].concat();
    dir.write("old", &old);
    dir.write("new", &new);
    for option in ["--patch-from=old", "-Dold"] {
        // -D takes the next argument.
        let with: Vec<&str> = match option {
            "-Dold" => vec!["-D", "old", "--long"],
            _ => vec![option],
        };
        let args = [&["-q", "-f", "new", "-o", "patch"], &with[..]].concat();
        assert!(dir.zstd(&args).status.success());
        assert!(
            fs::metadata(dir.0.join("patch")).unwrap().len() < 5000,
            "{option}"
        );
        assert!(dir.zstd(&[&["-dc", "patch"], &with[..]].concat()).stdout == new);
        assert_eq!(dir.zstd(&["-dc", "patch"]).status.code(), Some(1));
    }
}

#[test]
fn zeros_become_holes_unless_told_otherwise() {
    let dir = Scratch::new("sparse");
    let size = 40 << 20;
    let mut data = vec![0; size];
    data[0] = 1;
    data[size - 1] = 1;
    dir.write("data", &data);
    assert!(dir.zstd(&["-q", "data"]).status.success());
    for (option, holes) in [("--sparse", true), ("--no-sparse", false)] {
        assert!(dir.zstd(&["-dqf", option, "data.zst"]).status.success());
        let stored = fs::metadata(dir.0.join("data")).unwrap().blocks() * 512;
        assert_eq!(stored < size as u64 / 2, holes, "{option} {stored}");
        assert!(fs::read(dir.0.join("data")).unwrap() == data);
    }
}

#[test]
fn a_bad_option_is_followed_by_help_unless_quiet() {
    let dir = Scratch::new("usage");
    let text = |args: &[&str]| String::from_utf8(dir.zstd(args).stderr).unwrap();
    assert!(text(&["--nosuch"]).starts_with("Incorrect parameter: --nosuch \nUsage: zstd "));
    assert_eq!(
        text(&["-q", "--nosuch"]),
        "Incorrect parameter: --nosuch \n"
    );
}

#[test]
fn a_failed_join_keeps_the_previous_output() {
    let dir = Scratch::new("join");
    dir.write("first", b"first\n");
    dir.write("result", b"earlier\n");
    let out = dir.zstd(&["-f", "-o", "result", "first", "absent"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(dir.read("result"), b"earlier\n");
    let out = dir.zstd(&["-f", "-o", "new", "absent", "first"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!dir.exists("new"));
}

#[test]
fn an_output_never_replaces_an_input() {
    let dir = Scratch::new("input");
    dir.write("log", b"today\n");
    dir.write("log.zst", b"yesterday\n");
    symlink("log.zst", dir.0.join("link")).unwrap();
    for args in [
        &["log", "log.zst"][..],
        &["log", "link"],
        // This one is skipped.
        &["--exclude-compressed", "log", "./log.zst"],
        &["-o", "log.zst", "-D", "log.zst", "log"],
    ] {
        let out = dir.zstd(&[&["-f", "--rm"], args].concat());
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(dir.read("log"), b"today\n");
        // A later input is still converted, and then its own result holds it.
        for made in ["log.zst.zst", "link.zst"] {
            if dir.exists(made) {
                assert_eq!(dir.zstd(&["-dc", made]).stdout, b"yesterday\n");
                fs::remove_file(dir.0.join(made)).unwrap();
            }
        }
        if !dir.exists("log.zst") {
            dir.write("log.zst", b"yesterday\n");
        }
        if !dir.exists("link") {
            symlink("log.zst", dir.0.join("link")).unwrap();
        }
        assert_eq!(dir.read("log.zst"), b"yesterday\n");
    }
    // An input that is done has left its name free.
    assert!(dir.zstd(&["-f", "--rm", "log.zst", "log"]).status.success());
    assert_eq!(dir.zstd(&["-dc", "log.zst"]).stdout, b"today\n");
    assert_eq!(dir.zstd(&["-dc", "log.zst.zst"]).stdout, b"yesterday\n");
}

#[test]
fn an_output_never_replaces_an_earlier_one() {
    let dir = Scratch::new("shared");
    dir.directories(&["a", "b", "out", "case"]);
    dir.write("case/log", b"");
    let same = dir.exists("case/LOG");
    dir.write("a/log", b"first\n");
    for (other, clash) in [("b/log", true), ("b/LOG", same)] {
        dir.write(other, b"second\n");
        let args = ["-f", "--rm", "--output-dir-flat=out", "a/log", other];
        let out = dir.zstd(&args);
        assert_eq!(out.status.code(), Some(i32::from(clash)), "{other}");
        // The first input is converted, and the second one stays.
        assert!(!dir.exists("a/log"));
        assert_eq!(dir.zstd(&["-dc", "out/log.zst"]).stdout, b"first\n");
        assert_eq!(dir.exists(other), clash);
        fs::remove_file(dir.0.join("out/log.zst")).unwrap();
        dir.write("a/log", b"first\n");
        if clash {
            fs::remove_file(dir.0.join(other)).unwrap();
        }
    }
}

#[test]
fn an_output_is_never_its_own_temporary_file() {
    let dir = Scratch::new("reserved");
    dir.directories(&["case"]);
    dir.write("case/log", b"");
    let same = dir.exists("case/LOG");
    // The shell's process becomes zstd's, so $$ is the number in the name.
    for (name, clash) in [(".zstd-", true), (".ZSTD-", same)] {
        dir.write("report", b"first\n");
        let script = format!("exec \"$0\" -f --rm -o {name}$$ report");
        let out = Command::new("/bin/sh")
            .args(["-c", &script, env!("CARGO_BIN_EXE_zstd")])
            .current_dir(&dir.0)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(i32::from(clash)), "{name}");
        assert_eq!(dir.exists("report"), clash);
        // The directory, and either the input or its output.
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }
}

#[test]
fn a_closed_output_ends_the_work() {
    let dir = Scratch::new("closed");
    dir.write("a", b"data\n");
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "exec \"$0\" -c a a >&-", env!("CARGO_BIN_EXE_zstd")]);
    let out = cmd.current_dir(&dir.0).output().unwrap();
    assert_eq!(out.status.code(), Some(70));
    assert_eq!(out.stderr.iter().filter(|&&b| b == b'\n').count(), 1);
}

#[test]
fn a_closed_output_ends_the_wait_for_more_input() {
    let dir = Scratch::new("waiting");
    dir.write("a", &vec![0; 5 << 19]);
    let frame = dir.zstd(&["-c", "a"]).stdout;
    let mut zstd = Command::new("sh")
        .args(["-c", "trap '' PIPE; exec \"$0\" -dc"])
        .arg(env!("CARGO_BIN_EXE_zstd"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = zstd.stdin.take().unwrap();
    input.write_all(&frame).unwrap();
    let mut out = zstd.stdout.take().unwrap();
    // The first write takes so long that a thread does the rest.
    out.read_exact(&mut [0]).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    out.read_exact(&mut vec![0; 2 << 20]).unwrap();
    // By now all blocks are restored, and zstd waits for another frame. The thread still writes.
    std::thread::sleep(Duration::from_millis(200));
    drop(out);
    let start = Instant::now();
    while zstd.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let ended = zstd.try_wait().unwrap();
    drop(input);
    let said = zstd.wait_with_output().unwrap().stderr;
    assert_eq!(ended.and_then(|status| status.code()), Some(70));
    assert!(
        String::from_utf8_lossy(&said).contains("Write error : cannot write block : Broken pipe")
    );
}

#[test]
fn removal_waits_for_an_output_in_place() {
    let dir = Scratch::new("removal");
    dir.directories(&["blocked.zst"]);
    dir.write("blocked", b"first\n");
    dir.write("good", b"second\n");
    symlink("/dev/null", dir.0.join("device.zst")).unwrap();
    dir.write("device", b"third\n");
    let out = dir.zstd(&["-f", "--rm", "good", "blocked", "device"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(dir.read("blocked"), b"first\n");
    // The file before the failure is done, and a device keeps nothing.
    assert!(!dir.exists("good"));
    assert_eq!(dir.zstd(&["-dc", "good.zst"]).stdout, b"second\n");
    assert_eq!(dir.read("device"), b"third\n");
}

#[test]
fn removal_keeps_the_dictionary() {
    let dir = Scratch::new("dictionary");
    dir.directories(&["data"]);
    let words = numbered(0..50);
    dir.write("data/dict", &words);
    dir.write("data/log", &words[100..]);
    let out = dir.zstd(&["-r", "--rm", "-D", "data/dict", "data"]);
    assert_eq!(out.status.code(), Some(1));
    let said = b"zstd: cannot use data/dict as an input file and dictionary \n";
    assert!(out.stderr.starts_with(said));
    assert_eq!(dir.read("data/dict"), words);
    assert!(!dir.exists("data/dict.zst") && !dir.exists("data/log"));
    let back = dir.zstd(&["-dc", "-D", "data/dict", "data/log.zst"]);
    assert_eq!(back.stdout, words[100..]);
    // A frame can be the dictionary of another one.
    fs::rename(dir.0.join("data/log.zst"), dir.0.join("frame.zst")).unwrap();
    let args = ["-d", "--rm", "-D", "frame.zst", "frame.zst"];
    assert_eq!(dir.zstd(&args).status.code(), Some(1));
    assert!(dir.exists("frame.zst"));
}

#[test]
fn data_after_a_gzip_stream_is_an_error() {
    let dir = Scratch::new("trailing");
    dir.write("log", b"first\n");
    assert!(dir.zstd(&["--format=gzip", "--rm", "log"]).status.success());
    let mut data = dir.read("log.gz");
    data.extend(b"more data");
    dir.write("log.gz", &data);
    let out = dir.zstd(&["-d", "--rm", "log.gz"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"zstd: log.gz: unsupported format \n");
    assert_eq!(dir.read("log.gz"), data);
    assert!(!dir.exists("log"));
}

#[test]
fn removal_keeps_a_file_that_changed_after_it_was_read() {
    let dir = Scratch::new("rotated");
    // zstd reads a pipe until it is closed, which leaves time for the change.
    let made = Command::new("mkfifo").arg(dir.0.join("log")).status();
    assert!(made.unwrap().success());
    let zstd = Command::new(env!("CARGO_BIN_EXE_zstd"))
        .args(["-f", "--rm", "log"])
        .current_dir(&dir.0)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = fs::File::create(dir.0.join("log")).unwrap();
    pipe.write_all(b"first\n").unwrap();
    fs::rename(dir.0.join("log"), dir.0.join("log.1")).unwrap();
    dir.write("log", b"second\n");
    drop(pipe);
    let out = zstd.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(dir.read("log"), b"second\n");
    assert_eq!(dir.zstd(&["-dc", "log.zst"]).stdout, b"first\n");
}

#[test]
fn removal_keeps_a_file_that_was_written_to_with_its_time_set_back() {
    let dir = Scratch::new("overwritten");
    dir.write("log", b"first\n");
    dir.write("log.zst", b"");
    let time = fs::metadata(dir.0.join("log")).unwrap().modified().unwrap();
    let mut zstd = Command::new(env!("CARGO_BIN_EXE_zstd"))
        .args(["--rm", "log"])
        .current_dir(&dir.0)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The question comes after zstd has opened the input.
    let mut said = zstd.stderr.take().unwrap();
    let mut question = Vec::new();
    while !question.ends_with(b"(y/n) ? ") {
        let mut byte = [0];
        said.read_exact(&mut byte).unwrap();
        question.push(byte[0]);
    }
    let mut log = fs::File::options()
        .write(true)
        .open(dir.0.join("log"))
        .unwrap();
    log.write_all(b"other\n").unwrap();
    log.set_modified(time).unwrap();
    drop(log);
    zstd.stdin.take().unwrap().write_all(b"y\n").unwrap();
    assert_eq!(zstd.wait().unwrap().code(), Some(1));
    assert_eq!(dir.read("log"), b"other\n");
}

#[test]
fn removal_keeps_the_dictionary_that_was_loaded() {
    let dir = Scratch::new("exchanged");
    dir.directories(&["data"]);
    // zstd reads a pipe until it is closed, so the names can change meanwhile.
    let made = Command::new("mkfifo").arg(dir.0.join("data/dict")).status();
    assert!(made.unwrap().success());
    let words = numbered(0..50);
    dir.write("data/log", &words[100..]);
    let mut zstd = Command::new(env!("CARGO_BIN_EXE_zstd"))
        .args(["-r", "--rm", "-D", "data/dict", "data"])
        .current_dir(&dir.0)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut pipe = fs::File::create(dir.0.join("data/dict")).unwrap();
    pipe.write_all(&words).unwrap();
    fs::rename(dir.0.join("data/dict"), dir.0.join("data/log")).unwrap();
    dir.write("data/dict", b"another dictionary\n");
    drop(pipe);
    // A program that takes the pipe for an input waits for a writer.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let status = loop {
        if let Some(status) = zstd.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > end {
            zstd.kill().unwrap();
            zstd.wait().unwrap();
            panic!("zstd read the dictionary's file as an input");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(1));
    assert!(dir.exists("data/log") && !dir.exists("data/log.zst"));
    // The file that has the dictionary's name now is only an input.
    assert!(dir.exists("data/dict.zst") && !dir.exists("data/dict"));
}

#[test]
fn mirrored_outputs_stay_in_the_chosen_directory() {
    let dir = Scratch::new("mirror");
    dir.directories(&["d", "d/e", "other", "real"]);
    dir.write("d/name", b"first\n");
    dir.write("d/e/name", b"second\n");
    symlink("real", dir.0.join("out")).unwrap();
    symlink("../other", dir.0.join("real/d")).unwrap();
    let args = [
        "-f",
        "--rm",
        "--output-dir-mirror=out",
        "d/name",
        "d/e/name",
    ];
    assert_eq!(dir.zstd(&args).status.code(), Some(1));
    assert_eq!(fs::read_dir(dir.0.join("other")).unwrap().count(), 0);
    assert!(dir.exists("d/name") && dir.exists("d/e/name"));

    // The chosen directory can be a link itself.
    fs::remove_file(dir.0.join("real/d")).unwrap();
    assert!(dir.zstd(&args).status.success());
    assert!(dir.exists("real/d/name.zst") && dir.exists("real/d/e/name.zst"));
}

#[test]
fn an_output_directory_does_not_lead_to_a_device() {
    let dir = Scratch::new("device");
    dir.directories(&["out"]);
    dir.write("name", b"first\n");
    symlink("/dev/null", dir.0.join("out/name.zst")).unwrap();
    let args = ["-f", "--rm", "--output-dir-flat", "out", "name"];
    assert!(dir.zstd(&args).status.success());
    assert_eq!(dir.zstd(&["-dc", "out/name.zst"]).stdout, b"first\n");
}

#[test]
fn a_number_apart_from_its_option_is_refused() {
    let dir = Scratch::new("apart");
    dir.write("2", b"first\n");
    dir.write("data", b"second\n");
    for option in ["-T", "-B", "-M", "-qT"] {
        let out = dir.zstd(&["--rm", option, "2", "data"]);
        assert_eq!(out.status.code(), Some(1), "{option}");
        assert!(dir.exists("2") && dir.exists("data"), "{option}");
        assert!(!dir.exists("2.zst") && !dir.exists("data.zst"), "{option}");
    }
    assert!(dir
        .zstd(&["-q", "-T2", "-B1M", "-M8M", "data"])
        .status
        .success());
}

#[test]
fn help_and_version_name_the_command() {
    let dir = Scratch::new("about");
    let text = |args: &[&str]| {
        let out = dir.zstd(args);
        assert!(out.status.success() && out.stderr.is_empty());
        String::from_utf8(out.stdout).unwrap()
    };
    for option in ["-h", "-H", "--help"] {
        assert_eq!(text(&[option]), include_str!("help.txt"));
    }
    let version = env!("CARGO_PKG_VERSION");
    for option in ["-V", "--version"] {
        assert_eq!(text(&[option]), format!("zstd (Wonderland) {version}\n"));
    }
    // Scripts read the number alone.
    assert_eq!(text(&["-q", "-V"]), format!("{version}\n"));
}

#[test]
fn a_trace_adds_nothing_to_a_file_that_the_run_needs() {
    let dir = Scratch::new("trace");
    let words = numbered(0..50);
    dir.write("dict", &words);
    dir.write("log", &words[100..]);
    dir.write("log.zst", b"earlier\n");
    symlink("dict", dir.0.join("link")).unwrap();
    symlink("new", dir.0.join("ahead")).unwrap();
    for args in [
        &["-D", "dict", "--trace=dict", "log"][..],
        &["-D", "dict", "--trace=link", "log"],
        &["--patch-from=dict", "--trace=./dict", "log"],
        &["--trace=log", "log"],
        &["--trace=log.zst", "log"],
        &["--trace=new", "-o", "new", "log"],
        &["--trace=ahead", "-o", "./new", "log"],
    ] {
        let out = dir.zstd(&[&["-f", "--rm"], args].concat());
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(dir.read("dict"), words);
        assert_eq!(dir.read("log"), words[100..]);
        assert_eq!(dir.read("log.zst"), b"earlier\n");
        assert!(!dir.exists("new"));
    }
    // Standard input and output can be files as well.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_zstd"));
    cmd.arg("--trace=log").current_dir(&dir.0);
    cmd.stdin(fs::File::open(dir.0.join("log")).unwrap());
    assert_eq!(cmd.output().unwrap().status.code(), Some(1));
    assert_eq!(dir.read("log"), words[100..]);
    // Beside an input that is standard input, the result goes to standard output.
    let run = |args: &[&str], out: Stdio| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zstd"));
        cmd.args(args).current_dir(&dir.0).stdout(out);
        cmd.stdin(fs::File::open(dir.0.join("log")).unwrap());
        cmd.output().unwrap()
    };
    let out = fs::File::create(dir.0.join("out")).unwrap();
    let got = run(&["--trace=out", "-", "dict"], out.into());
    assert_eq!(got.status.code(), Some(1), "{got:?}");
    assert_eq!(dir.read("out"), b"");
    // A test writes no results, so the trace can have standard output.
    dir.zstd(&["-qf", "log", "-o", "good.zst"]);
    for (args, inputs) in [
        (&["-t", "--trace=/dev/stdout", "-", "good.zst"][..], 2),
        (&["-t", "--trace=/dev/stdout", "-"], 1),
        (&["-tc", "--trace=/dev/stdout", "good.zst"], 1),
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zstd"));
        cmd.args(args).current_dir(&dir.0);
        cmd.stdin(fs::File::open(dir.0.join("good.zst")).unwrap());
        let got = cmd.output().unwrap();
        assert!(got.status.success(), "{got:?}");
        let lines = got.stdout.iter().filter(|&&b| b == b'\n').count();
        assert_eq!(lines, 1 + inputs, "{got:?}");
    }
    // A pipe can hold only one of the two. Nothing opens it, or this would wait.
    let made = Command::new("mkfifo").arg(dir.0.join("pipe")).status();
    assert!(made.unwrap().success());
    let got = dir.zstd(&["-f", "--trace=pipe", "-o", "pipe", "log"]);
    assert_eq!(got.status.code(), Some(1), "{got:?}");
    // The trace does not stand in for an input that is missing.
    let got = dir.zstd(&["--trace=none", "none"]);
    assert_eq!(got.status.code(), Some(1), "{got:?}");
    let said = String::from_utf8(got.stderr).unwrap();
    assert!(said.contains("can't stat none"), "{said}");
    assert!(!dir.exists("none") && !dir.exists("none.zst"));
    // Only zstd's own format leaves a line, below the header.
    for args in [["-qf", "--format=gzip"], ["-qf", "-D"]] {
        let more = if args[1] == "-D" { &["dict"][..] } else { &[] };
        let args = [&args, more, &["--trace=t.csv", "log"]].concat();
        assert!(dir.zstd(&args).status.success());
    }
    assert_eq!(dir.read("t.csv").split(|&b| b == b'\n').count(), 3);
}

/// Twelve records in files, and their names behind the arguments.
fn samples<'a>(dir: &Scratch, args: &[&'a str]) -> Vec<&'a str> {
    const NAMES: [&str; 12] = [
        "s0", "s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11",
    ];
    for (n, name) in (0..).zip(NAMES) {
        dir.write(name, &numbered(n..n + 40));
    }
    [args, &NAMES].concat()
}

#[test]
fn a_dictionary_is_replaced_as_a_whole_or_not_at_all() {
    let dir = Scratch::new("retrain");
    let args = samples(&dir, &["-q", "--train", "-o", "link"]);
    dir.write("dict", b"earlier\n");
    let mode = |mode| fs::set_permissions(dir.0.join("dict"), fs::Permissions::from_mode(mode));
    mode(0o640).unwrap();
    symlink("dict", dir.0.join("link")).unwrap();
    // A limit on the size of files stands for a full disk.
    let script = "trap '' XFSZ; ulimit -f 1; exec \"$0\" \"$@\"";
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", script, env!("CARGO_BIN_EXE_zstd")]);
    let out = cmd.args(&args).current_dir(&dir.0).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(dir.read("dict"), b"earlier\n");
    let count = || fs::read_dir(&dir.0).unwrap().count();
    assert_eq!(count(), 14);
    assert!(dir.zstd(&args).status.success());
    let made = dir.read("dict");
    assert!(made.starts_with(&0xec30_a437u32.to_le_bytes()));
    let meta = |name| fs::symlink_metadata(dir.0.join(name)).unwrap();
    assert_eq!(meta("dict").mode() & 0o777, 0o640);
    assert!(meta("link").is_symlink());
    assert_eq!(count(), 14);
    // A link that leads nowhere stays too, and its file is made.
    fs::remove_file(dir.0.join("dict")).unwrap();
    assert!(dir.zstd(&args).status.success());
    assert_eq!(dir.read("dict"), made);
    assert!(meta("link").is_symlink());
    assert_eq!(count(), 14);
    // A sample stays, and a device takes the data itself.
    let args = samples(&dir, &["-q", "--train", "-o", "s3"]);
    assert_eq!(dir.zstd(&args).status.code(), Some(1));
    assert_eq!(dir.read("s3"), numbered(3..43));
    let args = samples(&dir, &["-q", "--train", "-o", "/dev/null"]);
    assert!(dir.zstd(&args).status.success());
}

#[test]
fn samples_are_as_long_as_the_block_size_says() {
    let dir = Scratch::new("blocks");
    let text = numbered(0..60_000);
    dir.write("text", &text[..1 << 20]);
    let train = |size| dir.zstd(&["-q", "--train", size, "--maxdict=4KB", "text"]);
    // Four pieces are too few, and eight are enough. The reference stops at an
    // assertion for the first two sizes.
    assert_eq!(train("-B256K").status.code(), Some(14));
    assert!(train("-B200K").status.success());
    assert!(train("-B128K").status.success());
}

#[test]
fn a_benchmark_ends_at_the_highest_level() {
    let dir = Scratch::new("levels");
    dir.write("text", b"Three\nfour\nTHREE\n");
    let levels = |args: &[&str]| {
        let out = dir.zstd(&[&["-q", "-i0", "text"], args].concat());
        let text = String::from_utf8(out.stdout).unwrap();
        let results = text.lines().filter(|line| line.starts_with('-'));
        results
            .map(|line| line.split(' ').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(levels(&["-b20", "-e30"]), ["-20", "-21", "-22"]);
    assert_eq!(levels(&["-b30", "-e40"]), ["-22"]);
}

/// A frame with the reserved bit, or with a window of 2 to the 32nd, is not good for a listing
/// either.
#[test]
fn a_listing_refuses_what_no_decoder_takes() {
    let scratch = Scratch::new("reserved");
    for (bits, next, status) in [(0x20, 1, 0), (0x28, 1, 1), (0, 21 << 3, 0), (0, 22 << 3, 1)] {
        let frame = [0x28, 0xb5, 0x2f, 0xfd, bits, next, 9, 0, 0, b'x'];
        scratch.write("a.zst", &frame);
        assert_eq!(scratch.zstd(&["-l", "a.zst"]).status.code(), Some(status));
    }
}
