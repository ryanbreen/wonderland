use std::fs;
use std::os::unix::{fs::PermissionsExt, process::ExitStatusExt};
use std::process::Command;

#[test]
fn closed_pipe_stops_the_producer_silently() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = Command::new(env!("CARGO_BIN_EXE_gzip"))
        .arg("-c")
        .stdout(writer)
        .output()
        .unwrap();
    assert_eq!(output.status.signal(), Some(13), "{output:?}");
    assert!(output.stderr.is_empty());
}

#[test]
fn special_bits_and_links_prevent_replacement_but_allow_stdout() {
    let dir = std::env::temp_dir().join(format!("gzip-modes-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_gzip"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap()
    };
    let file = dir.join("a");
    let archive = dir.join("a.gz");
    fs::write(&file, b"data").unwrap();
    for (mode, reason) in [
        (0o1755, "has the sticky bit set - file ignored"),
        (0o2755, "is set-group-ID on execution - ignored"),
        (0o4755, "is set-user-ID on execution - ignored"),
    ] {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        let output = run(&["a"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert_eq!(output.stderr, format!("gzip: a {reason}\n").as_bytes());
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o7777,
            mode
        );
        assert!(!archive.exists());
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    for (name, links) in [("b", "1 other link"), ("c", "2 other links")] {
        fs::hard_link(&file, dir.join(name)).unwrap();
        let output = run(&["a"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let message = format!("gzip: a has {links} -- file ignored\n");
        assert_eq!(output.stderr, message.as_bytes());
    }
    let encoded = run(&["-c", "a"]);
    assert!(encoded.status.success());
    fs::write(&archive, &encoded.stdout).unwrap();
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o4755)).unwrap();
    fs::remove_file(&file).unwrap();
    let decoded = run(&["-d", "a.gz"]);
    assert_eq!(decoded.status.code(), Some(2));
    assert!(!file.exists());
    assert_eq!(fs::read(&archive).unwrap(), encoded.stdout);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_as_standard_input_gives_its_time() {
    let path = std::env::temp_dir().join(format!("gzip-time-{}", std::process::id()));
    let mut file = fs::File::options();
    let file = file.read(true).write(true).create_new(true).open(&path);
    let file = file.unwrap();
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(0x1234_5678);
    file.set_modified(time).unwrap();
    for (args, expected) in [
        ("-c", 0x1234_5678),
        ("-cn", 0),
        ("-cm", 0),
        ("-cnM", 0x1234_5678),
    ] {
        let mut gzip = Command::new(env!("CARGO_BIN_EXE_gzip"));
        gzip.arg(args).stdin(file.try_clone().unwrap());
        let output = gzip.output().unwrap();
        assert_eq!(output.stdout[4..8], u32::to_le_bytes(expected), "{args}");
    }
    fs::remove_file(path).unwrap();
}

/// Enough to compress for longer than it takes to notice the output.
#[test]
fn a_signal_removes_the_partial_output() {
    let dir = std::env::temp_dir().join(format!("gzip-signal-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut state = 1u64;
    let noise = std::iter::repeat_with(|| {
        state = state.wrapping_mul(0x5851f42d4c957f2d).wrapping_add(1);
        (state >> 56) as u8
    });
    std::fs::write(dir.join("f"), noise.take(32 << 20).collect::<Vec<_>>()).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gzip"))
        .current_dir(&dir)
        .args(["-9", "f"])
        .spawn()
        .unwrap();
    while !dir.join("f.gz").exists() {
        assert!(child.try_wait().unwrap().is_none());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    bu_sys::process::kill(child.id() as i32, bu_sys::signal::SIGTERM).unwrap();
    let status = child.wait().unwrap();
    let left = std::fs::read_dir(&dir).unwrap().count();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(status.signal(), Some(bu_sys::signal::SIGTERM));
    assert_eq!(left, 1);
}

#[test]
fn a_closed_output_ends_the_work() {
    let out = Command::new("sh")
        .args(["-c", "exec \"$0\" -c Cargo.toml Cargo.toml >&-"])
        .arg(env!("CARGO_BIN_EXE_gzip"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8(out.stderr).unwrap();
    assert_eq!(text.matches("Bad file descriptor").count(), 1);
    assert!(text.contains("stdout: "));
}

/// gzip 1.13 loses the first of two files whose results have one name.
#[test]
fn an_output_never_replaces_an_earlier_one() {
    let dir = std::env::temp_dir().join(format!("gzip-shared-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gzip"));
        cmd.current_dir(&dir).args(args).output().unwrap()
    };
    let start = "a".repeat(243);
    let long = [1, 2].map(|n| format!("{start}-part{n}.txt"));
    let short = format!("{start}-part.txt.gz");
    let write = |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
    for (text, name) in ["one", "two"].into_iter().zip(&long) {
        write(name, text);
    }
    let kept = run(&["-kf", &long[0], &long[1]]);
    assert!(kept.status.success(), "{kept:?}");
    let first = run(&["-f", &long[0], &long[1]]);
    assert_eq!(first.status.code(), Some(2), "{first:?}");
    let said = String::from_utf8_lossy(&first.stderr);
    assert!(said.ends_with("not overwritten\n"));
    assert_eq!(said.matches("compressed to").count(), 1, "{said}");
    assert_eq!(run(&["-dc", &short]).stdout, b"one");
    assert_eq!(fs::read(dir.join(&long[1])).unwrap(), b"two");
    // The run before made this one, so -f replaces it.
    assert!(run(&["-f", &long[1]]).status.success());
    assert_eq!(run(&["-dc", &short]).stdout, b"two");

    // Two suffixes, and two files with the same name inside.
    for (text, name) in [("one", "x.gz"), ("two", "x.z")] {
        write("x", text);
        assert!(run(&["-N", "x"]).status.success());
        fs::rename(dir.join("x.gz"), dir.join(format!("{name}.new"))).unwrap();
    }
    for args in ["-df", "-dfN"] {
        for name in ["x.gz", "x.z"] {
            fs::copy(dir.join(format!("{name}.new")), dir.join(name)).unwrap();
        }
        let out = run(&[args, "x.gz", "x.z"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert_eq!(fs::read(dir.join("x")).unwrap(), b"one");
        assert!(dir.join("x.z").exists());
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_wrong_header_checksum_does_not_end_the_work() {
    let dir = std::env::temp_dir().join(format!("gzip-header-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("bad.gz"), b"\x1f\x8b\x08\x02\0\0\0\0\0\x03\0\0").unwrap();
    fs::copy("Cargo.toml", dir.join("good")).unwrap();
    let run = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gzip"));
        cmd.current_dir(&dir).args(args).output().unwrap()
    };
    assert!(run(&["good"]).status.success());
    let out = run(&["-tv", "bad.gz", "good.gz"]);
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.ends_with(b"good.gz:\t OK\n"), "{out:?}");
}

/// A file of compress that begins with the code to forget everything is damaged.
#[test]
fn lzw_data_cannot_begin_by_forgetting() {
    let file = std::env::temp_dir().join(format!("gzip-lzw-{}", std::process::id()));
    // Each group of eight codes has nine bytes, and the code 256 ends its group.
    let twice = [&b"x\0\x02\0\0\0\0\0\0"[..], b"\0\x01\0\0\0\0\0\0\0y\0"].concat();
    for (code, status) in [(&b"x\0"[..], 0), (b"\0\x01", 1), (&twice, 0)] {
        fs::write(&file, [&b"\x1f\x9d\x90"[..], code].concat()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_gzip"))
            .arg("-dc")
            .stdin(fs::File::open(&file).unwrap())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status), "{output:?}");
    }
    fs::remove_file(file).unwrap();
}
