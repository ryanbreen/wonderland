//! The terminal of a display looks as it would if all of it were drawn anew, whatever happens.
#[path = "../../crates/bu-mux/tests/drawing/mod.rs"]
mod drawing;

use drawing::{play, Program, HOLD};
use std::{fs, os::unix::fs::DirBuilderExt, path::Path, process::Command};

fn screen(folder: &Path, words: &[&str]) -> Command {
    let (sockets, settings) = (folder.join("S"), folder.join("rc"));
    let _ = fs::DirBuilder::new().mode(0o700).create(&sockets);
    // A message goes when all is drawn anew, and so none stays.
    if !settings.exists() {
        fs::write(
            &settings,
            "startup_message off\ndefutf8 on\nmsgwait 0\nmsgminwait 0\n",
        )
        .unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_screen"));
    child
        .args(words)
        .env("SCREENDIR", sockets)
        .env("SYSSCREENRC", "/dev/null")
        .env("SCREENRC", settings)
        .env("TERM", "xterm-256color")
        .env("SHELL", "/bin/sh")
        .env("HOME", folder);
    child
        .env_remove("STY")
        .env("LC_ALL", "C.UTF-8")
        .current_dir(folder);
    child
}

static SCREEN: Program = Program {
    command: screen,
    start: &["-U", "-S", "a", "sh", "-c", HOLD],
    asks: &["-S", "a", "-Q", "number"],
    redraw: &["-S", "a", "-X", "redisplay"],
    does: &[
        (&["-S", "a", "-X", "screen", "sh", "-c", HOLD], b""),
        (&["-S", "a", "-X", "next"], b""),
        (&["-S", "a", "-X", "select", "0"], b""),
        (&["-S", "a", "-X", "split"], b""),
        (&["-S", "a", "-X", "split", "-v"], b""),
        (&["-S", "a", "-X", "focus"], b""),
        (&["-S", "a", "-X", "resize", "+2"], b""),
        (&["-S", "a", "-X", "remove"], b""),
        (&["-S", "a", "-X", "only"], b""),
        (&["-S", "a", "-X", "only"], b""),
        (&["-S", "a", "-X", "fit"], b""),
        (&["-S", "a", "-X", "width", "60"], b""),
        (&["-S", "a", "-X", "caption", "always", "%n %t"], b""),
        (&["-S", "a", "-X", "caption", "splitonly"], b""),
        (
            &["-S", "a", "-X", "hardstatus", "alwayslastline", "%w"],
            b"",
        ),
        (&["-S", "a", "-X", "hardstatus", "alwaysignore"], b""),
        (&["-S", "a", "-X", "attrcolor", "b", ".R"], b""),
        (&["-S", "a", "-X", "attrcolor", "b", ""], b""),
        (&["-S", "a", "-X", "rendition", "so", "=ub"], b""),
        (&["-S", "a", "-X", "title", "another"], b""),
        (&["-S", "a", "-X", "copy"], b"\x1b"),
        (&["-S", "a", "-X", "windowlist", "-b"], b"\x07"),
    ],
    end: &["-S", "a", "-X", "quit"],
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
        .map(|seed| std::thread::spawn(move || play(&SCREEN, seed, steps)))
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}
