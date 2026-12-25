// Converts every byte of the sets of one byte, and every character that any of them has,
// and compares the digests with those of the reference. single_byte.py recorded them.
use std::{
    collections::BTreeSet,
    fs,
    process::{Command, Stdio},
};

#[test]
fn every_byte_and_character_is_that_of_the_reference() {
    let folder = std::env::temp_dir().join(format!("iconv-single-byte-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let input = folder.join("input");
    let convert = |from: &str, to: &str| {
        let done = Command::new(env!("CARGO_BIN_EXE_iconv"))
            .args(["-c", "-f", from, "-t", to])
            .stdin(fs::File::open(&input).unwrap())
            .stderr(Stdio::null())
            .output();
        done.unwrap().stdout
    };
    let digest = |data: &[u8]| {
        let mut digest = bu_hash::new("sha256", None).unwrap();
        digest.update(data);
        let digest = digest.finish();
        digest[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let rows: Vec<Vec<&str>> = include_str!("single_byte.tsv")
        .lines()
        .map(|row| row.split('\t').collect())
        .collect();
    let mut wrong = Vec::new();
    let lines: Vec<u8> = (0..=255).flat_map(|byte| [byte, b'\n']).collect();
    fs::write(&input, lines).unwrap();
    let mut every = BTreeSet::new();
    for row in &rows {
        let text = convert(row[0], "UTF-8");
        if digest(&text) != row[1] {
            wrong.push(format!("from {}", row[0]));
        }
        every.extend(String::from_utf8(text).unwrap().chars());
    }
    let every: Vec<String> = every.into_iter().map(String::from).collect();
    fs::write(&input, every.join("\n")).unwrap();
    for row in &rows {
        if digest(&convert("UTF-8", row[0])) != row[2] {
            wrong.push(format!("to {}", row[0]));
        }
    }
    fs::remove_dir_all(folder).unwrap();
    assert!(
        wrong.is_empty() && !rows.is_empty(),
        "other characters: {wrong:?}"
    );
}
