//! Several that make the same directories at the same time.
use std::fs;
use std::process::{Command, Stdio};

#[test]
fn all_find_the_directories() {
    let top =
        std::env::temp_dir().join(format!("wonderland-install-at-once-{}", std::process::id()));
    fs::create_dir(&top).unwrap();
    fs::write(top.join("file"), "x").unwrap();
    for round in 0..40 {
        let mut running = Vec::new();
        for n in 0..6 {
            let mut one = Command::new(env!("CARGO_BIN_EXE_install"));
            let way = format!("{round}/a/b/c/d");
            match n % 2 {
                0 => one.args(["-d", "-m", "750", &way]),
                _ => one.args(["-D", "file", &format!("{way}/{n}")]),
            };
            one.current_dir(&top)
                .stdin(Stdio::null())
                .stderr(Stdio::piped());
            running.push(one.spawn().unwrap());
        }
        for one in running {
            let end = one.wait_with_output().unwrap();
            assert_eq!(String::from_utf8_lossy(&end.stderr), "");
            assert!(end.status.success());
        }
        assert!(top.join(format!("{round}/a/b/c/d/5")).is_file());
    }
    fs::remove_dir_all(&top).unwrap();
}
