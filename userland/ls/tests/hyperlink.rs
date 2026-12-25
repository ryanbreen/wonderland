//! Links of the terminal around quoted names. They hold the host and the whole
//! path, which no golden can have.
use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, process::Command};

#[test]
fn a_masked_name_has_no_quotes() {
    let dir = std::env::temp_dir().join(format!("ls-hyperlink-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for name in [&b"\x07"[..], b"a b", b"it's", b"plain", b"x\x07"] {
        fs::File::create(dir.join(OsStr::from_bytes(name))).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_ls"))
        .args([
            "-x",
            "-w",
            "80",
            "-q",
            "--hyperlink=always",
            "--quoting-style=shell",
        ])
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert!(output.status.success(), "{output:?}");
    // Each link as <NAME>, with the file that it leads to left out.
    let text = String::from_utf8(output.stdout).unwrap();
    let mut shown = String::new();
    for part in text.split("\x1b]8;;") {
        shown += &match part.split_once('\x07') {
            Some(("", rest)) => format!(">{rest}"),
            Some((_, rest)) => format!("<{rest}"),
            None => part.to_owned(),
        };
    }
    // ls of Debian 13.
    assert_eq!(shown, " <?>  '<a b>'  \"<it's>\"   <plain>   <x?>\n");
}
