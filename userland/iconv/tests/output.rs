use std::{fs, process::Command};

#[test]
fn redirected_input_survives_an_output_alias() {
    let dir = std::env::temp_dir().join(format!("iconv-output-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("source");
    let alias = dir.join("result");
    fs::write(&input, b"keep \xe9").unwrap();
    fs::hard_link(&input, &alias).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_iconv"))
        .args(["-f", "LATIN1", "-t", "UTF-8", "-o"])
        .arg(&alias)
        .stdin(fs::File::open(&input).unwrap())
        .output()
        .unwrap();
    let remaining = fs::read(&input).unwrap();
    fs::remove_dir_all(dir).unwrap();
    // All of it is read before the first byte is written.
    assert_eq!(remaining, "keep \u{e9}".as_bytes());
    assert!(result.status.success());
}

#[test]
fn a_cut_character_at_the_end_is_reported() {
    let file = std::env::temp_dir().join(format!("iconv-cut-{}", std::process::id()));
    fs::write(&file, "abc+AK").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_iconv"))
        .args(["-f", "UTF-7", "-t", "UTF-8"])
        .arg(&file)
        .output()
        .unwrap();
    fs::remove_file(file).unwrap();
    assert_eq!(
        (result.status.code(), &result.stdout[..]),
        (Some(1), &b"abc"[..])
    );
    let said = "iconv: incomplete character or shift sequence at end of buffer\n";
    assert_eq!(String::from_utf8(result.stderr).unwrap(), said);
}
