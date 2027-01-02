//! What cmp reads, and from where. The expected results are those of GNU cmp
//! 3.10 in the Debian 13 capture image, run with the same input.
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::Duration,
};

fn cmp() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cmp"));
    command.env_clear().env("LC_ALL", "C");
    command
}
fn fixture(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cmp-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (name, data) in [
        ("one", "A"),
        ("two", "AB"),
        ("eight", "ABCDEFGH"),
        ("copy", "ABCDEFGH"),
        ("third", "ABxDEFGH"),
    ] {
        fs::write(dir.join(name), data).unwrap();
    }
    dir
}
fn check(out: &Output, status: i32, stdout: &str, case: &str) {
    assert_eq!(out.status.code(), Some(status), "{case}: {out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), stdout, "{case}");
}

#[test]
fn a_limit_leaves_the_rest_of_standard_input() {
    let dir = fixture("limit");
    let differ = "- third differ: char 3, line 1\n";
    for (args, status, stdout, rest) in [
        (&["-n1", "-", "one"][..], 0, "", "BCDEFGH"),
        (&["-n1", "one"], 0, "", "BCDEFGH"),
        (&["-n0", "-", "one"], 0, "", "ABCDEFGH"),
        (&["-n2", "-i1", "-", "eight"], 0, "", "DEFGH"),
        (&["-n4", "-", "third"], 1, differ, "EFGH"),
        (&["-s", "-n4", "-", "third"], 1, "", "EFGH"),
        // Without a limit, cmp reads ahead whatever stdbuf asks for.
        (&["-", "third"], 1, differ, ""),
    ] {
        for buffer in [None, Some("0"), Some("1")] {
            let case = format!("{args:?} with a buffer of {buffer:?}");
            let (mut left, mut right) = std::io::pipe().unwrap();
            right.write_all(b"ABCDEFGH").unwrap();
            drop(right);
            let mut command = cmp();
            command.args(args).current_dir(&dir);
            command.envs(buffer.map(|size| ("_STDBUF_I", size)));
            let out = command.stdin(left.try_clone().unwrap()).output().unwrap();
            check(&out, status, stdout, &case);
            let mut kept = String::new();
            left.read_to_string(&mut kept).unwrap();
            assert_eq!(kept, rest, "{case}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_on_standard_input_counts_from_where_it_is() {
    let dir = fixture("offset");
    let differ = "- eight differ: char 1, line 1\n";
    for (start, args, status, stdout, end) in [
        // The same place in the same file, which cmp does not read.
        (0, &["-", "eight"][..], 0, "", 0),
        (0, &["-i1", "-", "eight"], 0, "", 1),
        (2, &["-i0:2", "-", "eight"], 0, "", 2),
        // The same file from another place.
        (2, &["-", "eight"], 1, differ, 8),
        (2, &["-i0:2", "-", "copy"], 0, "", 8),
        (0, &["-n2", "-i1", "-", "copy"], 0, "", 3),
        // The sizes settle it.
        (0, &["-s", "-", "two"], 1, "", 0),
        (2, &["-s", "-", "copy"], 1, "", 2),
    ] {
        let case = format!("{args:?} from {start}");
        let mut file = File::open(dir.join("eight")).unwrap();
        file.seek(std::io::SeekFrom::Start(start)).unwrap();
        let mut command = cmp();
        command.args(args).current_dir(&dir);
        let out = command.stdin(file.try_clone().unwrap()).output().unwrap();
        check(&out, status, stdout, &case);
        assert_eq!(file.stream_position().unwrap(), end, "{case}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A name can stand for another file once cmp has opened it. Opening a FIFO
/// waits for a writer, which leaves time to put the other file in its place.
#[test]
fn a_name_that_changes_hands_does_not_make_two_files_one() {
    let dir = fixture("replaced");
    let path = |name: &str| dir.join(name);
    // cmp that starts too late finds the new file, and calls it equal.
    let equal = [200, 1000, 5000, 20000].into_iter().all(|wait| {
        let made = Command::new("mkfifo").arg(path("fifo")).status().unwrap();
        assert!(made.success());
        fs::hard_link(path("fifo"), path("other")).unwrap();
        fs::hard_link(path("eight"), path("new")).unwrap();
        let mut command = cmp();
        command.args(["fifo", "eight"]).current_dir(&dir);
        let child = command.stdout(Stdio::piped()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(wait));
        fs::rename(path("new"), path("fifo")).unwrap();
        let mut writer = File::options()
            .read(true)
            .write(true)
            .open(path("other"))
            .unwrap();
        writer.write_all(b"ABCDEFGx").unwrap();
        let out = child.wait_with_output().unwrap();
        drop(writer);
        fs::remove_file(path("fifo")).unwrap();
        fs::remove_file(path("other")).unwrap();
        out.status.success()
    });
    assert!(!equal, "cmp took two files for one");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_file_is_reported_before_a_closed_input() {
    for (args, stderr) in [
        ("- /dev/null", "cmp: -: Bad file descriptor\n"),
        (
            "- missing/file",
            "cmp: missing/file: No such file or directory\n",
        ),
        (
            "missing/file -",
            "cmp: missing/file: No such file or directory\n",
        ),
        ("-s - missing/file", ""),
    ] {
        let out = Command::new("sh")
            .args(["-c", &format!("exec \"$0\" {args} <&-")])
            .arg(env!("CARGO_BIN_EXE_cmp"))
            .output()
            .unwrap();
        check(&out, 2, "", args);
        assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{args}");
    }
}

/// A FIFO without a writer waits in open.
#[test]
fn a_missing_file_leaves_the_next_one_unopened() {
    let dir = fixture("fifo");
    let made = Command::new("mkfifo").arg(dir.join("fifo")).status();
    assert!(made.unwrap().success());
    let mut child = cmp()
        .args(["missing", "fifo"])
        .current_dir(&dir)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut left = 100;
    while child.try_wait().unwrap().is_none() && left > 0 {
        std::thread::sleep(Duration::from_millis(100));
        left -= 1;
    }
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    check(&out, 2, "", "a missing file before a FIFO");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "cmp: missing: No such file or directory\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// Standard input named twice is one stream, which only equal starts in it make
/// equal to itself.
#[test]
fn standard_input_twice_from_two_places_is_not_equal() {
    let dir = fixture("twice");
    for (args, status, stderr) in [
        (&["-i1", "-", "-"][..], 0, ""),
        (
            &["-i1:2", "-", "-"],
            2,
            "cmp: EOF on - which is empty\ncmp: -: Bad file descriptor\n",
        ),
        (&["-s", "-i1:2", "-", "-"], 1, ""),
    ] {
        let mut command = cmp();
        command.args(args);
        let file = File::open(dir.join("eight")).unwrap();
        let out = command.stdin(file).output().unwrap();
        check(&out, status, "", &format!("{args:?}"));
        assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{args:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The second operand could be a terminal that waits for someone to type.
#[test]
fn a_first_operand_that_fails_leaves_the_second_unread() {
    let (mut left, mut right) = std::io::pipe().unwrap();
    right.write_all(b"kept").unwrap();
    drop(right);
    let out = Command::new("sh")
        .args(["-c", "exec \"$0\" - /dev/fd/3 3<&0 0>/dev/null"])
        .arg(env!("CARGO_BIN_EXE_cmp"))
        .stdin(left.try_clone().unwrap())
        .output()
        .unwrap();
    check(&out, 2, "", "an unreadable first operand");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "cmp: -: Bad file descriptor\n"
    );
    let mut kept = String::new();
    left.read_to_string(&mut kept).unwrap();
    assert_eq!(kept, "kept");
}

/// On Linux a skip leaves the place in such a device where it was, so that both
/// operands are the same bytes of the same file.
#[cfg(target_os = "linux")]
#[test]
fn an_endless_device_is_equal_to_itself() {
    let out = Command::new(env!("CARGO_BIN_EXE_cmp"))
        .args(["-i", "1:2", "/dev/zero", "/dev/zero"])
        .output()
        .unwrap();
    check(&out, 0, "", "/dev/zero from two places");
}

#[test]
fn a_list_that_nobody_sees_ends_at_the_first_difference() {
    let dir = fixture("unseen");
    let path = |name: &str| dir.join(name);
    fs::write(path("a"), b"one\ntwo\n").unwrap();
    fs::write(path("b"), b"ons\ntwo\nmore\n").unwrap();
    fs::write(path("c"), b"one\n").unwrap();
    for (args, status, stderr) in [
        ("-l a b", 1, ""),
        ("-l a c", 1, "cmp: EOF on c after byte 4\n"),
        ("a c", 1, "cmp: EOF on c after byte 4\n"),
        ("-lb a a", 0, ""),
    ] {
        let out = cmp()
            .args(args.split(' '))
            .current_dir(&dir)
            .stdout(Stdio::null())
            .output()
            .unwrap();
        check(&out, status, "", args);
        assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{args}");
    }
    fs::remove_dir_all(&dir).unwrap();
}
