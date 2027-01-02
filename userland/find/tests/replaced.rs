//! A file whose place another one takes during the search.
use std::{fs, os::unix::fs::MetadataExt, process::Command};

/// The number in the folder is then that of the file before, which -delete must not go by.
#[test]
fn inum_asks_the_file_where_an_action_can_replace_it() {
    let dir = std::env::temp_dir().join(format!("find-replaced-{}", std::process::id()));
    // The folder decides which of the two is seen first. One of these orders has the swap first.
    for (swap, target) in [("00", "01"), ("01", "00"), ("01", "01")] {
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("d")).unwrap();
        fs::write(dir.join("d/00"), "").unwrap();
        fs::write(dir.join("d/01"), "").unwrap();
        fs::write(dir.join("new"), "").unwrap();
        let target = format!("d/{target}");
        let old = fs::metadata(dir.join(&target)).unwrap().ino().to_string();
        let mut find = Command::new(env!("CARGO_BIN_EXE_find"));
        find.current_dir(&dir).args(["d", "(", "-name", swap]);
        find.args(["-exec", "mv", "new", &target, ";", "-printf", "moved "]);
        // All of them go on to -inum.
        find.args(["-o", "-true", ")", "-inum", &old, "-printf", "found"]);
        let out = find.output();
        fs::remove_dir_all(&dir).unwrap();
        let out = out.unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(!out.stdout.ends_with(b"moved found"), "{out:?}");
    }
}
