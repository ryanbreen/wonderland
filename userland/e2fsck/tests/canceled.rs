use bu_ext2::{Format, Ground};
use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};

#[test]
fn badblocks_ends_with_the_check() {
    let root = std::env::temp_dir().join(format!("e2fsck-canceled-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let (tool, disk) = (root.join("badblocks"), root.join("disk"));
    let script = "#!/bin/sh
        trap 'echo ended >> seen; exit 1' TERM
        echo began >> seen
        i=0
        while [ $i -lt 600 ]; do sleep 0.1; i=$((i + 1)); done
        ";
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let mut f = File::create_new(&disk).unwrap();
    f.set_len(4 << 20).unwrap();
    let format = Format {
        blocks: 4096,
        ..Format::default()
    };
    let plan = format.plan().unwrap();
    plan.write(Ground::fresh(&mut f)).unwrap();
    let before = fs::read(&disk).unwrap();
    let path = std::env::var("PATH").unwrap();
    let mut check = Command::new(env!("CARGO_BIN_EXE_e2fsck"))
        .args(["-cy", "disk"])
        .env("PATH", format!("{}:{path}", root.display()))
        .current_dir(&root)
        .spawn()
        .unwrap();
    let seen = || fs::read_to_string(root.join("seen")).unwrap_or_default();
    let start = Instant::now();
    while seen().is_empty() && start.elapsed() < Duration::from_secs(30) {
        sleep(Duration::from_millis(20));
    }
    bu_sys::process::kill(check.id() as i32, bu_sys::signal::SIGTERM).unwrap();
    let status = check.wait().unwrap();
    assert_eq!((status.code(), &seen()[..]), (Some(32), "began\nended\n"));
    assert!(fs::read(&disk).unwrap() == before);
    fs::remove_dir_all(&root).unwrap();
}
