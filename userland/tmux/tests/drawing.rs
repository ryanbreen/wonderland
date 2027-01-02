//! The terminal of a client looks as it would if all of it were drawn anew, whatever happens.
#[path = "../../crates/bu-mux/tests/drawing/mod.rs"]
mod drawing;

use drawing::{play, Program, HOLD};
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

/// This one depends on what the program in the pane does.
const STYLE: &str = "bg=#{?alternate_on,blue,red}";

static TMUX: Program = Program {
    command: tmux,
    // Nothing but what happens lets the status line change.
    start: &[
        "new-session",
        "-s",
        "a",
        HOLD,
        ";",
        "set-option",
        "-g",
        "window-style",
        STYLE,
        ";",
        "set-option",
        "-g",
        "status-right",
        "",
        ";",
        "set-option",
        "-wg",
        "automatic-rename",
        "off",
        ";",
        "set-option",
        "-g",
        "status-interval",
        "0",
    ],
    asks: &["has-session"],
    redraw: &["refresh-client"],
    does: &[
        (&["split-window", HOLD], b""),
        (&["split-window", "-h", HOLD], b""),
        (&["select-pane", "-t", ":.+"], b""),
        (&["resize-pane", "-Z"], b""),
        (&["resize-pane", "-R", "3"], b""),
        (&["select-layout", "tiled"], b""),
        (&["swap-pane", "-D"], b""),
        (&["set-option", "-g", "window-style", STYLE], b""),
        (&["set-option", "-g", "window-style", "default"], b""),
        (
            &[
                "set-option",
                "-g",
                "window-active-style",
                "fg=#{?cursor_flag,green,yellow},bg=#{?#{==:#{cursor_y},3},cyan,default}",
            ],
            b"",
        ),
        (&["set-option", "-g", "window-active-style", "default"], b""),
        (&["set-option", "-g", "pane-colours[1]", "#445566"], b""),
        (&["set-option", "-gu", "pane-colours"], b""),
        (
            &[
                "display-menu",
                "-x",
                "20",
                "-y",
                "S",
                "one",
                "1",
                "",
                "two",
                "2",
                "",
            ],
            b"q",
        ),
        (
            &[
                "display-popup",
                "-x",
                "10",
                "-y",
                "S",
                "-w",
                "20",
                "-h",
                "6",
                "-B",
                "sleep 100",
            ],
            b"\x03",
        ),
        (&["copy-mode"], b"q"),
        (&["display-message", "-d", "0", "a message"], b"q"),
    ],
    end: &["kill-server"],
};

#[test]
fn a_terminal_has_what_a_full_redraw_shows() {
    let steps = std::env::var("STEPS")
        .ok()
        .and_then(|steps| steps.parse().ok())
        .unwrap_or(120);
    let seeds = std::env::var("SEED")
        .ok()
        .and_then(|seed| seed.parse().ok())
        .map_or(1..4, |seed| seed..seed + 1);
    let threads: Vec<_> = seeds
        .map(|seed| std::thread::spawn(move || play(&TMUX, seed, steps)))
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}
