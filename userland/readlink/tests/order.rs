use std::{fs, process::Command};

/// The names and the errors go into one pipe in the order of the operands, as in the original.
#[test]
fn errors_come_in_their_turn() {
    let dir = std::env::temp_dir().join(format!("readlink-order-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    std::os::unix::fs::symlink("text", dir.join("link")).unwrap();
    let out = Command::new("/bin/sh")
        .args(["-c", "\"$0\" -v link none link 2>&1"])
        .arg(env!("CARGO_BIN_EXE_readlink"))
        .current_dir(&dir)
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    let error = "readlink: none: No such file or directory";
    assert_eq!(said, format!("text\n{error}\ntext\n"));
}
