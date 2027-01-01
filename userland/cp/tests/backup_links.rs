use std::{fs, os::unix::fs::MetadataExt, process::Command};

/// The backup keeps the file, and the copy of its other name takes the place.
#[test]
fn backup_of_another_name_of_the_source() {
    let dir = std::env::temp_dir().join(format!("cp-links-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a"), b"payload").unwrap();
    fs::hard_link(dir.join("a"), dir.join("b")).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_cp"))
        .current_dir(&dir)
        .args(["-b", "a", "b"])
        .status()
        .unwrap();
    let files = ["a", "b", "b~"].map(|name| fs::metadata(dir.join(name)).map(|meta| meta.ino()));
    fs::remove_dir_all(dir).unwrap();
    assert!(run.success());
    let [source, copy, backup] = files.map(Result::unwrap);
    assert_eq!(source, backup);
    assert_ne!(source, copy);
}
