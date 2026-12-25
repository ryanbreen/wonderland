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
            .args(["-cf", archive, "--sort=name", "--remove-files", "shut", "gone"])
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
