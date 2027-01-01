use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    process::Command,
};
#[test]
fn edit_publish_and_preserve_on_error() {
    let dir = std::env::temp_dir().join(format!("cron-edit-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let invoke = |editor: &str| {
        Command::new(env!("CARGO_BIN_EXE_crontab"))
            .args(["-e", "-c"])
            .arg(&dir)
            .env("VISUAL", editor)
            .output()
            .unwrap()
    };
    let ok = invoke("sh -c 'printf \"@daily date\\n\" > \"$1\"' sh");
    assert!(ok.status.success(), "{:?}", ok.stderr);
    let path = dir.join("crontab");
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o600);
    let failed = invoke("sh -c 'printf \"bad\\n\" > \"$1\"' sh");
    assert!(!failed.status.success());
    assert_eq!(fs::read(path).unwrap(), b"@daily date\n");
    let note = std::str::from_utf8(&failed.stderr).unwrap();
    let saved = note
        .lines()
        .find_map(|s| s.strip_prefix("crontab: edits left in "))
        .unwrap();
    let saved = std::path::Path::new(saved);
    assert_eq!(fs::read(saved).unwrap(), b"bad\n");
    fs::remove_file(saved).unwrap();
    fs::remove_dir(saved.parent().unwrap()).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_edit_installs_neither_comments_nor_over_another_table() {
    use std::{io::Write, process::Stdio};
    let dir = std::env::temp_dir().join(format!("cron-meanwhile-{}", std::process::id()));
    let (spool, tmp) = (dir.join("spool"), dir.join("tmp"));
    for dir in [&dir, &spool, &tmp] {
        fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
    }
    let edit = |script: &str, answer: &[u8]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_crontab"))
            .args(["-e", "-c"])
            .arg(&spool)
            .env("TMPDIR", &tmp)
            .env("SPOOL", &spool)
            .env("VISUAL", format!("sh -c '{script}' sh"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(answer).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
    };
    let table = || fs::read_to_string(spool.join("crontab")).ok();

    let ends = "awk \"{ printf \\\"%s\\r\\n\\\", \\$0 }\" \"$1\" > \"$1.new\"; cat \"$1.new\" > \"$1\"; rm \"$1.new\"";
    assert!(edit(ends, b"").ends_with("No modification made\n"));
    assert_eq!(table(), None);
    let said = edit("printf \"# mine\\r\\n\\r\\n\" > \"$1\"", b"");
    assert!(said.contains("has only comments"), "{said}");
    assert_eq!(table(), None);

    let both = "umask 077; echo \"@daily other\" > \"$SPOOL/crontab\"; echo \"@daily mine\" > \"$1\"";
    for (answer, installed) in [
        (&b""[..], "@daily other\n"),
        (b"n\n", "@daily other\n"),
        (b"y\n", "@daily mine\n"),
    ] {
        let _ = fs::remove_file(spool.join("crontab"));
        let said = edit(both, answer);
        assert!(said.contains("installed meanwhile. Replace it?"), "{said}");
        assert_eq!(said.contains("edits left in"), installed.contains("other"));
        assert_eq!(table().unwrap(), installed);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn of_two_edits_that_end_at_once_the_second_asks() {
    use std::{
        fs::File,
        io::{BufRead, BufReader, Read},
        os::fd::AsFd,
        process::{Child, Stdio},
    };
    let dir = std::env::temp_dir().join(format!("cron-turns-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let (table, lock) = (dir.join("crontab"), dir.join(".lock-crontab"));
    let start = |argument: &str, name: &str| -> Child {
        Command::new(env!("CARGO_BIN_EXE_crontab"))
            .args([argument, "-c"])
            .arg(&dir)
            .env("VISUAL", format!("sh -c 'echo \"@daily {name}\" > \"$1\"' sh"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    // What a crontab that was killed left there holds up nobody, and it goes.
    fs::write(&lock, "").unwrap();
    assert!(start("-e", "first").wait().unwrap().success());
    assert_eq!(fs::read(&table).unwrap(), b"@daily first\n");
    assert!(!lock.exists());

    // This is the other crontab, which looked at the table before the edit ended.
    let held = File::create(&lock).unwrap();
    bu_sys::lock_exclusive(held.as_fd()).unwrap();
    let mut edit = start("-e", "mine");
    let mut told = BufReader::new(edit.stderr.take().unwrap());
    let mut text = String::new();
    told.read_line(&mut text).unwrap();
    assert_eq!(text, "crontab: installing new crontab\n");
    let mut remove = start("-r", "");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(edit.try_wait().unwrap().is_none() && remove.try_wait().unwrap().is_none());
    assert_eq!(fs::read(&table).unwrap(), b"@daily first\n");
    remove.kill().unwrap();
    remove.wait().unwrap();
    fs::write(&table, "@daily other\n").unwrap();
    fs::remove_file(&lock).unwrap();
    drop(held);
    told.read_to_string(&mut text).unwrap();
    assert!(edit.wait().unwrap().success());
    let mut asked = String::new();
    edit.stdout.unwrap().read_to_string(&mut asked).unwrap();
    assert!(asked.contains("installed meanwhile. Replace it?"), "{asked}");
    assert_eq!(fs::read(&table).unwrap(), b"@daily other\n");
    assert!(!lock.exists());
    let left = text.lines().find_map(|line| line.strip_prefix("crontab: edits left in "));
    let left = std::path::Path::new(left.unwrap());
    assert_eq!(fs::read(left).unwrap(), b"@daily mine\n");
    fs::remove_dir_all(left.parent().unwrap()).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn install_from_implicit_stdin() {
    use std::{io::Write, process::Stdio};
    let dir = std::env::temp_dir().join(format!("cron-stdin-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_crontab"))
        .arg("-c")
        .arg(&dir)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"@daily x\n")
        .unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(fs::read(dir.join("crontab")).unwrap(), b"@daily x\n");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unchanged_edit_reports_it_and_uses_tmpdir() {
    // The editor's file lives under TMPDIR, as the reference's does, and an
    // unchanged edit says so on stderr and leaves the table as it was.
    let dir = std::env::temp_dir().join(format!("cron-same-{}", std::process::id()));
    let spool = dir.join("spool");
    let tmp = dir.join("tmp");
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&spool).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&tmp).unwrap();
    let mut table = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(spool.join("crontab"))
        .unwrap();
    std::io::Write::write_all(&mut table, b"@daily x\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_crontab"))
        .args(["-c"])
        .arg(&spool)
        .arg("-e")
        .env("TMPDIR", &tmp)
        .env(
            "VISUAL",
            "sh -c 'printf \"%s\\n\" \"$1\" > \"$0.seen\"' \"$PWD/editor\"",
        )
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(run.status.success(), "{:?}", run.stderr);
    assert_eq!(run.stderr, b"No modification made\n");
    assert!(run.stdout.is_empty());
    let seen = fs::read_to_string(dir.join("editor.seen")).unwrap();
    assert!(seen.starts_with(tmp.to_str().unwrap()), "{seen}");
    assert_eq!(fs::read(spool.join("crontab")).unwrap(), b"@daily x\n");
    assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn usage_errors_name_the_reference_condition() {
    for (args, line) in [
        (
            &["-l", "extra"][..],
            "no arguments permitted after this option",
        ),
        (&["-n"], "file name must be specified for replace"),
        (&["-e", "-r"], "only one operation permitted"),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_crontab"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(1), "{args:?}");
        let err = String::from_utf8(run.stderr).unwrap();
        assert!(
            err.starts_with(&format!("crontab: usage error: {line}\nUsage: crontab ")),
            "{err}"
        );
    }
}

/// macOS keeps the accounts of people out of /etc/passwd. The spool may be
/// missing, closed, or empty here, and all three come after the account.
#[test]
fn the_caller_has_an_account() {
    let output = Command::new(env!("CARGO_BIN_EXE_crontab")).arg("-l").output().unwrap();
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(!text.contains("passwd file"), "{text}");
}
