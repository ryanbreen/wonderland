//! What the suite cannot capture: logs that hold the time, a named pipe, text
//! that names this program, prompts that the reference repeats without end,
//! failures that leave its own archives in another state, and refusals where it
//! loses files.
use std::{
    fs,
    io::Write,
    os::unix::fs::{symlink, PermissionsExt},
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
    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.0).unwrap();
        let mut names: Vec<_> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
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
fn moving_keeps_a_file_that_changed_after_it_was_read() {
    let dir = Scratch::new("rotated");
    // The test command runs between the reading and the removal.
    for (change, left) in [
        ("mv log log.1 && echo second > log", &b"second\n"[..]),
        ("echo second >> log", b"first\nsecond\n"),
    ] {
        dir.write("log", b"first\n");
        dir.write("other", b"third\n");
        // The archive's name follows the command, and is a comment here.
        let test = format!("{change} #");
        let out = dir.zip(&["-m0", "-T", "-TT", &test, "a.zip", "log", "other"]);
        assert_eq!(out.status.code(), Some(18), "{change}");
        let said = "zip warning: could not delete log: changed after it was read";
        assert!(text(&out.stdout).contains(said), "{}", text(&out.stdout));
        assert_eq!(dir.read("log"), left);
        assert!(!dir.exists("other"));
        let made = dir.read("a.zip");
        assert!(made.windows(6).any(|w| w == b"first\n"));
        fs::remove_file(dir.0.join("a.zip")).unwrap();
    }
    // Neither the length nor the modification time shows these two changes.
    let old = "touch -t 202001010000 log";
    for (change, left) in [
        (format!("printf 'other\\n' > log && {old}"), true),
        ("rm log && ln -s nowhere log".into(), false),
    ] {
        dir.write("log", b"first\n");
        let mut set = Command::new("sh");
        set.args(["-c", old]).current_dir(&dir.0);
        assert!(set.status().unwrap().success());
        let test = format!("{change} #");
        let out = dir.zip(&["-m0", "-T", "-TT", &test, "a.zip", "log"]);
        assert_eq!(out.status.code(), Some(18), "{change}");
        assert_eq!(dir.exists("log"), left);
        if left {
            assert_eq!(dir.read("log"), b"other\n");
        }
        // A link that leads nowhere stays too.
        fs::remove_file(dir.0.join("log")).unwrap();
        fs::remove_file(dir.0.join("a.zip")).unwrap();
    }
    // To delete one name of a file changes the file, but this is no other
    // program's doing: all its names can go.
    dir.write("a", b"first\n");
    fs::hard_link(dir.0.join("a"), dir.0.join("b")).unwrap();
    symlink("a", dir.0.join("c")).unwrap();
    fs::hard_link(dir.0.join("a"), dir.0.join("d")).unwrap();
    let out = dir.zip(&["-m", "names.zip", "a", "b", "c", "d"]);
    assert!(out.status.success(), "{}", text(&out.stdout));
    for name in ["a", "b", "c", "d"] {
        assert!(dir.0.join(name).symlink_metadata().is_err(), "{name}");
    }
    // A link and its file can both go, in either order.
    for (link, file) in [("a", "b"), ("b", "a")] {
        dir.write(file, b"first\n");
        symlink(file, dir.0.join(link)).unwrap();
        assert!(dir.zip(&["-m", "both.zip", "a", "b"]).status.success());
        assert!(!dir.exists("a") && !dir.exists("b"));
        fs::remove_file(dir.0.join("both.zip")).unwrap();
    }
    // A link gives a folder and its files a second path. The link stays.
    symlink("folder", dir.0.join("also")).unwrap();
    let before = dir.names();
    for names in [["folder", "also"], ["also", "folder"]] {
        fs::create_dir(dir.0.join("folder")).unwrap();
        dir.write("folder/file", b"first\n");
        let out = dir.zip(&["-rm", "paths.zip", names[0], names[1]]);
        assert!(out.status.success(), "{}", text(&out.stdout));
        assert!(
            !text(&out.stdout).contains("warning"),
            "{}",
            text(&out.stdout)
        );
        fs::remove_file(dir.0.join("paths.zip")).unwrap();
        assert_eq!(dir.names(), before);
    }
}

#[test]
fn moving_links_as_links_keeps_one_that_took_the_place_of_a_file() {
    let dir = Scratch::new("exchanged");
    let pipe = dir.0.join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    dir.write("log", b"first\n");
    dir.write("other", b"other\n");
    symlink("other", dir.0.join("link")).unwrap();
    let mut zip = dir.command(&["-my0", "-FI", "a.zip", "pipe", "log", "link"]);
    let zip = zip.stdout(Stdio::piped()).spawn().unwrap();
    // zip has looked at every name when it opens the pipe, and reads the
    // file after it.
    let writer = fs::File::options().write(true).open(&pipe).unwrap();
    fs::remove_file(dir.0.join("log")).unwrap();
    symlink("other", dir.0.join("log")).unwrap();
    drop(writer);
    let out = zip.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(18));
    let said = "zip warning: could not delete log: changed after it was read";
    assert!(text(&out.stdout).contains(said), "{}", text(&out.stdout));
    // A link that nobody changed is in the archive, and goes.
    assert_eq!(dir.names(), ["a.zip", "log", "other"]);
}

#[test]
fn moving_keeps_a_file_that_cannot_be_read() {
    let dir = Scratch::new("move");
    dir.write("a", b"first\n");
    dir.write("b", b"second\n");
    let b = dir.0.join("b");
    fs::set_permissions(&b, fs::Permissions::from_mode(0o0)).unwrap();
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

/// With -fd the checksum of a stored file is only behind its data.
#[test]
fn salvage_reads_the_descriptor_of_stored_data() {
    let dir = Scratch::new("descriptor");
    dir.write("a", b"first\n");
    assert!(dir.zip(&["-qX0", "-fd", "whole.zip", "a"]).status.success());
    let whole = dir.read("whole.zip");
    let directory = whole.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    dir.write("cut.zip", &whole[..directory]);
    let out = dir.answer(&["-FF", "cut.zip", "--out", "out.zip"], "y\n");
    assert!(out.status.success(), "{}", text(&out.stdout));
    let made = dir.read("out.zip");
    let at = made.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    assert_eq!(
        made[at + 16..at + 28],
        whole[directory + 16..directory + 28]
    );
    assert_ne!(made[at + 16..at + 20], [0; 4]);
}

#[test]
fn information_about_the_program() {
    let dir = Scratch::new("about");
    let shown = |option: &str| {
        let out = dir.zip(&[option]);
        assert!(out.status.success() && out.stderr.is_empty(), "{option}");
        text(&out.stdout)
    };
    assert!(shown("-so").contains(" TT  unzip-command       req   "));
    assert!(shown("-h2").contains("Patterns:\n"));
    for option in ["-h", "-H", "--help"] {
        assert_eq!(shown(option), include_str!("help.txt"));
    }
    let version = concat!("zip (Wonderland) ", env!("CARGO_PKG_VERSION"), "\n");
    assert_eq!(shown("--version"), version);
    let features = "Methods: store, deflate, and bzip2\nZIP64 and split archives: yes\n\
                    Encryption: traditional PKWARE only\nZIPOPT: [none]\nZIP: [none]\n";
    assert_eq!(shown("-v"), [version, features].concat());
    assert!(shown("-L").contains("MIT"));
    let out = dir.zip(&["-sc", "-X", "a.zip", "text"]);
    assert_eq!(out.status.code(), Some(9));
    assert!(text(&out.stdout).starts_with("command line:\n'zip'  '-sc'"));
}

/// Data for three volumes of 64k.
fn large() -> Vec<u8> {
    (0..150_000u32).map(|n| (n / 7) as u8).collect()
}

#[test]
fn an_archive_never_replaces_its_own_input() {
    let dir = Scratch::new("overlap");
    dir.write("backup.z01", b"first\n");
    dir.write("payload", &large());
    for remove in ["-m", "-q"] {
        let args = [
            "-0",
            remove,
            "-s",
            "64k",
            "backup.zip",
            "backup.z01",
            "payload",
        ];
        assert_eq!(dir.zip(&args).status.code(), Some(15));
        assert_eq!(dir.names(), ["backup.z01", "payload"]);
        assert_eq!(dir.read("backup.z01"), b"first\n");
    }
    // An input that is left out counts too.
    let args = ["-0", "-s", "64k", "backup.zip", "backup.z01", "payload"];
    let args = [&args[..], &["-x", "backup.z01"]].concat();
    assert_eq!(dir.zip(&args).status.code(), Some(15));
    assert_eq!(dir.read("backup.z01"), b"first\n");
    // Another spelling of the new archive's name hides that it is an input.
    dir.write("a", b"first\n");
    assert!(dir.zip(&["-q", "base.zip", "a"]).status.success());
    dir.write("out.zip", b"second\n");
    let args = ["-m", "base.zip", "out.zip", "-O", "./out.zip"];
    assert_eq!(dir.zip(&args).status.code(), Some(15));
    assert_eq!(dir.read("out.zip"), b"second\n");
    // The last volume would have the first one's name.
    fs::remove_file(dir.0.join("backup.z01")).unwrap();
    let args = ["-0", "-m", "-s", "64k", "backup.z01", "payload"];
    assert_eq!(dir.zip(&args).status.code(), Some(15));
    assert!(dir.exists("payload") && !dir.exists("backup.z01"));
    // So would this one where the file system takes both names for one.
    dir.write("probe.Z01", b"");
    let same = dir.exists("probe.z01");
    let args = ["-0", "-m", "-s", "64k", "backup.Z01", "payload"];
    let out = dir.zip(&args);
    assert_eq!(out.status.code(), Some(if same { 15 } else { 0 }));
    assert_eq!(dir.exists("payload"), same);
    assert_eq!(dir.exists("backup.Z01"), !same);
    assert_eq!(dir.exists("backup.z02"), !same);
}

#[test]
fn moving_never_deletes_the_new_archive() {
    let dir = Scratch::new("own");
    dir.write("original", b"first\n");
    assert!(dir.zip(&["-q", "base.zip", "original"]).status.success());
    let base = dir.read("base.zip");
    // With -y the link is a file of its own, and the archive takes its place.
    for args in [
        &["-my0", "current.zip", "./current.zip", "report"][..],
        &["-myr0", "current.zip", ".", "-i", "current.zip", "report"],
    ] {
        dir.write("report", b"second\n");
        symlink("base.zip", dir.0.join("current.zip")).unwrap();
        let out = dir.zip(args);
        assert!(out.status.success(), "{}", text(&out.stdout));
        assert_eq!(dir.names(), ["base.zip", "current.zip", "original"]);
        assert_eq!(dir.read("base.zip"), base);
        let made = dir.read("current.zip");
        assert!(made.windows(7).any(|w| w == b"second\n"));
        fs::remove_file(dir.0.join("current.zip")).unwrap();
    }
}

#[test]
fn an_archive_is_never_its_own_temporary_file() {
    let dir = Scratch::new("reserved");
    dir.write("report", b"first\n");
    // The shell's process becomes zip's, so $$ is the number in the name.
    for name in [".zip-", ".ZIP-"] {
        for split in ["0", "64k"] {
            let script = format!("exec \"$0\" -m -s {split} {name}$$ report");
            let out = Command::new("/bin/sh")
                .args(["-c", &script, env!("CARGO_BIN_EXE_zip")])
                .current_dir(&dir.0)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(15), "{name} {split}");
            assert_eq!(dir.names(), ["report"]);
        }
    }
}

#[test]
fn a_volume_that_cannot_be_placed_leaves_the_others_alone() {
    let dir = Scratch::new("blocked");
    dir.write("big", &large());
    dir.write("archive.z01", b"earlier\n");
    fs::create_dir(dir.0.join("archive.z02")).unwrap();
    let args = ["-0", "-m", "-s", "64k", "archive.zip", "big"];
    assert_eq!(dir.zip(&args).status.code(), Some(15));
    assert_eq!(dir.read("archive.z01"), b"earlier\n");
    assert_eq!(dir.names(), ["archive.z01", "archive.z02", "big"]);

    fs::remove_dir(dir.0.join("archive.z02")).unwrap();
    assert!(dir.zip(&args).status.success());
    assert_eq!(dir.names(), ["archive.z01", "archive.z02", "archive.zip"]);
    assert_eq!(dir.read("archive.z01").len(), 65536);
}

#[test]
fn a_new_archive_never_replaces_the_one_it_reads() {
    let dir = Scratch::new("alias");
    dir.write("a", b"first\n");
    dir.write("b", &large());
    assert!(dir.zip(&["-q0", "base.zip", "a", "b"]).status.success());
    let base = dir.read("base.zip");
    symlink("base.zip", dir.0.join("link.zip")).unwrap();
    for out in ["./base.zip", "link.zip"] {
        let args = ["-U", "base.zip", "a", "-O", out];
        assert_eq!(dir.zip(&args).status.code(), Some(16), "{out}");
        assert_eq!(dir.read("base.zip"), base);
    }
    let args = ["-q0", "-s", "64k", "split.zip", "a", "b"];
    assert!(dir.zip(&args).status.success());
    let first = dir.read("split.z01");
    for args in [
        ["-s", "0", "split.zip", "-O", "split.z01"],
        ["-s", "64k", "split.zip", "-O", "split.other"],
    ] {
        assert_eq!(dir.zip(&args).status.code(), Some(15));
        assert_eq!(dir.read("split.z01"), first);
    }
    // A link can hold the place of a volume.
    fs::rename(dir.0.join("split.z01"), dir.0.join("first")).unwrap();
    symlink("first", dir.0.join("split.z01")).unwrap();
    let args = ["-s", "0", "split.zip", "-O", "split.z01"];
    assert_eq!(dir.zip(&args).status.code(), Some(15));
    let args = ["-s", "0", "split.zip", "-O", "joined.zip"];
    assert!(dir.zip(&args).status.success());
}

#[test]
fn a_test_command_reads_every_new_volume() {
    let dir = Scratch::new("tester");
    dir.write("big", &large());
    let zip = env!("CARGO_BIN_EXE_zip");
    let join = format!("'{zip}' -q -s 0 {{}} -O joined.zip");
    let args = [
        "-X0", "-m", "-T", "-TT", &join, "-s", "64k", "new.zip", "big",
    ];
    let out = dir.zip(&args);
    assert!(out.status.success(), "{}", text(&out.stdout));
    assert_eq!(dir.names(), ["joined.zip", "new.z01", "new.z02", "new.zip"]);
    assert!(dir
        .read("joined.zip")
        .windows(1000)
        .any(|w| w == &large()[..1000]));
}

#[test]
#[cfg(target_os = "linux")]
fn an_archive_that_cannot_be_written_ends_with_status_14() {
    let dir = Scratch::new("full");
    dir.write("a", b"text\n");
    let reason = |cause: &str| {
        format!("zip I/O error: {cause}\nzip error: Output file write failure (write error on zip file)\n")
    };
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = dir
        .command(&["-q", "-", "a"])
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(14));
    assert_eq!(text(&out.stderr), reason("No space left on device"));
    // The line of an entry ends before the reason, once.
    let full = fs::File::options().write(true).open("/dev/full").unwrap();
    let out = dir.command(&["-", "a"]).stdout(full).output().unwrap();
    let said = format!("  adding: a (stored 0%)\n{}", reason("No space left on device"));
    assert_eq!(text(&out.stderr), said);
    // Without standard output, there is no archive either.
    let mut shell = Command::new("/bin/sh");
    let program = env!("CARGO_BIN_EXE_zip");
    let out = shell
        .args(["-c", "exec \"$0\" -q - a >&-", program])
        .current_dir(&dir.0)
        .output();
    let out = out.unwrap();
    assert_eq!(out.status.code(), Some(14));
    assert_eq!(text(&out.stderr), reason("Bad file descriptor"));
}

/// A folder with a file, and one below it that only the superuser can list.
/// None if this test runs as the superuser.
fn blocked(name: &str) -> Option<Scratch> {
    let dir = Scratch::new(name);
    fs::create_dir_all(dir.0.join("p/shut")).unwrap();
    dir.write("p/shut/kept", b"kept\n");
    dir.write("p/z", b"last\n");
    assert!(dir.zip(&["-qr0", "old.zip", "p"]).status.success());
    mode(&dir, "p/shut", 0);
    if fs::read_dir(dir.0.join("p/shut")).is_ok() {
        mode(&dir, "p/shut", 0o755);
        return None;
    }
    Some(dir)
}

fn mode(dir: &Scratch, name: &str, mode: u32) {
    fs::set_permissions(dir.0.join(name), fs::Permissions::from_mode(mode)).unwrap();
}

fn holds(archive: &[u8], data: &[u8]) -> bool {
    archive.windows(data.len()).any(|w| w == data)
}

#[test]
fn a_folder_that_cannot_be_read_is_named_and_the_rest_stored() {
    let Some(dir) = blocked("shut") else { return };
    for quiet in ["-r0", "-qr0"] {
        let _ = fs::remove_file(dir.0.join("new.zip"));
        let out = dir.zip(&[quiet, "new.zip", "p"]);
        assert_eq!(out.status.code(), Some(18), "{quiet}");
        let said = "zip warning: p/shut: Permission denied\n";
        assert_eq!(text(&out.stderr), said, "{quiet}");
        assert!(holds(&dir.read("new.zip"), b"last\n"));
    }
    // Nothing is lost when a pattern leaves out what the folder holds.
    let out = dir.zip(&["-r0", "third.zip", "p", "-x", "p/shut/*"]);
    assert_eq!((out.status.code(), &out.stderr[..]), (Some(0), &b""[..]));
    assert_eq!(
        dir.zip(&["-r0", "-MM", "fourth.zip", "p"]).status.code(),
        Some(18)
    );
    assert!(!dir.exists("fourth.zip"));
    mode(&dir, "p/shut", 0o755);
}

#[test]
fn synchronizing_keeps_the_entries_of_a_folder_that_cannot_be_read() {
    let Some(dir) = blocked("sync") else { return };
    dir.write("p/new", b"new\n");
    fs::remove_file(dir.0.join("p/z")).unwrap();
    let out = dir.zip(&["-FSr0", "old.zip", "p"]);
    mode(&dir, "p/shut", 0o755);
    assert_eq!(out.status.code(), Some(18));
    let archive = dir.read("old.zip");
    assert!(holds(&archive, b"kept\n") && holds(&archive, b"new\n"));
    assert!(!holds(&archive, b"last\n"));
}

#[test]
fn synchronizing_keeps_the_entries_of_names_that_cannot_be_reached() {
    let Some(dir) = blocked("reach") else { return };
    let old = dir.read("old.zip");
    dir.write("new", b"new\n");
    for names in [
        &["p/shut/kept"][..],
        &["p/shut/*"],
        &["-r", "p/shut/"],
        &["-r", "p/shut//"],
        &["-r", "p/shut/."],
    ] {
        dir.write("old.zip", &old);
        let out = dir.zip(&[&["-FS0", "old.zip", "new"], names].concat());
        assert_eq!(out.status.code(), Some(18), "{names:?}");
        assert!(text(&out.stderr).contains("p/shut"), "{names:?}");
        let archive = dir.read("old.zip");
        assert!(
            holds(&archive, b"kept\n") && holds(&archive, b"new\n"),
            "{names:?}"
        );
        assert!(!holds(&archive, b"last\n"), "{names:?}");
    }
    dir.write("old.zip", &old);
    let out = dir.zip(&["-FS0", "-MM", "old.zip", "new", "p/shut/kept"]);
    mode(&dir, "p/shut", 0o755);
    assert_eq!(out.status.code(), Some(18));
    assert_eq!(dir.read("old.zip"), old);
}

/// Two entries can have one name. The second is no old copy while the file can't be read.
#[test]
fn synchronizing_keeps_both_entries_of_a_linked_file_that_cannot_be_read() {
    let Some(dir) = blocked("twice") else { return };
    mode(&dir, "p/shut", 0o755);
    dir.write("xa", b"first\n");
    dir.write("xb", b"second\n");
    assert!(dir.zip(&["-q0", "two.zip", "xa", "xb"]).status.success());
    let mut two = dir.read("two.zip");
    for i in 1..two.len() {
        if two[i - 1..=i] == *b"xb" {
            two[i] = b'a';
        }
    }
    fs::remove_file(dir.0.join("xa")).unwrap();
    std::os::unix::fs::symlink("xb", dir.0.join("xa")).unwrap();
    mode(&dir, "xb", 0);
    dir.write("two.zip", &two);
    dir.zip(&["-FS", "two.zip", "xa"]);
    assert_eq!(dir.read("two.zip"), two);
}

#[test]
fn what_a_quiet_archive_lacks_is_named_on_standard_error() {
    let dir = Scratch::new("lacks");
    dir.write("a", b"text\n");
    let _socket = std::os::unix::net::UnixListener::bind(dir.0.join("s")).unwrap();
    let out = dir.zip(&["-q", "a.zip", "a", "s", "absent"]);
    assert_eq!(out.status.code(), Some(18));
    let said = text(&out.stderr);
    assert_eq!(said.lines().count(), 2, "{said}");
    assert!(
        said.contains("zip warning: name not matched: absent\n"),
        "{said}"
    );
    assert!(said.contains("zip warning: s: "), "{said}");
    assert!(holds(&dir.read("a.zip"), b"text\n"));
    // With -MM there is no archive that lacks something.
    let out = dir.zip(&["-MM", "b.zip", "a", "s"]);
    assert_eq!(out.status.code(), Some(18));
    assert_eq!(dir.names(), ["a", "a.zip", "s"]);
}

#[test]
#[cfg(target_os = "linux")]
fn lost_messages_do_not_cost_the_archive() {
    let dir = Scratch::new("messages");
    dir.write("a", b"text\n");
    let full = fs::OpenOptions::new().write(true).open("/dev/full");
    let mut cmd = dir.command(&["a.zip", "a"]);
    let out = cmd.stdout(full.unwrap()).output().unwrap();
    assert!(out.status.success());
    let said = text(&out.stderr);
    assert!(said.contains("No space left on device"), "{said}");
    assert!(holds(&dir.read("a.zip"), b"text\n"));
}

/// A ./ or a second slash does not decide whether an entry stands for a file.
#[test]
fn synchronizing_compares_names_in_one_form() {
    let Some(dir) = blocked("form") else { return };
    // Entries with the names ./p/shut/kept, ./p/z, .//new, and the like.
    mode(&dir, "p/shut", 0o755);
    fs::create_dir(dir.0.join("q")).unwrap();
    fs::rename(dir.0.join("p"), dir.0.join("q/p")).unwrap();
    for name in ["q_new", "q/lost"] {
        dir.write(name, name.as_bytes());
    }
    assert!(dir.zip(&["-0r", "form.zip", "q", "q_new"]).status.success());
    let mut form = dir.read("form.zip");
    for i in 0..form.len() - 5 {
        match &form[i..i + 5] {
            b"q_new" => form[i..i + 5].copy_from_slice(b"//new"),
            [b'q', b'/', b'p' | b'l', ..] => form[i] = b'.',
            _ => {}
        }
    }
    fs::rename(dir.0.join("q/p"), dir.0.join("p")).unwrap();
    dir.write("p/z", b"longer\n");
    dir.write("new", b"q_new and more\n");
    mode(&dir, "p/shut", 0);
    for names in [
        &["new", "p/z", "p/shut/kept"][..],
        &["new", "p/z", "./p/shut/kept"],
        &["new", ".//p//z", "p/./shut//kept"],
        &["-r", "new", "p"],
        &["-r", "new", "./p/"],
    ] {
        dir.write("form.zip", &form);
        let out = dir.zip(&[&["-FS0", "form.zip"], names].concat());
        assert_eq!(out.status.code(), Some(18), "{names:?}");
        let said = text(&out.stdout);
        for name in said.lines().filter_map(|l| l.split_once("deleting: ")) {
            // A folder that is not among the names goes too.
            let folder = names[0] != "-r" && name.1.ends_with('/');
            assert!(folder || ["q/", "./lost"].contains(&name.1), "{said}");
        }
        let archive = dir.read("form.zip");
        for data in [&b"kept\n"[..], b"longer\n", b"q_new and more\n"] {
            assert!(holds(&archive, data), "{names:?}: {said}");
        }
        assert!(!holds(&archive, b"last\n") && !holds(&archive, b"q/lost"));
    }
    mode(&dir, "p/shut", 0o755);
}

/// Without a directory, the local header alone says how strong the encryption is, and which
/// name in Unicode the entry has. The reference writes other bytes in their place.
#[test]
fn a_new_directory_keeps_what_a_reader_needs() {
    let scratch = Scratch::new("salvage-fields");
    let needed = b"\x01\x99\x07\x00\x02\x00AE\x03\x08\x00up\x06\x00\x01\x00\x00\x00\x00s";
    let times = b"UT\x05\x00\x01\x00\x00\x00\x00";
    let mut entry = b"PK\x03\x04\x33\x00\x01\x00\x63\x00\x00\x00\x21\x28\x00\x00\x00\x00".to_vec();
    entry.extend(b"\x20\x00\x00\x00\x04\x00\x00\x00\x01\x00");
    entry.extend(((times.len() + needed.len()) as u16).to_le_bytes());
    entry.extend([&b"s"[..], times, needed, &[7; 32]].concat());
    scratch.write("cut.zip", &entry);
    let out = scratch.answer(&["-FF", "cut.zip", "--out", "o.zip"], "y\n");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let made = scratch.read("o.zip");
    assert!(made.starts_with(&entry));
    let central = &made[entry.len()..];
    assert!(central.starts_with(b"PK\x01\x02"));
    assert_eq!(central[30..32], [needed.len() as u8, 0]);
    assert_eq!(central[47..47 + needed.len()], needed[..]);
}

#[test]
fn a_reader_that_leaves_loses_no_files() {
    let dir = Scratch::new("reader");
    dir.write("f", b"kept");
    for (args, status) in [(&["-qm", "-", "f"][..], 14), (&["--bogus"], 16)] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        // The test process ignores SIGPIPE, and zip gets that from it.
        let mut cmd = dir.command(args);
        let out = bu_sys::preserve_sigpipe(&mut cmd)
            .stdout(writer)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(status), "{args:?}: {out:?}");
    }
    assert_eq!(dir.read("f"), b"kept");
}

/// The reference takes the file of the same name in the working directory, and deletes it.
#[test]
fn a_name_from_the_root_is_no_name_from_here() {
    let dir = Scratch::new("root");
    let whole = dir.0.join("d/f");
    let whole = whole.to_str().unwrap();
    let near = dir.0.join(&whole[1..]);
    for folder in [&dir.0.join("d"), near.parent().unwrap()] {
        fs::create_dir_all(folder).unwrap();
    }
    dir.write("d/f", b"first");
    assert!(dir.zip(&["-q0", "a.zip", whole]).status.success());
    fs::write(&near, b"other").unwrap();
    let pattern = whole.replace("d/f", "d/?");
    // Freshen looks at the file itself, which is as it was.
    dir.zip(&["-f", "a.zip", &pattern]);
    assert!(holds(&dir.read("a.zip"), b"first"));
    fs::remove_file(whole).unwrap();
    for name in [whole, &pattern] {
        let out = dir.zip(&["-m0", "a.zip", name]);
        assert_eq!(out.status.code(), Some(12), "{out:?}");
        assert!(holds(&dir.read("a.zip"), b"first"));
        assert_eq!(fs::read(&near).unwrap(), b"other");
    }
    dir.write("d/f", b"later");
    assert!(dir.zip(&["-m0", "a.zip", &pattern]).status.success());
    assert!(holds(&dir.read("a.zip"), b"later") && !dir.exists("d/f"));
    assert_eq!(fs::read(&near).unwrap(), b"other");
}

/// The reference deletes the entry, which can be the last copy.
#[test]
fn synchronizing_with_must_match_needs_each_file() {
    let dir = Scratch::new("sync-match");
    fs::create_dir(dir.0.join("d")).unwrap();
    dir.write("d/a", b"first");
    dir.write("d/b", b"second");
    assert!(dir.zip(&["-r0", "a.zip", "d"]).status.success());
    let old = dir.read("a.zip");
    fs::remove_file(dir.0.join("d/a")).unwrap();
    for dangles in [false, true] {
        if dangles {
            symlink("absent", dir.0.join("d/a")).unwrap();
            let out = dir.zip(&["-FS", "-MM", "-r", "a.zip", "d"]);
            assert_eq!(out.status.code(), Some(18), "{out:?}");
        }
        // Another file that matches the pattern does not make up for it.
        for names in [&["d/b", "d/a"][..], &["d/?"], &["d*"]] {
            let out = dir.zip(&[&["-FS", "-MM", "a.zip"], names].concat());
            assert_eq!(out.status.code(), Some(18), "{out:?}");
            assert_eq!(dir.read("a.zip"), old);
        }
    }
    assert!(dir.zip(&["-FS0", "-r", "a.zip", "d"]).status.success());
    assert!(!holds(&dir.read("a.zip"), b"first"));
}

/// The reference says that the archive is current, and keeps the old target.
#[test]
fn a_link_that_changed_within_a_second() {
    use std::os::unix::fs::MetadataExt;
    let dir = Scratch::new("quick-link");
    let link = dir.0.join("l");
    // Links have no times that can be set here, so both are made in one second.
    let (mut before, mut after) = (0, 1);
    while before != after {
        let _ = (fs::remove_file(&link), fs::remove_file(dir.0.join("a.zip")));
        symlink("release1", &link).unwrap();
        before = fs::symlink_metadata(&link).unwrap().mtime();
        assert!(dir.zip(&["-qy0", "a.zip", "l"]).status.success());
        let out = dir.zip(&["-FS", "-y0", "a.zip", "l"]);
        assert_eq!(out.stdout, b"Archive is current\n");
        fs::remove_file(&link).unwrap();
        symlink("release2", &link).unwrap();
        after = fs::symlink_metadata(&link).unwrap().mtime();
    }
    assert!(dir.zip(&["-FS", "-y0", "a.zip", "l"]).status.success());
    assert!(holds(&dir.read("a.zip"), b"release2"));
}
