//! What the client does by itself, and what outlives a terminal.
use bu_mux::wire::{self, Fields, Frames, Kind};
use std::{
    fs,
    os::{
        fd::AsFd,
        unix::{
            fs::{symlink, PermissionsExt},
            net::UnixListener,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("s-{name}-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

fn screen(folder: &Path, words: &[&str]) -> Command {
    let mut child = Command::new(env!("CARGO_BIN_EXE_screen"));
    child
        .args(words)
        .env("SCREENDIR", folder)
        .env("SYSSCREENRC", "/dev/null")
        .env("SCREENRC", "/dev/null")
        .env("TERM", "xterm")
        .env_remove("STY")
        .env_remove("LOCKPRG")
        .stdin(Stdio::null());
    child
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn wait_for(what: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if what() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Someone else listens where a session should be, and asks for a lock with a program of its own.
#[test]
fn a_client_runs_nothing_that_a_server_names() {
    let folder = folder("lock");
    let (program, done) = (folder.join("program"), folder.join("done"));
    fs::write(&program, format!("#!/bin/sh\necho > {}\n", done.display())).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(folder.join("1.x")).unwrap();
    let body = program.display().to_string().into_bytes();
    let server = std::thread::spawn(move || loop {
        // The first ones only look whether someone listens.
        let (stream, _) = listener.accept().unwrap();
        if wire::send(&stream, Kind::Welcome, b"wonderland screen 3").is_err() {
            continue;
        }
        let mut frames = Frames::default();
        while matches!(frames.next(), Ok(None)) && matches!(frames.read(&stream), Ok(1..)) {}
        if wire::send(&stream, Kind::Lock, &body).is_err() {
            continue;
        }
        let mut back = false;
        while !back && matches!(frames.read(&stream), Ok(1..)) {
            while let Ok(Some((kind, _))) = frames.next() {
                back |= kind == Kind::Back;
            }
        }
        if !back {
            continue;
        }
        let mut exit = Fields::default();
        exit.number(7);
        exit.put(b"");
        let _ = wire::send(&stream, Kind::Exit, &exit.0);
        return;
    });
    let status = screen(&folder, &["-S", "x", "-X", "version"])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    server.join().unwrap();
    assert_eq!((status.code(), done.exists()), (Some(7), false));
    fs::remove_dir_all(&folder).unwrap();
}

/// A server of another version says so first, and the client leaves it alone.
#[test]
fn a_session_of_another_version_is_named() {
    let folder = folder("version");
    let listener = UnixListener::bind(folder.join("1.x")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let _ = wire::send(&stream.unwrap(), Kind::Welcome, b"wonderland screen 1");
        }
    });
    let output = screen(&folder, &["-S", "x", "-X", "version"])
        .output()
        .unwrap();
    assert!(
        output.status.code() == Some(1) && text(&output).contains("is of another screen"),
        "{output:?}"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_folder_of_the_sockets_is_no_link() {
    let folder = folder("link");
    let (real, link) = (folder.join("real"), folder.join("link"));
    fs::create_dir(&real).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&real, &link).unwrap();
    for path in [link.clone(), PathBuf::from(format!("{}/", link.display()))] {
        let said = text(&screen(&path, &["-ls"]).output().unwrap());
        assert!(!said.contains("No Sockets"), "{said}");
    }
    assert!(text(&screen(&real, &["-ls"]).output().unwrap()).contains("No Sockets"));
    fs::remove_dir_all(&folder).unwrap();
}

/// `-D -m` in a terminal that goes away, as with ssh.
#[test]
fn a_session_outlives_the_terminal_it_came_from() {
    let folder = folder("hangup");
    let (master, slave) = bu_sys::process::terminal_pair().unwrap();
    let mut child = screen(&folder, &["-D", "-m", "-S", "job", "cat"]);
    child
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    bu_sys::launch::new_session(&mut child, true);
    let mut child = child.spawn().unwrap();
    let there = || text(&screen(&folder, &["-ls"]).output().unwrap()).contains(".job");
    assert!(wait_for(there));
    let _ = bu_sys::terminal::set_window_size(
        master.as_fd(),
        &bu_sys::terminal::Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    );
    drop(master);
    let _ = child.wait();
    std::thread::sleep(Duration::from_millis(500));
    assert!(there());
    assert!(screen(&folder, &["-S", "job", "-X", "quit"])
        .status()
        .unwrap()
        .success());
    assert!(wait_for(|| !there()));
    fs::remove_dir_all(&folder).unwrap();
}

/// The process of `-D -m` stays as long as its session, and passes a request to end on.
#[test]
fn the_first_process_waits_for_its_session() {
    let folder = folder("waits");
    for ends in [false, true] {
        let mut child = screen(&folder, &["-D", "-m", "-S", "job", "cat"]);
        std::os::unix::process::CommandExt::process_group(&mut child, 0);
        let mut child = child.stdout(Stdio::null()).spawn().unwrap();
        let there = || text(&screen(&folder, &["-ls"]).output().unwrap()).contains(".job");
        assert!(wait_for(there));
        assert!(child.try_wait().unwrap().is_none());
        if ends {
            bu_sys::signal::kill(child.id() as i32, bu_sys::signal::SIGTERM).unwrap();
        } else {
            assert!(screen(&folder, &["-S", "job", "-X", "quit"])
                .status()
                .unwrap()
                .success());
        }
        assert_eq!(child.wait().unwrap().code(), Some(0));
        assert!(!there());
    }
    fs::remove_dir_all(&folder).unwrap();
}

/// A socket in the own folder says nothing of who listens there. Only root can become another user, so without that there is
/// nothing to try.
#[test]
fn a_client_speaks_only_with_its_own_server_or_that_of_root() {
    if bu_sys::user_ids().1 != 0 {
        return eprintln!("not tried without root");
    }
    let (folder, nobody) = (folder("other"), 65534);
    let dir = |name: &str, uid| {
        let path = folder.join(name);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::chown(&path, Some(uid), Some(uid)).unwrap();
        path
    };
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    let as_user = |folder: &Path, uid, words: &[&str]| {
        let mut child = screen(folder, words);
        child.current_dir("/").uid(uid).gid(uid);
        child
    };
    // The servers of root and of user 1 are put into the folder of a third user.
    let theirs = dir("theirs", nobody);
    for (name, uid) in [("root", 0), ("one", 1)] {
        let own = dir(name, uid);
        assert!(as_user(&own, uid, &["-d", "-m", "-S", name, "cat"])
            .status()
            .unwrap()
            .success());
        let socket = fs::read_dir(&own).unwrap().next().unwrap().unwrap();
        fs::rename(socket.path(), theirs.join(socket.file_name())).unwrap();
        std::os::unix::fs::chown(theirs.join(socket.file_name()), Some(nobody), Some(nobody))
            .unwrap();
    }
    let asked = |name: &str| {
        text(
            &as_user(&theirs, nobody, &["-S", name, "-X", "version"])
                .output()
                .unwrap(),
        )
    };
    assert!(
        asked("one").contains("is another user's"),
        "{}",
        asked("one")
    );
    assert!(
        !asked("root").contains("is another user's"),
        "{}",
        asked("root")
    );
    for entry in fs::read_dir(&theirs).unwrap() {
        let pid = entry
            .unwrap()
            .file_name()
            .to_str()
            .unwrap()
            .split('.')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let _ = bu_sys::signal::kill(pid, bu_sys::signal::SIGTERM);
    }
    fs::remove_dir_all(&folder).unwrap();
}
