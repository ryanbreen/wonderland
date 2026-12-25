use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

fn command() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bzip2"));
    cmd.env_remove("BZIP2").env_remove("BZIP");
    cmd
}

#[test]
fn version_and_license_identify_this_implementation() {
    for arg in ["-V", "--version", "-L", "--license"] {
        let out = command().arg(arg).output().unwrap();
        assert!(out.status.success() && out.stdout.is_empty());
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(text.contains("(Wonderland)") && text.contains(env!("CARGO_PKG_VERSION")));
        assert!(text.contains("SPDX-License-Identifier: MIT OR Apache-2.0\n"));
    }
}

#[test]
fn force_replays_the_probe_on_a_pipe() {
    // bzip2 manual §2.4 requires unmodified bytes for a bad signature.
    let mut child = command()
        .arg("-fdc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let data = b"BZh0\xff\0end";
    child.stdin.take().unwrap().write_all(data).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, data);
}

#[test]
fn force_breaks_links_only_after_success() {
    let dir = std::env::temp_dir().join(format!("bzip2-links-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = || {
        command()
            .current_dir(&dir)
            .args(["-fd", "x.bz2"])
            .output()
            .unwrap()
    };
    let input = dir.join("x.bz2");
    let other = dir.join("other");
    let output = dir.join("x");
    fs::write(&input, b"BZh9").unwrap();
    fs::hard_link(&input, &other).unwrap();
    fs::write(&output, b"keep").unwrap();
    let failed = run();
    let retained = fs::read(&output).unwrap();
    fs::write(&input, b"plain").unwrap();
    let success = run();
    let result = (
        input.exists(),
        fs::read(&other).unwrap(),
        fs::read(&output).unwrap(),
    );
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(failed.status.code(), Some(2));
    assert_eq!(retained, b"keep");
    assert!(success.status.success());
    assert_eq!(result, (false, b"plain".to_vec(), b"plain".to_vec()));
}

#[test]
fn the_output_has_no_set_id_bits() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("bzip2-modes-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("s"), b"data").unwrap();
    fs::set_permissions(dir.join("s"), fs::Permissions::from_mode(0o6755)).unwrap();
    let status = command().current_dir(&dir).arg("s").status().unwrap();
    let mode = fs::metadata(dir.join("s.bz2"))
        .unwrap()
        .permissions()
        .mode();
    fs::remove_dir_all(&dir).unwrap();
    assert!(status.success());
    assert_eq!(mode & 0o7777, 0o755);
}

#[test]
fn verbose_encoder_counts_the_bytes_it_wrote() {
    let mut child = command()
        .arg("-vvc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"abc\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(text.contains("block 1: crc = 0xad6755d6"));
    assert!(text.ends_with(&format!("4 in, {} out.\n", out.stdout.len())));
}

// The messages are those of bzip2 1.0.8, which was stopped in the same way.
#[test]
fn a_signal_stops_a_conversion_with_a_message() {
    use std::os::unix::fs::FileExt;
    let dir = std::env::temp_dir().join(format!("bzip2-signal-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    // A sparse file that takes longer to compress than the test.
    let input = fs::File::create(dir.join("in")).unwrap();
    input.write_all_at(b"end", 1 << 36).unwrap();
    fs::write(dir.join("in.bz2"), "old").unwrap();
    let mut child = command()
        .args(["-vf", "in", "other"])
        .current_dir(&dir)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The name of the input comes just before the signals are of interest.
    let mut err = child.stderr.take().unwrap();
    let mut head = [0; 4];
    std::io::Read::read_exact(&mut err, &mut head).unwrap();
    let id = child.id() as i32;
    bu_sys::signal::kill(id, bu_sys::signal::SIGTERM).unwrap();
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut err, &mut rest).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert_eq!(&head, b"  in");
    let said = rest.trim_start_matches([':', ' ']);
    let told = "
bzip2: Control-C or similar caught, quitting.
bzip2: Deleting output file in.bz2, if it exists.
bzip2: WARNING: some files have not been processed:
bzip2:    2 specified on command line, 1 not processed yet.

";
    assert_eq!(said, told);
    let mut names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["in", "in.bz2"]);
    assert_eq!(fs::read(dir.join("in.bz2")).unwrap(), b"old");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_closed_output_ends_the_work() {
    let out = Command::new("sh")
        .args(["-c", "exec \"$0\" -c Cargo.toml Cargo.toml >&-"])
        .arg(env!("CARGO_BIN_EXE_bzip2"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8(out.stderr).unwrap();
    assert_eq!(text.matches("Bad file descriptor").count(), 1);
    assert!(text.contains("2 specified on command line, 1 not processed yet."));
}

/// bzip2 1.0.8 loses the first of two files whose results have one name.
#[test]
fn an_output_never_replaces_an_earlier_one() {
    let dir = std::env::temp_dir().join(format!("bzip2-shared-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |args: &[&str]| command().current_dir(&dir).args(args).output().unwrap();
    for (text, name) in [("one", "x.bz2"), ("two", "x.bz")] {
        fs::write(dir.join("x"), text).unwrap();
        fs::write(dir.join(name), run(&["-c", "x"]).stdout).unwrap();
    }
    let out = run(&["-df", "x.bz2", "x.bz"]);
    let result = (fs::read(dir.join("x")).unwrap(), dir.join("x.bz").exists());
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        out.stderr,
        b"bzip2: x is made from an earlier file; not overwritten\n"
    );
    assert_eq!(result, (b"one".to_vec(), true));
}
