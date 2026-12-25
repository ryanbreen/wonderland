//! What more does with a text that keeps it waiting, and with long lines. This
//! program is also the more that it starts on a terminal of six rows.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
use bu_pager::{run_with_args, Mode};
use bu_sys::{
    launch, process,
    screen::poll_input,
    terminal::{set_window_size, Winsize},
    Entry,
};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(10);
const ARGS: &str = "MORE_TEST_ARGS";

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bu-more-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn fifo(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        let entry = Entry {
            parent: None,
            name: &path,
        };
        entry.make_node(0o010600, 0).unwrap();
        path
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct More {
    child: Child,
    terminal: File,
    /// What it wrote after the text that a test waited for last.
    seen: Vec<u8>,
}
impl More {
    /// Start the test `name` as a more in `folder`.
    fn start(name: &str, folder: &Path, args: &str) -> Self {
        let (terminal, theirs) = process::terminal_pair().unwrap();
        let size = Winsize {
            ws_row: 6,
            ws_col: 80,
            ..Default::default()
        };
        set_window_size(theirs.as_fd(), &size).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name])
            .env(ARGS, args)
            .env("TERM", "xterm")
            .current_dir(folder)
            .stdin(theirs.try_clone().unwrap())
            .stdout(theirs.try_clone().unwrap())
            .stderr(theirs);
        for name in ["MORE", "LINES", "COLUMNS", "LESSSECURE", "POSIXLY_CORRECT"] {
            command.env_remove(name);
        }
        launch::new_session(&mut command, true);
        Self {
            child: command.spawn().unwrap(),
            terminal,
            seen: Vec::new(),
        }
    }
    fn send(&mut self, keys: &str) {
        self.terminal.write_all(keys.as_bytes()).unwrap()
    }
    /// Read until this shows up.
    fn until(&mut self, text: &str) {
        let end = Instant::now() + LIMIT;
        let find = |seen: &[u8]| {
            seen.windows(text.len())
                .position(|at| at == text.as_bytes())
        };
        loop {
            if let Some(at) = find(&self.seen) {
                self.seen.drain(..at + text.len());
                return;
            }
            let left = end.saturating_duration_since(Instant::now());
            let ready = poll_input(Some(self.terminal.as_fd()), left).unwrap();
            let seen = String::from_utf8_lossy(&self.seen);
            assert!(ready, "no {text:?} in {seen:?}");
            let mut bytes = [0; 4096];
            let count = self.terminal.read(&mut bytes).unwrap();
            self.seen.extend(&bytes[..count]);
        }
    }
    fn ends(&mut self) {
        let end = Instant::now() + LIMIT;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "more did not quit");
            thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for More {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// In the process that a test started, be more.
fn is_more() -> bool {
    let Ok(args) = std::env::var(ARGS) else {
        return false;
    };
    let args = ["more"].into_iter().chain(args.split(' '));
    run_with_args(Mode::More, "", args.map(Into::into));
    true
}

#[test]
fn keys_that_quit_do_not_wait() {
    if is_more() {
        return;
    }
    let folder = Folder::new("quit");
    let path = folder.fifo("pauses");
    let name = "keys_that_quit_do_not_wait";
    // The second Space waits for a text that does not come.
    for keys in ["  q", "  Q", "  \x03", "/no\r q", "3s:q"] {
        let mut more = More::start(name, &folder.0, "pauses");
        let mut writer = File::options().write(true).open(&path).unwrap();
        writer.write_all(b"1\n2\n3\n4\n5\n6\n7\n").unwrap();
        more.until("--More--");
        more.send(keys);
        more.ends();
    }
    // Nobody writes into it.
    for keys in [" q", " \x03"] {
        let mut more = More::start(name, &folder.0, "pauses");
        more.until("running");
        thread::sleep(Duration::from_millis(300));
        more.send(keys);
        more.ends();
    }
}

#[test]
fn a_match_in_a_long_line_is_shown() {
    if is_more() {
        return;
    }
    let folder = Folder::new("wrap");
    let fifo = folder.fifo("pipe");
    for (name, before, args) in [
        ("file", 80, "-n 3"),
        ("file", 8000, "-n 3"),
        ("file", 8000, "-f -n 3"),
        ("pipe", 80, "-n 1"),
        ("pipe", 8000, "-n 3"),
    ] {
        let line = "x".repeat(before);
        let text = format!("1\n2\n3\n4\nshort\n{line}word\n6\n7\n8\n9\n10\n");
        if name == "file" {
            fs::write(folder.0.join(name), &text).unwrap();
        }
        let args = format!("{args} {name}");
        let mut more = More::start("a_match_in_a_long_line_is_shown", &folder.0, &args);
        if name == "pipe" {
            fs::write(&fifo, &text).unwrap();
        }
        more.until("--More--");
        more.send("/wor[d]\r");
        more.until("word\r\n");
        more.until("--More--");
        more.send("q");
        more.ends();
    }
}

#[test]
fn a_fifo_goes_on_where_it_was_left() {
    if is_more() {
        return;
    }
    let folder = Folder::new("kept");
    let fifo = folder.fifo("pipe");
    fs::write(folder.0.join("first"), "text\n").unwrap();
    let name = "a_fifo_goes_on_where_it_was_left";
    let mut more = More::start(name, &folder.0, "first pipe first");
    // This ends before more goes back to it, and nobody writes again.
    fs::write(&fifo, "one\ntwo\nthree\nfour\nfive\nsix\nseven\n").unwrap();
    more.until("(Next file: pipe)");
    more.send(" ");
    more.until("two\r\n");
    more.until("--More--");
    more.send(":p");
    more.until("(Next file: first)");
    more.send(":n");
    more.until("(Next file: pipe)");
    more.send(" ");
    more.until("three\r\n");
    more.send(" ");
    more.until("seven\r\n");
    // At its end it is not opened again either.
    more.until("(Next file: first)");
    more.send(":p");
    more.until("(Next file: pipe)");
    more.send(" ");
    more.until("(Next file: first)");
    more.send("q");
    more.ends();
}
