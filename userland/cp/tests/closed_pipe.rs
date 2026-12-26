//! A program that writes to a pipe without a reader ends. With -v that once happened after an
//! old file was gone and before the new one was there.
use std::{
    fs, io,
    os::unix::process::ExitStatusExt,
    process::{Command, Stdio},
};

#[test]
fn an_old_file_is_replaced_before_the_end() {
    let dir = std::env::temp_dir().join(format!("cp-closed-pipe-{}", std::process::id()));
    for options in [
        "-flv",
        "-fsv",
        "-v --remove-destination",
        "-rv --remove-destination",
    ] {
        fs::create_dir_all(dir.join("to")).unwrap();
        let [a, b] = ["a", "b"].map(|name| dir.join(name));
        for (from, name) in [(&a, "to/a"), (&b, "to/b")] {
            fs::write(from, "new").unwrap();
            fs::write(dir.join(name), "old").unwrap();
        }
        let (reader, writer) = io::pipe().unwrap();
        drop(reader);
        let status = Command::new(env!("CARGO_BIN_EXE_cp"))
            .args(options.split(' '))
            .args([&a, &b, &dir.join("to")])
            .stdout(Stdio::from(writer))
            .status()
            .unwrap();
        let texts = ["to/a", "to/b"].map(|name| fs::read_to_string(dir.join(name)).unwrap());
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(status.signal(), Some(bu_sys::signal::SIGPIPE), "{options}");
        assert_eq!(texts, ["new", "old"], "{options}");
    }
}
