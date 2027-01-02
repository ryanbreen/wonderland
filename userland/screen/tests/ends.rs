//! The terminal of a client is as it was before, whichever way the client or the server ends.
#[path = "../../crates/bu-mux/tests/ends/mod.rs"]
mod ends;

use bu_sys::signal;
use ends::{play_all, Program, Scene, Step::*, KILLED};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
    process::Command,
};

fn screen(folder: &Path, words: &[&str]) -> Command {
    let _ = fs::DirBuilder::new().mode(0o700).create(folder.join("S"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_screen"));
    child
        .args(words)
        .env("SCREENDIR", folder.join("S"))
        .env("SYSSCREENRC", "/dev/null")
        .env("SCREENRC", "/dev/null")
        .env("TERM", "xterm")
        .env("SHELL", "/bin/sh")
        .env("HOME", folder);
    child.env_remove("STY").env("LOCKPRG", folder.join("lock"));
    child
}

/// The same, with a program that locks the terminal for a moment.
fn screen_with_lock(folder: &Path, words: &[&str]) -> Command {
    let path = folder.join("lock");
    if !path.exists() {
        fs::write(&path, "#!/bin/sh\nsleep 0.2\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    screen(folder, words)
}

fn server(folder: &Path) -> Option<i32> {
    fs::read_dir(folder.join("S")).ok()?.find_map(|entry| {
        entry
            .ok()?
            .file_name()
            .to_str()?
            .split('.')
            .next()?
            .parse()
            .ok()
    })
}

static SCREEN: Program = Program {
    command: screen,
    server,
};
static LOCKS: Program = Program {
    command: screen_with_lock,
    server,
};
const NEW: &[&str] = &["-S", "a", "cat"];

#[test]
fn a_terminal_is_as_before_at_every_end_of_a_client() {
    let scene = |name, steps| Scene {
        name,
        first: &[],
        words: NEW,
        slow: false,
        steps,
    };
    let mut scenes: Vec<Scene> = KILLED.map(|(name, steps)| scene(name, steps)).into();
    scenes.extend([
        scene("the program ends", &[Keys(b"\x04")] as &[_]),
        scene("detach", &[Keys(b"\x01d")]),
        scene("detached by another", &[Other(&["-d", "a"])]),
        scene("INT", &[Client(signal::SIGINT)]),
        scene(
            "QUIT, TSTP, and then detach",
            &[
                Client(signal::SIGQUIT),
                Client(signal::SIGTSTP),
                Wait(100),
                Keys(b"\x01d"),
            ],
        ),
        scene(
            "stopped, then killed",
            &[Client(signal::SIGSTOP), Client(signal::SIGKILL)],
        ),
        scene(
            "stopped, detached by another, then killed",
            &[
                Client(signal::SIGSTOP),
                Other(&["-d", "a"]),
                Wait(200),
                Client(signal::SIGKILL),
            ],
        ),
        scene(
            "suspended, then killed",
            &[Keys(b"\x01z"), Before(true), Client(signal::SIGKILL)],
        ),
        scene(
            "suspended, detached by another, then resumed",
            &[
                Keys(b"\x01z"),
                Before(true),
                Last,
                Other(&["-d", "a"]),
                Wait(100),
                Client(signal::SIGCONT),
                Wait(200),
            ],
        ),
        // What puts the terminal right waits until it is taken.
        scene(
            "full, then killed",
            &[Full, Client(signal::SIGKILL), Wait(300)],
        ),
        scene(
            "suspended, resumed, then killed",
            &[
                Keys(b"\x01z"),
                Before(true),
                Client(signal::SIGCONT),
                Before(false),
                Client(signal::SIGKILL),
            ],
        ),
        scene(
            "suspended, resumed, and the server killed",
            &[
                Keys(b"\x01z"),
                Before(true),
                Client(signal::SIGCONT),
                Before(false),
                Server(signal::SIGKILL),
            ],
        ),
        // The program of `LOCKPRG` is not there, so screen has a key made up, and reads that with the modes of its own.
        scene(
            "locked without a program, then killed",
            &[Keys(b"\x01x"), Wait(300), Client(signal::SIGKILL)],
        ),
        scene(
            "locked without a program, unlocked, then killed",
            &[
                Keys(b"\x01x"),
                Wait(300),
                Keys(b"k\rk\r"),
                Wait(100),
                Keys(b"k\r"),
                Wait(200),
                Client(signal::SIGKILL),
            ],
        ),
    ]);
    play_all(&SCREEN, scenes);
}

#[test]
fn a_terminal_that_was_locked_is_as_before() {
    let scene = |name, steps| Scene {
        name,
        first: &[],
        words: NEW,
        slow: false,
        steps,
    };
    play_all(
        &LOCKS,
        vec![
            scene(
                "locked, then the server killed",
                &[Keys(b"\x01x"), Before(true), Server(signal::SIGKILL)] as &[_],
            ),
            scene(
                "locked, unlocked, then killed",
                &[
                    Keys(b"\x01x"),
                    Before(true),
                    Before(false),
                    Client(signal::SIGKILL),
                ],
            ),
            scene(
                "locked, unlocked, then the server killed",
                &[
                    Keys(b"\x01x"),
                    Before(true),
                    Before(false),
                    Server(signal::SIGKILL),
                ],
            ),
        ],
    );
}

#[test]
fn a_slow_terminal_is_as_before_too() {
    let scenes = KILLED.map(|(name, steps)| Scene {
        name,
        first: &["-d", "-m", "-S", "a", "cat"],
        words: &["-r", "a"],
        slow: true,
        steps,
    });
    play_all(&SCREEN, scenes.into());
}
