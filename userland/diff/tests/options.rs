use std::{fs, process::Command};

#[test]
fn numeric_context() {
    let root = std::env::temp_dir().join(format!("diff-context-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), "1\n2\n3\n4\n5\n6\n").unwrap();
    fs::write(root.join("b"), "1\n2\n3\n4\n5\n7\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_diff"))
            .current_dir(&root)
            .args(args)
            .args(["--label", "-1", "--label", "b", "a", "b"])
            .output()
            .unwrap()
            .stdout
    };
    assert_eq!(run(&["-10"]), b"6c6\n< 6\n---\n> 7\n");
    for flags in [&["-10", "-u"][..], &["-u", "-10"], &["-5u"]] {
        assert!(run(flags).starts_with(b"--- -1\n+++ b\n@@ -1,6 +1,6 @@"));
    }
    assert_eq!(run(&["-U1", "-u"]), run(&["-U3"]));
    assert_eq!(run(&["-ru2"]), run(&["-U2"]));
    assert_eq!(run(&["-u2p"]), run(&["-U2", "-p"]));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn changed_format() {
    let root = std::env::temp_dir().join(format!("diff-group-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), "1\n2\n3\n").unwrap();
    fs::write(root.join("b"), "2\n3\n4\n").unwrap();
    let r = Command::new(env!("CARGO_BIN_EXE_diff"))
        .current_dir(&root)
        .args([
            "--changed-group-format=%<",
            "--unchanged-group-format=",
            "a",
            "b",
        ])
        .output()
        .unwrap();
    assert_eq!(r.stdout, b"1\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_directory() {
    let root = std::env::temp_dir().join(format!("diff-dir-{}", std::process::id()));
    fs::create_dir_all(root.join("d")).unwrap();
    fs::write(root.join("d/f"), "1\n").unwrap();
    let run = |a: &str, b: &str| {
        Command::new(env!("CARGO_BIN_EXE_diff"))
            .current_dir(&root)
            .args(["-rN", a, b])
            .output()
            .unwrap()
    };
    let r = run("d", "absent");
    assert_eq!(r.status.code(), Some(1));
    assert!(r.stdout.ends_with(b"1d0\n< 1\n"));
    let missing = run("x", "y");
    assert_eq!(missing.status.code(), Some(2));
    assert_eq!(missing.stderr.split(|&b| b == b'\n').count(), 3);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn recursive_file_headers() {
    let root = std::env::temp_dir().join(format!("diff-headers-{}", std::process::id()));
    for side in ["l", "r"] {
        fs::create_dir_all(root.join(side)).unwrap();
        fs::write(root.join(side).join("a b\nc"), side).unwrap();
    }
    for (flag, left, right) in [("-ru", "---", "+++"), ("-rc", "***", "---")] {
        let output = Command::new(env!("CARGO_BIN_EXE_diff"))
            .current_dir(&root)
            .args([flag, "l", "r"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let mut lines = output.stdout.split(|&b| b == b'\n').skip(1);
        for (prefix, side) in [(left, "l"), (right, "r")] {
            let header = format!("{prefix} \"{side}/a b\\nc\"\t");
            assert!(lines.next().unwrap().starts_with(header.as_bytes()));
        }
    }
    fs::remove_dir_all(root).unwrap();
}

/// A link to a FIFO that one side has is reported, and not opened, which would wait
/// for a writer.
#[cfg(unix)]
#[test]
fn fifos_are_not_opened() {
    let root = std::env::temp_dir().join(format!("diff-fifo-{}", std::process::id()));
    for side in ["l", "r", "both"] {
        fs::create_dir_all(root.join(side)).unwrap();
    }
    assert!(Command::new("mkfifo")
        .arg(root.join("fifo"))
        .status()
        .unwrap()
        .success());
    for link in ["l/pipe", "both/pipe"] {
        std::os::unix::fs::symlink("../fifo", root.join(link)).unwrap();
    }
    for (other, status, expected) in [("r", 1, "Only in l: pipe\n"), ("both", 0, "")] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_diff"))
            .current_dir(&root)
            .args(["-rN", "l", other])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed().as_secs() > 20 {
                child.kill().unwrap();
                panic!("diff waits for the FIFO");
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(status));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
    fs::remove_dir_all(root).unwrap();
}

/// A link beside standard input is not followed. The words are the original's.
#[test]
fn link_and_standard_input() {
    let root = std::env::temp_dir().join(format!("diff-link-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), "1\n").unwrap();
    std::os::unix::fs::symlink("a", root.join("l")).unwrap();
    let run = |args: &[&str], input: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_diff"))
            .current_dir(&root)
            .args(args)
            .stdin(fs::File::open(root.join(input)).unwrap())
            .output()
            .unwrap();
        String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
    };
    assert_eq!(
        run(&["--no-dereference", "l", "-"], "a"),
        "File l is a symbolic link while file - is a regular file\n"
    );
    assert_eq!(run(&["l", "-"], "a"), "");
    assert_eq!(
        run(&["-", "a"], "."),
        "diff: -/a: No such file or directory\n"
    );
    fs::remove_dir_all(root).unwrap();
}

/// Standard input is equal to a file because it is that file only when it is open
/// and nothing of it has been read.
#[test]
fn standard_input_is_read_when_it_differs() {
    let root = std::env::temp_dir().join(format!("diff-input-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("f"), "1\n2\n").unwrap();
    let run = |script: &str| {
        let output = Command::new("sh")
            .args(["-c", script, env!("CARGO_BIN_EXE_diff")])
            .current_dir(&root)
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };
    let part = "{ read line; \"$0\" - f; } < f";
    assert_eq!(run(part), (Some(1), "0a1\n> 1\n".into()));
    // A label does not hide which operand is standard input.
    let labeled = "{ read line; \"$0\" -L remaining -L complete - f; } < f";
    assert_eq!(run(labeled), (Some(1), "0a1\n> 1\n".into()));
    assert_eq!(run("\"$0\" - f < f"), (Some(0), String::new()));
    assert_eq!(run("\"$0\" - /dev/null <&-"), (Some(2), String::new()));
    fs::remove_dir_all(root).unwrap();
}
