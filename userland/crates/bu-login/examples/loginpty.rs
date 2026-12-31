//! What has to hold of a session of login(1) on a terminal, with a login on a real pseudoterminal.
//! It runs as root on Linux and Breenix, in a container or a guest, because it logs somebody in:
//!
//! loginpty LOGIN USER      USER has a shell with job control, and no other session
//!
//! On macOS login refuses, and this checks that.
#![forbid(unsafe_code)]
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    launch, process, shell,
    signal::{kill, SIGHUP, SIGINT, SIGKILL, SIGQUIT, SIGTERM, SIGTSTP},
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
    path::Path,
    process::{Child, Command, ExitCode, ExitStatus},
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(15);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// A login that leads the session of a new terminal, as getty(8) and telnetd(8) start it.
struct Session {
    login: Child,
    /// The end of the terminal's other side, until the line hangs up.
    line: Option<File>,
    /// Keeps the terminal's number from being another's.
    slave: File,
    said: Vec<u8>,
    marks: u32,
}
impl Session {
    fn begin(login: &str, user: &str) -> Result<Self> {
        let (line, slave) = process::terminal_pair()?;
        let mut command = Command::new(login);
        command.args(["-f", user]).env_clear().env("PATH", "/usr/bin:/bin").env("TERM", "dumb");
        command.stdin(slave.try_clone()?).stdout(slave.try_clone()?).stderr(slave.try_clone()?);
        launch::new_session(&mut command, false);
        launch::controlling_stdout(&mut command);
        let login = command.spawn()?;
        let mut session = Self { login, line: Some(line), slave, said: Vec::new(), marks: 0 };
        // A shell that begins can throw away what was typed before.
        for _ in 0..10 {
            session.type_in("echo \"<\"0\">\"\n")?;
            if session.wait_for("<0>", Duration::from_secs(1)).is_ok() {
                return Ok(session);
            }
        }
        Err(format!("no shell in {:?}", String::from_utf8_lossy(&session.said)).into())
    }
    fn line(&mut self) -> Result<&mut File> {
        self.line.as_mut().ok_or_else(|| "the line has hung up".into())
    }
    fn type_in(&mut self, keys: &str) -> Result<()> {
        Ok(self.line()?.write_all(keys.as_bytes())?)
    }
    /// Read until the terminal has shown this, and return what came before it.
    fn wait(&mut self, text: &str) -> Result<String> {
        self.wait_for(text, LIMIT)
    }
    fn wait_for(&mut self, text: &str, limit: Duration) -> Result<String> {
        let end = Instant::now() + limit;
        loop {
            if let Some(at) = self.said.windows(text.len()).position(|part| part == text.as_bytes()) {
                let rest = self.said.split_off(at + text.len());
                let before = std::mem::replace(&mut self.said, rest);
                return Ok(String::from_utf8_lossy(&before[..at]).into_owned());
            }
            let left = end.saturating_duration_since(Instant::now());
            let line = self.line()?;
            if wait_ready(&mut [Ready::new(line.as_fd(), true, false)], Some(left))? == 0 {
                return Err(format!("no {text:?} in {:?}", String::from_utf8_lossy(&self.said)).into());
            }
            let mut part = [0; 4096];
            let count = line.read(&mut part)?;
            self.said.extend(&part[..count]);
        }
    }
    /// Run a command in the shell, and return what it prints. The echo of it has other marks.
    fn run(&mut self, command: &str) -> Result<String> {
        self.marks += 1;
        let mark = self.marks;
        self.type_in(&format!("echo \"<\"{mark}\">\"; {command}; echo \"<\"/{mark}\">\"\n"))?;
        self.wait(&format!("<{mark}>"))?;
        Ok(self.wait(&format!("</{mark}>"))?.trim().to_owned())
    }
    fn ended(&mut self) -> Result<ExitStatus> {
        let end = Instant::now() + LIMIT;
        while Instant::now() < end {
            if let Some(status) = self.login.try_wait()? {
                return Ok(status);
            }
            // A full terminal keeps the shell from its end.
            if let Some(line) = &mut self.line {
                if wait_ready(&mut [Ready::new(line.as_fd(), true, false)], Some(Duration::from_millis(20)))? > 0 {
                    let _ = line.read(&mut [0; 4096]);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err("login does not end".into())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if matches!(self.login.try_wait(), Ok(None)) {
            let _ = kill(self.login.id() as i32, SIGKILL);
            let _ = self.login.wait();
        }
    }
}

fn check(good: bool, what: &str, found: impl std::fmt::Debug) -> Result<()> {
    match good {
        true => Ok(()),
        false => Err(format!("{what}: {found:?}").into()),
    }
}
/// The numbers of a process: its own, its group, its session, and the group in front.
fn ids(session: &mut Session, process: &str) -> Result<Vec<i32>> {
    let text = session.run(&format!("ps -o pid= -o pgid= -o sid= -o tpgid= -p {process}"))?;
    let ids = text.split_whitespace().map(str::parse).collect::<std::result::Result<Vec<_>, _>>();
    ids.map_err(|_| format!("ps says {text:?}").into())
}
fn is_there(pid: i32) -> bool {
    // One that has ended and has nobody to wait for it is a zombie, which has no session.
    kill(pid, 0).is_ok() && shell::session_of(pid).is_ok()
}
fn gone(pid: i32) -> bool {
    let end = Instant::now() + LIMIT;
    while is_there(pid) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    !is_there(pid)
}

/// The shell leads its session, has the terminal, and gets the keys for its jobs. login gets none.
fn keys(login: &str, user: &str) -> Result<()> {
    let mut s = Session::begin(login, user)?;
    let own = s.login.id() as i32;
    let ids_of_shell = ids(&mut s, "$$")?;
    let [pid, group, session, _] = ids_of_shell[..] else {
        return Err(format!("{ids_of_shell:?}").into());
    };
    check(pid == group && pid == session && pid != own, "the shell leads its session", ids_of_shell)?;
    check(shell::session_of(own)? == own, "login has its own", own)?;
    let tty = s.run("tty")?;
    check(s.run("sh -c 'echo here > /dev/tty'")? == "here", "the terminal is the controlling one", &tty)?;
    let about = s.slave.metadata()?;
    let id: u32 = s.run("id -u")?.parse()?;
    check(about.uid() == id && about.mode() & 0o007 == 0, "the terminal is the user's", (about.uid(), about.mode()))?;
    s.type_in("sleep 41\n")?;
    std::thread::sleep(Duration::from_millis(500));
    s.type_in("\x1a")?;
    let jobs = s.run("jobs")?;
    check(jobs.contains("topped") && jobs.contains("sleep 41"), "Control-Z stops the job", jobs)?;
    s.type_in("fg\n")?;
    std::thread::sleep(Duration::from_millis(500));
    s.type_in("\x03")?;
    s.type_in("status=$?\n")?;
    let status = s.run("echo $status; jobs")?;
    check(status == "130", "Control-C ends it", status)?;
    for signal in [SIGINT, SIGQUIT, SIGTSTP] {
        kill(own, signal)?;
    }
    check(s.run("echo on")? == "on" && s.login.try_wait()?.is_none(), "login goes on", ())?;
    s.type_in("exit 3\n")?;
    let status = s.ended()?;
    check(status.success(), "login ends with 0", status)?;
    check(gone(pid), "the shell is gone", pid)
}

/// A job that the shell ends with, as its number shows.
const JOB: &str = "sh -c 'echo \"<\"job $$\">\"; exec sleep 42'";

/// The hang-up, or a signal for login, ends the shell and what it runs, and login closes the session.
/// Of a program that takes no notice of the hang-up, only the shell has to end.
fn end(login: &str, user: &str, signal: Option<i32>, runs: &str) -> Result<()> {
    let mut s = Session::begin(login, user)?;
    let folder = s.run("echo $XDG_RUNTIME_DIR")?;
    let line = s.run("tty")?;
    let line = line.trim_start_matches("/dev/").as_bytes().to_vec();
    let active = || -> Result<bool> {
        let rows = bu_utmp::read(&fs::read("/run/utmp")?)?;
        Ok(rows.iter().any(|row| row.active() && row.line == line))
    };
    check(active()?, "the session is in utmp", ())?;
    check(folder.is_empty() || Path::new(&folder).is_dir(), "the folder of the session is there", &folder)?;
    let shell_id: i32 = s.run("echo $$")?.parse()?;
    s.type_in(&format!("{runs}\n"))?;
    let job = if runs == JOB {
        s.wait("<job ")?;
        s.wait(">")?.parse()?
    } else {
        std::thread::sleep(Duration::from_secs(1));
        shell_id
    };
    match signal {
        Some(signal) => kill(s.login.id() as i32, signal)?,
        None => s.line = None,
    }
    let status = s.ended()?;
    check(status.success(), "login ends with 0", status)?;
    check(gone(shell_id) && gone(job), "the shell and its job are gone", (shell_id, job))?;
    check(!active()?, "the end of the session is in utmp", ())?;
    check(folder.is_empty() || !Path::new(&folder).exists(), "the folder of the session is gone", folder)
}

fn refuses(login: &str) -> Result<()> {
    let (_line, slave) = process::terminal_pair()?;
    let done = Command::new(login).args(["-f", "root"]).stdin(slave).output()?;
    check(done.status.code() == Some(1) && !done.stderr.is_empty(), "login refuses", done)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [login, user] = &args[..] else {
        bu_sys::eprintln!("usage: loginpty LOGIN USER");
        return ExitCode::from(2);
    };
    let cases: &[(&str, &dyn Fn() -> Result<()>)] = if cfg!(target_os = "macos") {
        &[("refuses", &|| refuses(login))]
    } else {
        &[
            ("keys", &|| keys(login, user)),
            ("hang-up", &|| end(login, user, None, JOB)),
            ("hang-up at the prompt", &|| end(login, user, None, "")),
            ("hang-up, and a shell that ignores it", &|| end(login, user, None, "trap '' HUP; sleep 42")),
            ("hang-up, and nohup", &|| end(login, user, None, "exec nohup sleep 42")),
            ("SIGTERM", &|| end(login, user, Some(SIGTERM), JOB)),
            ("SIGHUP", &|| end(login, user, Some(SIGHUP), JOB)),
        ]
    };
    let mut wrong = 0;
    for (name, case) in cases {
        match case() {
            Ok(()) => bu_sys::println!("ok    {name}"),
            Err(why) => {
                wrong += 1;
                bu_sys::println!("WRONG {name}: {why}");
            }
        }
    }
    let _ = io::stdout().flush();
    bu_sys::println!("{} of {}", cases.len() - wrong, cases.len());
    if wrong == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
