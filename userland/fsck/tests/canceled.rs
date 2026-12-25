use std::{fs, os::unix::fs::PermissionsExt, process::Command};

// The checker of the first volume ends at once after the user ended the run.
#[test]
fn no_checker_starts_after_the_run_was_ended() {
    let root = std::env::temp_dir().join(format!("fsck-canceled-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let checker = root.join("fsck.own");
    fs::write(
        &checker,
        "#!/bin/sh\necho \"$1\" >> seen\nkill -INT $PPID\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&checker, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_fsck"))
        .args(["-T", "-s", "-t", "own", "./one", "./two"])
        .env("PATH", format!("{}:{path}", root.display()))
        .current_dir(&root)
        .output()
        .unwrap();
    let seen = fs::read_to_string(root.join("seen")).unwrap();
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(seen, "./one\n");
    assert_eq!(run.status.code(), Some(1));
}
