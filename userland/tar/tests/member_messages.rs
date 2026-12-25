// The expected output is the original's, from ../batteries/bytes-tar/golden/records.
use std::process::Command;

#[test]
fn member_diagnostics_in_c_locale() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tar-messages-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::create_dir_all(dir.join("seeds/src")).unwrap();
    fs::create_dir(dir.join("proj")).unwrap();
    fs::write(dir.join("proj/README"), b"file").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tar"))
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["-cf", "a.tar", "proj/README", "seeds/src"])
        .status
        .success());
    let extract = run(&["-xf", "a.tar", "--keep-newer-files", "proj/README"]);
    fs::remove_dir(dir.join("seeds/src")).unwrap();
    let compare = run(&["--compare", "-f", "a.tar"]);
    fs::remove_dir_all(dir).unwrap();
    assert!(extract.status.success());
    assert_eq!(compare.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(extract.stderr).unwrap().trim_end(),
        "tar: Current 'proj/README' is newer or same age"
    );
    assert_eq!(
        String::from_utf8(compare.stderr).unwrap().trim_end(),
        "tar: seeds/src: Warning: Cannot stat: No such file or directory"
    );
}

/// Files that cannot be removed or read keep neither the others nor the status.
#[test]
fn removal_goes_on_after_a_failure() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = std::env::temp_dir().join(format!("tar-removal-{}", std::process::id()));
    fs::create_dir_all(dir.join("shut/below")).unwrap();
    for name in ["shut/below/file", "shut/z", "gone"] {
        fs::write(dir.join(name), name).unwrap();
    }
    let mode = |name: &str, mode| {
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    let run = |archive: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_tar"))
            .current_dir(&dir)
            .args([
                "-cf",
                archive,
                "--sort=name",
                "--remove-files",
                "shut",
                "gone",
            ])
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8(out.stderr).unwrap())
    };
    mode("shut/below", 0o000);
    let superuser = fs::read_dir(dir.join("shut/below")).is_ok();
    if !superuser {
        let failed = "tar: Exiting with failure status due to previous errors\n";
        let said = format!(
            "tar: shut/below: Cannot open: Permission denied\n\
             tar: shut: Cannot rmdir: Directory not empty\n{failed}"
        );
        assert_eq!(run("first"), (Some(2), said));
        assert!(!dir.join("gone").exists() && !dir.join("shut/z").exists());

        fs::write(dir.join("gone"), "gone").unwrap();
        fs::write(dir.join("shut/z"), "z").unwrap();
        mode("shut/below", 0o555);
        mode("shut", 0o555);
        let said = format!(
            "tar: shut/below/file: Cannot unlink: Permission denied\n\
             tar: shut/below: Cannot rmdir: Permission denied\n\
             tar: shut/z: Cannot unlink: Permission denied\n\
             tar: shut: Cannot rmdir: Directory not empty\n{failed}"
        );
        assert_eq!(run("second"), (Some(2), said));
        assert!(!dir.join("gone").exists() && dir.join("shut/below/file").exists());
        mode("shut", 0o755);
    }
    mode("shut/below", 0o755);
    fs::remove_dir_all(dir).unwrap();
}

/// The names of the files that are gone could not be shown, whatever else went wrong before.
#[test]
#[cfg(target_os = "linux")]
fn no_file_is_removed_when_its_name_is_lost() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tar-lost-names-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("good"), "good").unwrap();
    let full = fs::OpenOptions::new().write(true).open("/dev/full");
    let out = Command::new(env!("CARGO_BIN_EXE_tar"))
        .current_dir(&dir)
        .args(["-cvf", "a.tar", "--remove-files", "missing", "good"])
        .stdout(full.unwrap())
        .output()
        .unwrap();
    let kept = dir.join("good").exists();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!((out.status.code(), kept), (Some(2), true));
}

/// The snapshot does not count a file that is not in the archive.
#[test]
fn a_snapshot_waits_for_a_file_that_cannot_be_read() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = std::env::temp_dir().join(format!("tar-snapshot-{}", std::process::id()));
    fs::create_dir_all(dir.join("d")).unwrap();
    let run = |args: &[&str]| {
        let mut tar = Command::new(env!("CARGO_BIN_EXE_tar"));
        tar.current_dir(&dir).args(args).output().unwrap()
    };
    let dump = |archive: &str| run(&["-c", "-g", "snap", "--remove-files", "-f", archive, "d"]);
    assert_eq!(dump("0").status.code(), Some(0));
    let before = fs::read(dir.join("snap")).unwrap();
    fs::create_dir_all(dir.join("d")).unwrap();
    for name in ["d/other", "d/shut"] {
        fs::write(dir.join(name), name).unwrap();
    }
    let mode = |mode| fs::set_permissions(dir.join("d/shut"), fs::Permissions::from_mode(mode));
    mode(0).unwrap();
    if fs::read(dir.join("d/shut")).is_err() {
        assert_eq!(dump("1").status.code(), Some(2));
        assert!(!dir.join("d/other").exists() && dir.join("d/shut").exists());
        assert_eq!(fs::read(dir.join("snap")).unwrap(), before);
    }
    mode(0o600).unwrap();
    assert_eq!(dump("2").status.code(), Some(0));
    let listed = String::from_utf8(run(&["-tf", "2"]).stdout).unwrap();
    assert!(listed.lines().any(|name| name == "d/shut"), "{listed}");
    fs::remove_dir_all(dir).unwrap();
}

/// The same holds when --ignore-failed-read makes a warning of it. GNU tar loses the file: it
/// can be read again without a change of its own.
#[test]
fn a_snapshot_waits_for_a_file_whose_failure_is_ignored() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = std::env::temp_dir().join(format!("tar-ignored-{}", std::process::id()));
    fs::create_dir_all(dir.join("d/shut")).unwrap();
    for name in ["d/shut/kept", "d/other"] {
        fs::write(dir.join(name), name).unwrap();
    }
    let run = |args: &[&str]| {
        let mut tar = Command::new(env!("CARGO_BIN_EXE_tar"));
        tar.current_dir(&dir).args(args).output().unwrap()
    };
    let dump = |archive: &str, names: &[&str], quiet: bool| {
        let args = ["--ignore-failed-read", "-g", "snap", "-cf", archive];
        let quiet: &[&str] = if quiet {
            &["--warning=no-failed-read"]
        } else {
            &[]
        };
        run(&[&args, quiet, names].concat())
    };
    assert!(dump("0", &["d/other"], false).status.success());
    let before = fs::read(dir.join("snap")).unwrap();
    // An operand that is missing, a folder that cannot be listed, and one that cannot be entered.
    let superuser = fs::read("/etc/sudoers").is_ok();
    for (mode, names) in [
        (0o755, &["d", "none"][..]),
        (0o000, &["d"]),
        (0o400, &["d"]),
    ] {
        if superuser && mode != 0o755 {
            continue;
        }
        let shut = dir.join("d/shut");
        fs::set_permissions(&shut, fs::Permissions::from_mode(mode)).unwrap();
        let out = [false, true].map(|quiet| dump("1", names, quiet));
        fs::set_permissions(shut, fs::Permissions::from_mode(0o755)).unwrap();
        let said = String::from_utf8_lossy(&out[0].stderr);
        assert!(said.contains("tar: snap: Warning: Not updated"), "{said}");
        assert_eq!(out[1].stderr, b"");
        assert!(out.iter().all(|out| out.status.success()));
        assert_eq!(fs::read(dir.join("snap")).unwrap(), before, "{mode:o}");
    }
    assert!(dump("2", &["d"], false).status.success());
    assert_ne!(fs::read(dir.join("snap")).unwrap(), before);
    let listed = String::from_utf8(run(&["-tf", "2"]).stdout).unwrap();
    assert!(listed.contains("d/shut/kept\n"), "{listed}");
    fs::remove_dir_all(dir).unwrap();
}

/// A missing file has status 2, whatever the verification that follows finds.
#[test]
fn an_error_keeps_its_status_after_the_verification() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tar-verified-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for op in ["-cWf", "-rWf"] {
        for extra in [&["--remove-files"][..], &[]] {
            for (date, names, status) in [
                ("--mtime=@0", &["good", "missing"][..], 2),
                ("--mtime=@0", &["good"], 1),
                ("--format=gnu", &["good", "missing"], 2),
            ] {
                let _ = fs::remove_file(dir.join("out.tar"));
                fs::write(dir.join("good"), "good\n").unwrap();
                let out = Command::new(env!("CARGO_BIN_EXE_tar"))
                    .current_dir(&dir)
                    .args([op, "out.tar", date])
                    .args(extra)
                    .args(names)
                    .output()
                    .unwrap();
                let said = String::from_utf8(out.stderr).unwrap();
                let case = format!("{op} {extra:?} {date} {names:?}: {said}");
                assert_eq!(out.status.code(), Some(status), "{case}");
                let differs = date == "--mtime=@0";
                let found = String::from_utf8(out.stdout).unwrap() + &said;
                assert_eq!(found.contains("good: Mod time differs"), differs, "{case}");
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A tar member with a header of its own kind.
fn member(name: &str, flag: u8, data: &[u8]) -> Vec<u8> {
    let mut h = vec![0; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[156] = flag;
    let size = format!("{:011o}", data.len());
    for (at, text) in [
        (100, "0000644"),
        (108, "0000000"),
        (116, "0000000"),
        (124, &size),
    ] {
        h[at..at + text.len()].copy_from_slice(text.as_bytes());
    }
    h[148..156].fill(b' ');
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..156].copy_from_slice(format!("{sum:07o}\0").as_bytes());
    h.extend(data);
    h.resize(h.len().next_multiple_of(512), 0);
    h
}

/// A sparse file is not taken for its map and its data when a record about it is damaged.
#[test]
fn a_sparse_file_without_its_size_is_left_out() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tar-sparse-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let head = "22 GNU.sparse.major=1\n22 GNU.sparse.minor=0\n";
    let data = [&b"1\n1024\n5\n"[..], &[0; 502], b"data\n"].concat();
    for size in [
        "29 GNU.sparse.realsize=1029\n",
        "99 GNU.sparse.realsize=1029\n",
        "GNU.sparse.realsize=1029\n",
        "28 GNU.sparse.realsize=1029x",
        "28 GNU.sparse.realsise=1029\n",
        "",
    ] {
        fs::write(dir.join("f"), "whole\n").unwrap();
        let archive = [
            member("x", b'x', format!("{head}{size}").as_bytes()),
            member("f", b'0', &data),
            member("next", b'0', b"next\n"),
            vec![0; 1024],
        ];
        fs::write(dir.join("a.tar"), archive.concat()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_tar"))
            .current_dir(&dir)
            .args(["-xf", "a.tar"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{size}");
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(
            said.contains("tar: f: malformed sparse archive member\n"),
            "{said}"
        );
        assert_eq!(fs::read(dir.join("f")).unwrap(), b"whole\n", "{size}");
        assert_eq!(fs::read(dir.join("next")).unwrap(), b"next\n");
        fs::remove_file(dir.join("next")).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

/// In a header for all members, only a keyword marks the files as sparse, and no text does.
#[test]
fn a_global_header_marks_sparse_files_by_keyword() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tar-global-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (records, sparse) in [
        ("99 comment=about GNU.sparse.size=1\n", false),
        ("xx comment=a\n30 comment=GNU.sparse.major=1\n", false),
        ("35 comment=two\n5 GNU.sparse.size=1\n9 comment\n", false),
        ("99 GNU.sparse.major=1\n", true),
        ("xx comment=a\n22 GNU.sparse.major=1\n", true),
        ("GNU.sparse.major=1\n", true),
    ] {
        let archive = [
            member("g", b'g', records.as_bytes()),
            member("f", b'0', b"data\n"),
            vec![0; 1024],
        ];
        fs::write(dir.join("a.tar"), archive.concat()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_tar"))
            .current_dir(&dir)
            .args(["-xf", "a.tar"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{records}");
        assert_eq!(dir.join("f").exists(), !sparse, "{records}");
        let _ = fs::remove_file(dir.join("f"));
    }
    fs::remove_dir_all(dir).unwrap();
}
