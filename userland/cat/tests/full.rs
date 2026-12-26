//! A write that fails after the input is read is an error, or the input can be lost.
use std::process::Command;

#[test]
fn text_that_does_not_fit_is_an_error() {
    let dir = std::env::temp_dir().join(format!("cat-full-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for redirect in [">>", ">"] {
        std::fs::write(dir.join("part"), [b'a'; 3000]).unwrap();
        std::fs::write(dir.join("whole"), [b'b'; 1000]).unwrap();
        let script = format!("trap '' XFSZ; ulimit -f 1; \"$0\" part {redirect} whole");
        let out = Command::new("sh")
            .args(["-c", &script])
            .arg(env!("CARGO_BIN_EXE_cat"))
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{redirect}");
        assert_eq!(out.stderr, b"cat: write error: File too large\n");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
