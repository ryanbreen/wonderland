use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn execute_and_restore() {
    let root = std::env::temp_dir().join(format!("gzexe-test-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let run = root.join("two words");
    let script = b"#!/bin/sh\n: > made\nprintf '%s:%s' \"${0##*/}\" \"$1\"\nexit 7\n";
    fs::write(&run, script).unwrap();
    let gzexe = env!("CARGO_BIN_EXE_gzexe");
    // Another name of the file keeps the original, and a file that is not
    // executable is compressed too. A second run has nothing to do.
    fs::hard_link(&run, root.join("other")).unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o640)).unwrap();
    for message in ["replaced with stdout", "is already gzexe'd"] {
        let output = Command::new(gzexe).arg(&run).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
    }
    assert_eq!(fs::read(root.join("other")).unwrap(), script);
    fs::set_permissions(&run, fs::Permissions::from_mode(0o751)).unwrap();
    let result = Command::new("sh")
        .current_dir(&root)
        .args(["-c", "umask 022 && exec \"$0\" \"$1\""])
        .arg(&run)
        .arg("a b")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(7));
    assert_eq!(
        root.join("made").metadata().unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert_eq!(result.stdout, b"two words:a b");
    assert!(Command::new(gzexe)
        .arg("-d")
        .arg(&run)
        .status()
        .unwrap()
        .success());
    assert_eq!(fs::read(&run).unwrap(), script);
    assert_eq!(run.metadata().unwrap().permissions().mode() & 0o777, 0o751);
    fs::remove_dir_all(root).unwrap();
}
