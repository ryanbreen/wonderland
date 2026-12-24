use std::{fs, process::Command};

#[test]
fn numeric_cut_leaves_boundary_available_to_regex() {
    let dir = std::env::temp_dir().join(format!("csplit-mixed-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("input"), b"intro\nx\nChapter 1\na\nChapter 2\nb\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_csplit"))
        .current_dir(&dir)
        .args(["input", "3", "%Chapter%"])
        .output()
        .unwrap();
    let kept = fs::read(dir.join("xx01")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(result.status.success());
    assert_eq!(kept, b"Chapter 1\na\nChapter 2\nb\n");
}

#[test]
fn an_unused_number_leaves_a_file_alone() {
    let dir = std::env::temp_dir().join(format!("csplit-unused-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("input"), "a\n").unwrap();
    fs::write(dir.join("xx01"), "of another program").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_csplit"))
        .current_dir(&dir)
        .args(["-z", "--suppress-matched", "input", "1"])
        .output()
        .unwrap();
    let left = fs::read(dir.join("xx01"));
    let made = dir.join("xx00").exists();
    fs::remove_dir_all(dir).unwrap();
    assert!(result.status.success());
    assert!(result.stdout.is_empty() && !made);
    assert_eq!(left.unwrap(), b"of another program");
}
