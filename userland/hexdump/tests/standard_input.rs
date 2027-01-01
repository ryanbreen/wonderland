//! A skip over standard input, which the reference does not read by the name -.
use std::{
    fs::{self, File},
    process::Command,
};

#[test]
fn a_skip_goes_on_in_the_next_file() {
    let dir = std::env::temp_dir().join(format!("hexdump-input-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a"), "A").unwrap();
    fs::write(dir.join("b"), "BCD").unwrap();
    for (skip, files, expected) in [
        ("2", &["-", "b"][..], &["0000002 4443", "0000004"][..]),
        ("0", &["-", "b"], &["0000000 4241 4443", "0000004"]),
        ("18446744073709551615", &["-", "b"], &["0000004"]),
        ("3", &["b", "-"], &["0000003 0041", "0000004"]),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_hexdump"))
            .args(["-s", skip])
            .args(files)
            .current_dir(&dir)
            .stdin(File::open(dir.join("a")).unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{skip}: {out:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        let rows: Vec<_> = text.lines().map(str::trim_end).collect();
        assert_eq!(rows, expected, "{skip}");
    }
    fs::remove_dir_all(dir).unwrap();
}
