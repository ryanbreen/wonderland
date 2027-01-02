//! The terminal of a client is as it was before, whichever way the client or the server ends.
#[path = "../../crates/bu-mux/tests/ends/mod.rs"]
mod ends;

use bu_sys::signal;
use ends::{play_all, Program, Scene, Step::*, KILLED};
use std::{path::Path, process::Command};

fn tmux(folder: &Path, words: &[&str]) -> Command {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tmux"));
    child
        .arg("-S")
        .arg(folder.join("s"))
        .args(["-f", "/dev/null"])
        .args(words);
    child
        .env_remove("TMUX")
        .env("HOME", folder)
        .env("SHELL", "/bin/sh")
        .env("TERM", "xterm-256color")
        .env("LC_ALL", "C.UTF-8")
        .current_dir(folder);
    child
}

fn server(folder: &Path) -> Option<i32> {
    let output = tmux(folder, &["display-message", "-p", "#{pid}"])
        .output()
        .ok()?;
    String::from_utf8(output.stdout).ok()?.trim().parse().ok()
}

static TMUX: Program = Program {
    command: tmux,
    server,
};
const NEW: &[&str] = &["new-session", "-s", "a", "cat"];
const HIDDEN: &[&str] = &["new-session", "-d", "-s", "a", "cat"];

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
        scene("detach", &[Keys(b"\x02d")]),
        scene(
            "detached by another",
            &[Other(&["detach-client", "-s", "a"])],
        ),
        scene(
            "detached for a command",
            &[Other(&["detach-client", "-s", "a", "-E", "true"])],
        ),
        scene("kill-server", &[Other(&["kill-server"])]),
        // These go on, as nothing that is typed is a signal.
        scene(
            "INT, QUIT, TSTP, and then detach",
            &[
                Client(signal::SIGINT),
                Client(signal::SIGQUIT),
                Client(signal::SIGTSTP),
                Wait(100),
                Keys(b"\x02d"),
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
                Other(&["detach-client", "-s", "a"]),
                Wait(200),
                Client(signal::SIGKILL),
            ],
        ),
        scene(
            "stopped, and the server ends",
            &[
                Client(signal::SIGSTOP),
                Other(&["set-option", "-g", "exit-empty", "off"]),
                Server(signal::SIGTERM),
                Before(true),
                Client(signal::SIGCONT),
            ],
        ),
        scene(
            "suspended, then killed",
            &[Keys(b"\x02\x1a"), Before(true), Client(signal::SIGKILL)],
        ),
        scene(
            "suspended, detached by another, then resumed",
            &[
                Keys(b"\x02\x1a"),
                Before(true),
                Last,
                Other(&["detach-client", "-s", "a"]),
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
                Keys(b"\x02\x1a"),
                Before(true),
                Client(signal::SIGCONT),
                Before(false),
                Client(signal::SIGKILL),
            ],
        ),
        scene(
            "suspended, resumed, and the server killed",
            &[
                Keys(b"\x02\x1a"),
                Before(true),
                Client(signal::SIGCONT),
                Before(false),
                Server(signal::SIGKILL),
            ],
        ),
        scene(
            "locked, then the server killed",
            &[
                Other(&["set-option", "-g", "lock-command", "sleep 0.5"]),
                Other(&["lock-server"]),
                Before(true),
                Server(signal::SIGKILL),
            ],
        ),
        scene(
            "locked, unlocked, then killed",
            &[
                Other(&["set-option", "-g", "lock-command", "sleep 0.2"]),
                Other(&["lock-server"]),
                Before(true),
                Before(false),
                Client(signal::SIGKILL),
            ],
        ),
        scene(
            "locked, unlocked, then the server killed",
            &[
                Other(&["set-option", "-g", "lock-command", "sleep 0.2"]),
                Other(&["lock-server"]),
                Before(true),
                Before(false),
                Server(signal::SIGKILL),
            ],
        ),
    ]);
    play_all(&TMUX, scenes);
}

#[test]
fn a_slow_terminal_is_as_before_too() {
    let scenes = KILLED.map(|(name, steps)| Scene {
        name,
        first: HIDDEN,
        words: &["attach-session"],
        slow: true,
        steps,
    });
    play_all(&TMUX, scenes.into());
}

/// With `-CC` the client changes the terminal itself, before it has a session.
#[test]
fn a_terminal_with_control_mode_is_as_before() {
    let mut scenes = Vec::new();
    for words in [
        &["-CC", "attach-session"] as &[_],
        &["-CC", "wait-for", "never"],
    ] {
        scenes.extend(KILLED.map(|(name, steps)| Scene {
            name,
            first: HIDDEN,
            words,
            slow: false,
            steps,
        }));
    }
    let scene = |name, steps| Scene {
        name,
        first: HIDDEN,
        words: &["-CC", "attach-session"],
        slow: false,
        steps,
    };
    scenes.extend([
        scene("an empty line", &[Keys(b"\n")] as &[_]),
        scene(
            "stopped, then killed",
            &[Client(signal::SIGSTOP), Client(signal::SIGKILL)],
        ),
        Scene {
            name: "INT while a command waits",
            words: &["-CC", "wait-for", "never"],
            ..scene("", &[Client(signal::SIGINT)])
        },
    ]);
    play_all(&TMUX, scenes);
}
