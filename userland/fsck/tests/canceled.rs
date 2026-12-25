use std::{
    fs,
    io::Read,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    process::{Command, Stdio},
};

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

// A preview that is ended has no checker to end, and lets the others of its
// process group be.
#[test]
fn a_preview_that_is_ended_signals_nothing() {
    let mut other = Command::new("sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    let group = other.id() as i32;
    // More than a pipe holds, so that it still runs when the signal comes.
    let volumes = (0..500).map(|n| format!("./{n:0200}"));
    let mut run = Command::new(env!("CARGO_BIN_EXE_fsck"))
        .args(["-N", "-T", "-t", "ext4"])
        .args(volumes)
        .process_group(group)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut shown = run.stdout.take().unwrap();
    shown.read_exact(&mut [0; 100]).unwrap();
    // It waits for room in the pipe by the time of the signal.
    std::thread::sleep(std::time::Duration::from_millis(100));
    let signal = Command::new("kill")
        .args(["-INT", &run.id().to_string()])
        .status()
        .unwrap();
    let mut rest = Vec::new();
    shown.read_to_end(&mut rest).unwrap();
    run.wait().unwrap();
    // A signal would end it by then.
    std::thread::sleep(std::time::Duration::from_millis(200));
    let left = other.try_wait().unwrap().is_none();
    let _ = other.kill();
    other.wait().unwrap();
    assert!(signal.success() && left);
    assert!(rest.iter().filter(|&&b| b == b'\n').count() < 400);
}
