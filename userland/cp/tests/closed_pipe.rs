//! A program that writes to a pipe without a reader ends. With -v that once happened after an
//! old file was gone and before the new one was there.
use std::{
    fs, io,
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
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

/// Nobody reads after the first line. A directory that cp has not come to stays as it is, one
/// that it is in gets its mode, and no more files are copied. A caller that ignores the signal
/// gets them all.
#[test]
fn no_directory_is_left_half_done() {
    let dir = std::env::temp_dir().join(format!("cp-closed-tree-{}", std::process::id()));
    let chmod = |name: &str, mode| {
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(mode)).unwrap()
    };
    for ignored in [false, true] {
        for name in ["first/sub", "second", "out/first/sub", "out/second"] {
            fs::create_dir_all(dir.join(name)).unwrap();
            chmod(
                name,
                if name.starts_with("out") {
                    0o755
                } else {
                    0o750
                },
            );
        }
        chmod("first", 0o750);
        chmod("out/first", 0o755);
        for name in ["first/a", "first/sub/b", "second/c"] {
            fs::write(dir.join(name), "new").unwrap();
        }
        // $1 is the action, and the rest is the command.
        let script = if ignored {
            "trap '' PIPE; \"$@\""
        } else {
            "exec \"$@\""
        };
        let run = |words: &[&str]| {
            let (reader, writer) = io::pipe().unwrap();
            drop(reader);
            Command::new("sh")
                .args(["-c", script, "sh", env!("CARGO_BIN_EXE_cp"), "-av"])
                .args(words)
                .current_dir(&dir)
                .stdout(Stdio::from(writer))
                .stderr(Stdio::null())
                .status()
                .unwrap()
        };
        let statuses = [run(&["first", "second", "out"]), run(&["first", "new"])];
        let mode = |name: &str| fs::metadata(dir.join(name)).unwrap().permissions().mode() & 0o777;
        let modes = ["out/first", "out/first/sub", "out/second", "new"].map(mode);
        let made = [
            "out/first/a",
            "out/first/sub/b",
            "out/second/c",
            "new/a",
            "new/sub",
        ]
        .map(|name| dir.join(name).exists());
        fs::remove_dir_all(&dir).unwrap();
        if ignored {
            assert_eq!(statuses.map(|status| status.code()), [Some(1); 2]);
            assert_eq!((modes, made), ([0o750; 4], [true; 5]));
        } else {
            let ended = statuses.map(|status| status.signal());
            assert_eq!(ended, [Some(bu_sys::signal::SIGPIPE); 2]);
            assert_eq!(modes, [0o750, 0o755, 0o755, 0o750]);
            assert_eq!(made, [true, false, false, false, false]);
        }
    }
}

/// The system says why a socket cannot be opened, and the message has its name.
#[test]
fn a_socket_is_named() {
    let dir = std::env::temp_dir().join(format!("cp-socket-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let socket = std::os::unix::net::UnixListener::bind(dir.join("s")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cp"))
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .args(["s", "t"])
        .output()
        .unwrap();
    drop(socket);
    fs::remove_dir_all(dir).unwrap();
    let text = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(text.starts_with("cp: cannot open 's' for reading: "), "{text}");
}
