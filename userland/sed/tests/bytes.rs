use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, process::Command};

#[test]
fn raw_arguments_names_and_backup() {
    let dir = std::env::temp_dir().join(format!("sed-bytes-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    // The file systems of macOS refuse a name that is not UTF-8.
    let is_mac = cfg!(target_os = "macos");
    let name = OsStr::from_bytes(if is_mac { b"in" } else { b"in\xff" });
    let suffix: &[u8] = if is_mac { b"." } else { b".\xfe" };
    let original = b"\xe9 x\n\xffx\xe2\x82";
    fs::write(dir.join(name), original).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_sed"))
        .current_dir(&dir)
        .arg(OsStr::from_bytes(&[b"-i*", suffix].concat()))
        .arg(OsStr::from_bytes(b"-es/\xff/\x80/g;s/x/y/"))
        .arg(name)
        .output()
        .unwrap();
    let edited = fs::read(dir.join(name));
    let backup = fs::read(dir.join(OsStr::from_bytes(&[name.as_bytes(), suffix].concat())));
    fs::remove_dir_all(dir).unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(edited.unwrap(), b"\xe9 y\n\x80y\xe2\x82");
    assert_eq!(backup.unwrap(), original);
}

#[test]
fn byte_delimiters() {
    for (locale, script) in [
        ("C.UTF-8", b"s\xffa\xffb\xff".as_slice()),
        ("C.UTF-8", b"y\xffa\xffb\xff"),
        ("C", b"y\xe9a\xe9b\xe9"),
        ("C.UTF-8", b"\\\xffa\xffs/a/b/"),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sed"))
            .env("LC_ALL", locale)
            .arg(OsStr::from_bytes(script))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"a\n").unwrap();
        assert_eq!(child.wait_with_output().unwrap().stdout, b"b\n");
    }
}

#[test]
fn append_at_eof() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sed"))
        .args(["-e", "N;a foo", "-e", "P;D"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"a\nb\n").unwrap();
    assert_eq!(child.wait_with_output().unwrap().stdout, b"a\nb\nfoo\n");
}

#[test]
fn reads_a_redirected_file_from_its_start_each_time() {
    let dir = std::env::temp_dir().join(format!("sed-again-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a"), "a\nb\nc\n").unwrap();
    fs::write(dir.join("in"), "1\n2\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_sed"))
        .current_dir(&dir)
        .args(["-e", "1R /dev/stdin", "-e", "2,3r /dev/stdin", "a"])
        .stdin(fs::File::open(dir.join("in")).unwrap())
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(result.stdout, b"a\n1\nb\n1\n2\nc\n1\n2\n");
}
