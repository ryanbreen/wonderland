use std::process::Command;

// The usage line is this command's own, so the refusal is checked here
// rather than against a reference golden.
#[test]
fn an_unknown_option_prints_this_commands_usage() {
    let out = Command::new(env!("CARGO_BIN_EXE_lsattr")).args(["-q", "f"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "lsattr: invalid option -- 'q'\nUsage: lsattr [-RVadlpv] [FILE]...\n"
    );
}

/// The version of a file is a number of the file system's own in a column of ten, or an error
/// where it has none. Both are as e2fsprogs 1.47.2 prints them, on ext4 and on tmpfs.
#[test]
fn a_version_comes_before_the_flags_or_is_an_error() {
    let file = std::env::temp_dir().join(format!("lsattr-version-{}", std::process::id()));
    std::fs::write(&file, "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_lsattr")).arg("-v").arg(&file).output().unwrap();
    std::fs::remove_file(&file).unwrap();
    let (name, row) = (file.display().to_string(), String::from_utf8(out.stdout).unwrap());
    if out.status.success() {
        let (version, rest) = row.split_once(' ').unwrap();
        assert!(version.parse::<u32>().is_ok(), "{row}");
        assert_eq!(row.find(rest.trim_start()), Some(version.len().max(10) + 1), "{row}");
        assert!(row.ends_with(&format!(" {name}\n")), "{row}");
    } else {
        let why = format!("lsattr: Inappropriate ioctl for device While reading version on {name}\n");
        assert_eq!((out.status.code(), &row[..]), (Some(1), ""));
        assert_eq!(String::from_utf8(out.stderr).unwrap(), why);
    }
}

/// What cannot be read below an operand is named, and is no failure. An operand is one.
#[test]
fn an_entry_that_cannot_be_read_is_no_failure() {
    let dir = std::env::temp_dir().join(format!("lsattr-closed-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("d")).unwrap();
    std::os::unix::fs::symlink("nowhere", dir.join("d/link")).unwrap();
    let run = |name: &str| Command::new(env!("CARGO_BIN_EXE_lsattr")).args(["-v", name]).current_dir(&dir).output().unwrap();
    std::fs::write(dir.join("d/f"), "").unwrap();
    std::fs::set_permissions(dir.join("d/f"), std::os::unix::fs::PermissionsExt::from_mode(0)).unwrap();
    let (folder, file) = (run("d"), run("d/link"));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(folder.status.code(), Some(0), "{folder:?}");
    assert!(!folder.stderr.is_empty(), "{folder:?}");
    assert_eq!(file.status.code(), Some(1), "{file:?}");
}
