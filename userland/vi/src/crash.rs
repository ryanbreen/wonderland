//! What is left when an error in the editor itself ends it: a child process has a real terminal,
//! and panics at a key.
use bu_screen::Key;
use bu_sys::{
    launch,
    process::terminal_pair,
    screen::poll_input,
    shell::{set_limit, Limit},
    signal, terminal_attributes,
};
use std::{
    fs,
    io::{Read, Write},
    os::fd::AsFd,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const FOLDER: &str = "VI_CRASH_FOLDER";
/// Ctrl-\, which no test of the screen types.
const KEY: Key = Key::Byte(28);
/// Ctrl-_, which does nothing in command mode.
const FILLS: Key = Key::Byte(31);

/// The error that the child has, and before it a disk without room.
pub(crate) fn at(key: &Key) {
    if ![KEY, FILLS].contains(key) || std::env::var_os(FOLDER).is_none() {
        return;
    }
    if key == &FILLS {
        // No file gets longer than this, and a copy of all lines is.
        let ignored = signal::Sigaction {
            handler: signal::SIG_IGN,
            ..Default::default()
        };
        signal::sigaction(signal::SIGXFSZ, Some(&ignored), None).unwrap();
        set_limit(Limit::FileSize, [Some(30_000); 2]).unwrap();
        return;
    }
    panic!("an error of the test");
}

/// The child. It is no test for anybody else.
#[test]
fn child() {
    let Some(folder) = std::env::var_os(FOLDER) else {
        return;
    };
    std::env::set_current_dir(folder).unwrap();
    // As in the program: where a panic aborts, the hook of the tests ends the process at once.
    std::panic::set_hook(Box::new(|info| {
        let _ = writeln!(std::io::stderr(), "{info}");
    }));
    crate::main(
        [
            "vi",
            "-u",
            "NONE",
            "-i",
            "NONE",
            "--cmd",
            // Not the folder that all runs share, whose files come and go.
            "set directory=copies",
            "one",
        ]
        .into_iter()
        .map(Into::into),
    );
}

#[test]
fn a_panic_leaves_the_text_in_the_copies_and_the_terminal_as_it_was() {
    panics(false);
}

/// The copy of the last changes cannot be written, as on a full disk, and vi says so.
#[test]
fn a_panic_names_what_is_not_in_a_copy() {
    panics(true);
}

fn panics(full: bool) {
    let folder = std::env::temp_dir().join(format!("vi-crash-{full}-{}", std::process::id()));
    fs::create_dir_all(folder.join("copies")).unwrap();
    let folder = folder.canonicalize().unwrap();
    // So much that the copy waits for a rest after a change of all lines.
    let text = "first line\n".repeat(3000);
    fs::write(folder.join("one"), &text).unwrap();
    fs::write(folder.join("two"), "two\n").unwrap();

    let (mut terminal, inside) = terminal_pair().unwrap();
    let before = terminal_attributes(inside.as_fd()).unwrap();
    let own = || Stdio::from(inside.try_clone().unwrap());
    let mut child = Command::new(std::env::current_exe().unwrap());
    // Its modes are given back only by a program that has the terminal in the foreground.
    launch::new_session(&mut child, false);
    launch::controlling_stdout(&mut child);
    let mut child = child
        .args(["--exact", "--nocapture", "crash::child"])
        .env(FOLDER, &folder)
        .env("TERM", "xterm")
        .stdin(own())
        .stdout(own())
        .stderr(own())
        .spawn()
        .unwrap();
    // How much of the three letters goes to the copy while they are typed depends on the time
    // that each takes. So the disk is full before the first of them, and not before the row of #
    // shows that the copy has all that was done until then.
    let last: &[u8] = if full { b"\x1fiabc\x1c" } else { b"iabc\x1c" };
    let mut keys = vec![
        (&b"#########"[..], last),
        (
            b"first line",
            b":set hidden|e two|b one\r:call setbufline('two', 1, 'far')\r:%s/first/second/\r\
            :%s/line/row/\r:echo repeat('#', 9)\r",
        ),
    ];
    let (mut seen, start) = (Vec::new(), Instant::now());
    let status = loop {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "{}",
            seen.escape_ascii()
        );
        let mut block = [0; 4096];
        let count = match poll_input(Some(terminal.as_fd()), Duration::from_millis(20)).unwrap() {
            true => terminal.read(&mut block).unwrap_or(0),
            false => 0,
        };
        seen.extend_from_slice(&block[..count]);
        if count > 0 {
            // There can be more.
        } else if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        let shows = |text: &[u8]| seen.windows(text.len()).any(|part| part == text);
        if let Some((_, keys)) = keys.pop_if(|(text, _)| shows(text)) {
            terminal.write_all(keys).unwrap();
        }
    };
    let after = terminal_attributes(terminal.as_fd()).unwrap();
    let kept = |name: &str| {
        let mut editor = super::tests::edit(b"", b"").editor;
        let set = format!("set directory={}/copies", folder.display());
        let mut command = |line: &str| {
            editor.command(line.as_bytes(), &mut std::io::empty(), &mut std::io::sink())
        };
        command(&set).unwrap();
        let recovered = command(&format!("recover! {}/{name}", folder.display()));
        (recovered, String::from_utf8(editor.buffer.bytes()).unwrap())
    };
    let kept = [kept("one"), kept("two")];
    fs::remove_dir_all(&folder).unwrap();

    let seen = String::from_utf8_lossy(&seen);
    assert!(!status.success(), "{seen}");
    let changed = text.replace("first", "second").replace("line", "row");
    if full {
        assert!(
            seen.contains("The last changes to ") && seen.contains("/one are not saved."),
            "{seen}"
        );
        assert!(seen.contains("/two are in a copy"), "{seen}");
        // The part that is not complete does not count, and what came before it does.
        let other = kept[0].1.lines().find(|line| *line != "second row");
        assert!(kept[0] == (Ok(()), changed), "{:?}, {other:?}", kept[0].0);
        return;
    }
    assert_eq!(kept[1], (Ok(()), "far\n".into()));
    // The three letters stay too: only what the last key does can be missing.
    let (last, rest) = (kept[0].1.find("abc"), kept[0].1.replacen("abc", "", 1));
    assert!(
        kept[0].0.is_ok() && last.is_some() && rest == changed,
        "{:.300}",
        kept[0].1
    );
    // What is said of it is below the text that was there before the editor.
    let left = seen.find("\x1b[?1049l").unwrap();
    let said = seen.find("an error of the test").unwrap();
    assert!(
        left < said && seen[said..].contains("/one are in a copy"),
        "{seen}"
    );
    assert!(seen[..said].contains("\x1b[?2004l") && seen[..said].contains("\x1b[?25h"));
    assert_eq!(before, after);
}
