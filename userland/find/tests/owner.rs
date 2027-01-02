//! Names of real accounts. macOS keeps those of people out of /etc/passwd.
use std::process::Command;

#[test]
fn the_caller_by_name() {
    let id = |option| {
        let output = Command::new("id").arg(option).output().unwrap();
        String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .to_owned()
    };
    let path = std::env::temp_dir().join(format!("find-owner-{}", std::process::id()));
    std::fs::write(&path, "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_find"))
        .arg(&path)
        .args([
            "-user",
            &id("-un"),
            "-uid",
            &id("-u"),
            "!",
            "-nouser",
            "-printf",
            "%u",
        ])
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, id("-un").as_bytes());
}
