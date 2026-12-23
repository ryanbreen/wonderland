//! runsv, runsvdir, sv, svok, and svlogd working together, each as a link to
//! the multicall binary, as an installed system has them.
use std::{
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::{
        fs::{symlink, PermissionsExt},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

/// The reference loses a last line without its newline.
#[test]
fn a_log_keeps_an_unfinished_line() {
    let place = Place::new("unfinished");
    fs::create_dir(place.0.join("d")).unwrap();
    let mut child = place
        .command("svlogd")
        .arg("d")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"one\ntwo").unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(place.read("d/current"), "one\ntwo\n");
}

/// A directory of its own for one test, with the commands in bin/.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("bu-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("bin")).unwrap();
        for command in ["runsv", "runsvdir", "sv", "svok", "svlogd"] {
            symlink(env!("CARGO_BIN_EXE_bu"), root.join("bin").join(command)).unwrap();
        }
        Self(root)
    }
    fn command(&self, name: &str) -> Command {
        let mut path = self.0.join("bin").into_os_string();
        path.push(":/bin:/usr/bin");
        let mut cmd = Command::new(self.0.join("bin").join(name));
        cmd.env("PATH", path)
            .env_remove("SVDIR")
            .env_remove("SVWAIT")
            .current_dir(&self.0);
        cmd
    }
    fn run<S: AsRef<OsStr>>(&self, name: &str, args: &[S]) -> Output {
        self.command(name).args(args).output().unwrap()
    }
    /// The exit status and standard output, with each process ID as N.
    fn sv(&self, args: &[&str]) -> (i32, String) {
        let out = self.run("sv", args);
        assert!(out.stderr.is_empty(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        let mut shown = String::new();
        for (at, part) in text.split("(pid ").enumerate() {
            match at {
                0 => shown += part,
                _ => {
                    shown += &format!(
                        "(pid N{}",
                        part.trim_start_matches(|c: char| c.is_ascii_digit())
                    )
                }
            }
        }
        (out.status.code().unwrap(), shown)
    }
    fn start(&self, name: &str, args: &[&str]) -> Running {
        Running(
            self.command(name)
                .args(args)
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
    fn script(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path)).unwrap_or_default()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A server that is stopped with the test, even when it fails.
struct Running(Child);

impl Running {
    fn signal(&self, signal: i32) {
        bu_sys::process::kill(self.0.id() as i32, signal).unwrap();
    }
    fn code(&mut self) -> Option<i32> {
        self.0.wait().unwrap().code()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            // runsv and svlogd end their own children on TERM.
            self.signal(bu_sys::signal::SIGTERM);
            let until = Instant::now() + Duration::from_secs(3);
            while Instant::now() < until && matches!(self.0.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(15);
    while !check() {
        assert!(Instant::now() < until, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn supervised(place: &Place, service: &str) -> bool {
    place.run("svok", &[service]).status.success()
}

#[test]
fn a_service_with_a_log() {
    let place = Place::new("log");
    place.script("web/run", "echo started; exec sleep 30");
    place.script("web/finish", "echo finished \"$@\"");
    place.script("web/log/run", "exec cat >>../out");
    assert!(!supervised(&place, "web"));
    let mut runsv = place.start("runsv", &["web"]);
    eventually("the service starts", || {
        place.read("web/out") == "started\n"
    });
    assert!(supervised(&place, "web") && supervised(&place, "web/log"));

    let first = place.read("web/supervise/pid");
    let (code, text) = place.sv(&["status", "./web"]);
    assert_eq!(code, 0);
    assert!(
        text.starts_with("run: ./web: (pid N) ") && text.contains("; run: log: (pid N) "),
        "{text}"
    );

    // One runsv for each directory.
    let second = place.run("runsv", &["web"]);
    assert_eq!(second.status.code(), Some(111));
    let refused = "runsv web: fatal: unable to lock supervise/lock: temporary failure\n";
    assert_eq!(String::from_utf8(second.stderr).unwrap(), refused);

    let (code, text) = place.sv(&["restart", "./web"]);
    assert_eq!(
        (code, text.starts_with("ok: run: ./web: (pid N) ")),
        (0, true),
        "{text}"
    );
    assert_ne!(place.read("web/supervise/pid"), first);
    let (code, text) = place.sv(&["stop", "web/"]);
    assert_eq!(
        (code, text.starts_with("ok: down: web/: ")),
        (0, true),
        "{text}"
    );
    assert!(text.ends_with("s, normally up\n"), "{text}");
    assert_eq!(place.read("web/supervise/stat"), "down\n");
    assert_eq!(place.read("web/supervise/pid"), "");

    let (code, text) = place.sv(&["shutdown", "./web"]);
    assert_eq!((code, text.as_str()), (0, "ok: ./web: runsv not running\n"));
    assert_eq!(runsv.code(), Some(0));
    // The log service read everything before it ended.
    let end = "started\nfinished -1 15\n".repeat(2);
    assert_eq!(place.read("web/out"), end);
    let (code, text) = place.sv(&["up", "./web"]);
    assert_eq!(
        (code, text.as_str()),
        (1, "fail: ./web: runsv not running\n")
    );
}

#[test]
fn a_service_that_ignores_term() {
    let place = Place::new("stubborn");
    place.script(
        "s/run",
        "trap '' TERM; echo >up; while :; do sleep .1; done",
    );
    fs::write(place.0.join("s/down"), "").unwrap();
    let mut runsv = place.start("runsv", &["s"]);
    eventually("runsv is there", || supervised(&place, "s"));
    // The file down keeps it from starting on its own.
    let (_, text) = place.sv(&["status", "./s"]);
    assert_eq!(text.replace("1s", "0s"), "down: ./s: 0s\n");
    let (code, text) = place.sv(&["start", "./s"]);
    assert_eq!(
        (code, text.ends_with("s, normally down\n")),
        (0, true),
        "{text}"
    );
    eventually("the trap is set", || place.0.join("s/up").exists());
    let (code, text) = place.sv(&["-w", "1", "down", "./s"]);
    assert_eq!(code, 1);
    assert!(text.starts_with("timeout: run: ./s: (pid N) "), "{text}");
    assert!(
        text.ends_with("s, normally down, want down, got TERM\n"),
        "{text}"
    );
    let (code, text) = place.sv(&["-w", "1", "force-stop", "./s"]);
    assert_eq!(
        (code, text.starts_with("kill: run: ./s: ")),
        (1, true),
        "{text}"
    );
    eventually("it is killed", || {
        place.read("s/supervise/stat") == "down\n"
    });
    runsv.signal(bu_sys::signal::SIGTERM);
    assert_eq!(runsv.code(), Some(0));
}

#[test]
fn restarts_wait_and_hooks_replace_signals() {
    let place = Place::new("hooks");
    place.script("f/run", "echo run >>log; exit 5");
    place.script("f/finish", "echo finish \"$@\" >>log");
    let begun = Instant::now();
    let flapping = place.start("runsv", &["f"]);
    eventually("three runs", || {
        place.read("f/log").matches("run\n").count() == 3
    });
    assert!(begun.elapsed() >= Duration::from_secs(2));
    assert!(place
        .read("f/log")
        .starts_with("run\nfinish 5 0\nrun\nfinish 5 0\nrun\n"));
    drop(flapping);

    place.script(
        "h/run",
        "trap 'echo hup >>log' HUP; echo up >>log; while :; do sleep .05; done",
    );
    place.script("h/control/h", "echo control >>log; test -e keep");
    place.script("h/control/d", "echo down >>log");
    let _runsv = place.start("runsv", &["h"]);
    eventually("the trap is set", || place.read("h/log") == "up\n");
    // A hook that fails leaves the signal to runsv.
    assert_eq!(place.sv(&["hup", "./h"]), (0, String::new()));
    eventually("the signal", || place.read("h/log") == "up\ncontrol\nhup\n");
    fs::write(place.0.join("h/keep"), "").unwrap();
    place.sv(&["hup", "./h"]);
    let (code, _) = place.sv(&["stop", "./h"]);
    assert_eq!(code, 0);
    assert_eq!(place.read("h/log"), "up\ncontrol\nhup\ncontrol\ndown\n");
}

#[test]
fn a_directory_of_services() {
    let place = Place::new("dir");
    for name in ["all/a", "all/b", "all/.hidden", "else/c"] {
        place.script(&format!("{name}/run"), "exec sleep 30");
    }
    fs::write(place.0.join("all/file"), "").unwrap();
    symlink("../else/c", place.0.join("all/c")).unwrap();
    let mut dir = place.start("runsvdir", &["-P", "all"]);
    let up = |name: &str| supervised(&place, name);
    eventually("a, b, and c", || up("all/a") && up("all/b") && up("else/c"));
    assert!(!up("all/.hidden"));
    let status = place
        .command("sv")
        .env("SVDIR", "all")
        .args(["status", "a"])
        .output()
        .unwrap();
    assert!(status.stdout.starts_with(b"run: a: (pid "), "{status:?}");

    // A removed directory ends its runsv, and a new one gets its own.
    fs::rename(place.0.join("all/a"), place.0.join("moved")).unwrap();
    place.script("all/d/run", "exec sleep 30");
    eventually("a ends and d starts", || !up("moved") && up("all/d"));
    assert!(up("all/b"));
    dir.signal(bu_sys::signal::SIGHUP);
    assert_eq!(dir.code(), Some(111));
    eventually("every runsv ends", || {
        !up("all/b") && !up("else/c") && !up("all/d")
    });
}

#[cfg(target_os = "linux")]
#[test]
fn runsvdir_shows_its_log_to_ps() {
    let place = Place::new("title");
    place.script("all/a/run", "echo a message >&2; exec sleep 30");
    let title = "log: ".to_owned() + &".".repeat(40);
    let mut dir = place.start("runsvdir", &["all", &title]);
    eventually("the message", || {
        fs::read_dir("/proc").unwrap().flatten().any(|entry| {
            let line = fs::read(entry.path().join("cmdline")).unwrap_or_default();
            let line = String::from_utf8_lossy(&line);
            line.starts_with("runsvdir\0--log\0") && line.contains("a message")
        })
    });
    dir.signal(bu_sys::signal::SIGHUP);
    assert_eq!(dir.code(), Some(111));
}

/// The old files of a log directory, oldest first.
fn old(dir: &Path) -> Vec<PathBuf> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().as_encoded_bytes()[0] == b'@')
        .collect();
    names.sort();
    names
}

fn log(place: &Place, args: &[&str]) -> Running {
    let mut cmd = place.command("svlogd");
    Running(cmd.args(args).stdin(Stdio::piped()).spawn().unwrap())
}

#[test]
fn a_log_rotates_and_is_processed() {
    let place = Place::new("rotate");
    let dir = place.0.join("log");
    fs::create_dir(&dir).unwrap();
    // The state carries a count from one run of the processor to the next.
    let processor = "read n <&4; n=$((n+1)); echo $n >&5; echo part $n; cat";
    fs::write(dir.join("config"), format!("s30\nn2\n!{processor}\n")).unwrap();
    let mut svlogd = log(&place, &["-l", "10", "log"]);
    let mut input = svlogd.0.stdin.take().unwrap();
    for n in 1..=9 {
        writeln!(input, "line {n}").unwrap();
    }
    drop(input);
    assert_eq!(svlogd.code(), Some(0));
    // A file ends with the first line past 20 bytes, and the oldest is gone.
    let texts: Vec<_> = old(&dir)
        .iter()
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "part 2\nline 4\nline 5\nline 6\n",
            "part 3\nline 7\nline 8\nline 9\n"
        ]
    );
    assert_eq!(place.read("log/state"), "3\n");
    assert_eq!(place.read("log/current"), "");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&old(&dir)[0]), 0o744);
    assert_eq!(mode(&dir.join("current")), 0o744);
}

#[test]
fn a_log_answers_signals() {
    use bu_sys::signal::{SIGALRM, SIGHUP, SIGTERM};
    let place = Place::new("signals");
    let dir = place.0.join("log");
    fs::create_dir(&dir).unwrap();
    let mut svlogd = log(&place, &["log"]);
    let mut input = svlogd.0.stdin.take().unwrap();
    writeln!(input, "one").unwrap();
    eventually("the first line", || place.read("log/current") == "one\n");
    svlogd.signal(SIGALRM);
    eventually("rotation", || old(&dir).len() == 1);
    fs::write(dir.join("config"), "pnew: \n").unwrap();
    svlogd.signal(SIGHUP);
    // The prefix shows when the configuration is in use.
    eventually("the prefix", || {
        writeln!(input, "two").unwrap();
        place.read("log/current").ends_with("new: two\n")
    });
    write!(input, "partial").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    svlogd.signal(SIGTERM);
    let status = svlogd.0.wait().unwrap();
    assert_eq!((status.code(), status.signal()), (Some(0), None));
    assert!(place.read("log/current").ends_with("new: partial\n"));
    assert_eq!(fs::read_to_string(&old(&dir)[0]).unwrap(), "one\n");
}
