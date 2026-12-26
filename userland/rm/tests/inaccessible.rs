//! Debian 13's rm (coreutils 9.7) asks this about a directory that it cannot read, and rmdir(2)
//! needs no permission on the directory itself.
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

#[test]
fn an_empty_directory_goes_without_being_read() {
    if bu_sys::user_ids().1 == 0 {
        return; // Root can read it.
    }
    let dir = std::env::temp_dir().join(format!("rm-inaccessible-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |options: &str, answer: &[u8]| {
        let path = dir.join("d");
        fs::create_dir_all(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o300)).unwrap();
        let mut rm = Command::new(env!("CARGO_BIN_EXE_rm"))
            .current_dir(&dir)
            .args([options, "d"])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        rm.stdin.take().unwrap().write_all(answer).unwrap();
        let text = rm.wait_with_output().unwrap().stderr;
        (String::from_utf8(text).unwrap(), path.exists())
    };
    let results = [
        run("-di", b"n\n"),
        run("-di", b"y\n"),
        run("-ri", b"y\n"),
        run("-r", b""),
    ];
    fs::remove_dir_all(&dir).unwrap();
    let question = "rm: attempt removal of inaccessible directory 'd'? ";
    let refused = "rm: cannot remove 'd': Permission denied\n";
    let expected = [
        (question, true),
        (question, false),
        (refused, true),
        ("", false),
    ];
    assert_eq!(
        results,
        expected.map(|(text, stays)| (text.to_owned(), stays))
    );
}
