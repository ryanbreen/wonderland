//! Types the same keys into two programs, each in a terminal of its own, and compares their screens.
//!
//! `scripts/random-keys.py` starts it as root in a Linux container, writes sessions to its standard
//! input, and says for each difference whether the session goes on. Each side is alone: it has its
//! own process numbers, its own folder at /t, and its own programs at /k/bin.
//!
//! A step is over when its program has read the keys, all of its processes sleep, and nothing more
//! comes. The kernel tells all of this, so no step waits for a fixed time. Only screens that differ
//! get more time, since a program may still wait for a clock.
use bu_case::Step;
use bu_harness::screen;
use bu_sys::{
    mounting, namespace,
    terminal::{iflag, set_window_size, Winsize, TCSANOW},
};
use libvt::TermEmu;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufRead, Read, Write},
    os::fd::{AsFd, AsRawFd},
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const USER: u32 = 1000;
/// The longest time that a program may work on the keys of one step.
const LIMIT: Duration = Duration::from_secs(4);

fn bytes(hex: &str) -> Vec<u8> {
    let digit = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
    hex.as_bytes()
        .chunks_exact(2)
        .map(|p| digit(p[0]) << 4 | digit(p[1]))
        .collect()
}

fn words(line: &str) -> Vec<String> {
    line.split(' ')
        .map(|w| String::from_utf8_lossy(&bytes(w)).into_owned())
        .collect()
}

#[derive(Default)]
struct Session {
    /// The folder of the session, with `a`, `b`, and the programs of each at `a.bin` and `b.bin`.
    folder: String,
    command: Vec<String>,
    /// A second program, which starts in a terminal of its own at the step `second`.
    second: Vec<String>,
    env: Vec<(String, String)>,
    size: (u16, u16),
    input: Option<String>,
    /// How many milliseconds two screens may differ before that counts.
    patience: u64,
    /// Whether the screens after each step are written also when they are equal.
    shows: bool,
    steps: Vec<Action>,
}

enum Action {
    /// Keys, and for how long to wait when they end in an Escape, which only a clock tells apart.
    Keys(Vec<u8>, u64),
    /// A new size, and keys that the program gets once it knows that.
    Size(u16, u16, Vec<u8>),
    /// The next keys go to this terminal.
    Terminal(usize),
}

/// Process 1 of a side: mounts, starts the program when a line says so, and waits.
fn first_process(args: &[String]) -> io::Result<i32> {
    let (folder, input, commands) = (&args[0], &args[1], &args[2..]);
    namespace::unshare(namespace::NEWNS)?;
    let status = Command::new("/usr/bin/mount")
        .args(["--make-rprivate", "/"])
        .status()?;
    if !status.success() {
        return Err(io::Error::other("no mounts of its own"));
    }
    for (from, to) in [(folder.clone(), "/t"), (format!("{folder}.bin"), "/k/bin")] {
        let tree = mounting::copy_tree(OsStr::new(&from), true, true)?;
        mounting::attach_tree(tree.as_fd(), OsStr::new(to), true)?;
    }
    let proc = mounting::Context::new(OsStr::new("proc"))?;
    proc.create()?;
    mounting::attach_tree(proc.mount()?.as_fd(), OsStr::new("/proc"), true)?;
    let start = |n: usize, line: &[String]| -> io::Result<std::process::Child> {
        // Standard output and standard error of this process are the two terminals.
        let terminal = match n {
            0 => io::stdout().as_fd().try_clone_to_owned()?,
            _ => io::stderr().as_fd().try_clone_to_owned()?,
        };
        let mut cmd = Command::new(&line[0]);
        cmd.args(&line[1..])
            .current_dir("/t")
            .stdin(terminal.try_clone()?)
            .stdout(terminal.try_clone()?)
            .stderr(terminal);
        if n == 0 && !input.is_empty() {
            let (mut from, to) = (File::open(input)?, io::pipe()?);
            cmd.stdin(to.0);
            std::thread::spawn(move || io::copy(&mut from, &mut &to.1));
        }
        cmd.uid(USER).gid(USER);
        bu_sys::prepare_case_child(&mut cmd, &[(bu_sys::Resource::AddressSpace, 512 << 20)]);
        bu_sys::launch::controlling_stdout(&mut cmd);
        cmd.spawn()
    };
    let mut programs = commands.split(|a| a == "--");
    let mut first = start(0, programs.next().unwrap_or_default())?;
    std::thread::scope(|threads| -> io::Result<i32> {
        if let Some(second) = programs.next() {
            // The second program waits for a byte.
            threads.spawn(|| io::stdin().read_exact(&mut [0]).map(|()| start(1, second)));
        }
        let status = first.wait()?;
        std::process::exit(status.code().unwrap_or(128 + status.signal().unwrap_or(0)))
    })
}

struct Terminal {
    master: File,
    slave: File,
    screen: TermEmu,
    sent: Instant,
    last: Instant,
}

impl Terminal {
    fn new((rows, cols): (u16, u16)) -> io::Result<Self> {
        let (master, slave) = bu_sys::process::terminal_pair()?;
        let mut t = bu_sys::terminal_attributes(slave.as_fd())?;
        // As the login program of a terminal window leaves it: UTF-8, and Backspace is 0x7f.
        // Ctrl-S is a key like the others, and does not stop the screen.
        t.c_iflag = (t.c_iflag | 0x4000) & !iflag::IXON;
        bu_sys::set_terminal_attributes(slave.as_fd(), TCSANOW, &t)?;
        bu_sys::nonblocking(master.as_fd())?;
        let now = Instant::now();
        let mut t = Self {
            master,
            slave,
            screen: TermEmu::new_wide(cols.into(), rows.into()),
            sent: now,
            last: now,
        };
        t.resize(rows, cols)?;
        Ok(t)
    }

    fn resize(&mut self, rows: u16, cols: u16) -> io::Result<()> {
        let size = Winsize {
            ws_row: rows,
            ws_col: cols,
            ..Winsize::default()
        };
        set_window_size(self.master.as_fd(), &size)?;
        self.screen.resize(cols.into(), rows.into());
        Ok(())
    }

    /// Take what came. Whether anything did.
    fn read(&mut self) -> bool {
        let mut buffer = [0; 16384];
        let mut any = false;
        while let Ok(n @ 1..) = self.master.read(&mut buffer) {
            self.screen.feed(&buffer[..n]);
            any = true;
        }
        if any {
            self.last = Instant::now();
        }
        if !self.screen.replies.is_empty() {
            let _ = self.master.write(self.screen.replies.make_contiguous());
            self.screen.replies.clear();
        }
        any
    }

    /// Whether the program has keys that it has not read.
    fn waits(&self) -> bool {
        bu_sys::procctl::unread_bytes(self.slave.as_raw_fd()).is_ok_and(|n| n > 0)
    }

    fn show(&self) -> String {
        let step = Step::Screen {
            colors: true,
            ink: true,
        };
        screen::step(&self.screen, &step)
    }
}

struct Side {
    child: Child,
    terminals: Vec<Terminal>,
    status: Option<i32>,
    mark: (u64, u64),
    since: Instant,
}

impl Side {
    fn start(session: &Session, name: &str) -> io::Result<Self> {
        let mut terminals = vec![Terminal::new(session.size)?];
        if !session.second.is_empty() {
            terminals.push(Terminal::new(session.size)?);
        }
        let mut cmd = Command::new("/usr/bin/unshare");
        cmd.args(["-p", "-f"])
            .arg(std::env::current_exe()?)
            .args(["__first", &format!("{}/{name}", session.folder)])
            .arg(session.input.as_deref().unwrap_or(""))
            .args(&session.command);
        if !session.second.is_empty() {
            cmd.arg("--").args(&session.second);
        }
        cmd.env_clear()
            .envs(session.env.iter().map(|(k, v)| (k, v)));
        cmd.stdin(Stdio::piped())
            .stdout(terminals[0].slave.try_clone()?)
            .stderr(terminals[terminals.len() - 1].slave.try_clone()?);
        let now = Instant::now();
        Ok(Self {
            child: cmd.spawn()?,
            terminals,
            status: None,
            mark: (0, 0),
            since: now,
        })
    }

    /// The processes of this side: whether one of them works, and how long all of them have.
    fn work(&self) -> (bool, (u64, u64)) {
        fn walk(pid: u32, depth: u8, busy: &mut bool, sum: &mut (u64, u64)) {
            let read = |name: &str| fs::read_to_string(format!("/proc/{pid}/{name}"));
            let Ok(stat) = read("stat") else { return };
            let state = stat.rsplit(") ").next().and_then(|s| s.bytes().next());
            *busy |= matches!(state, Some(b'R' | b'D'));
            sum.1 += u64::from(pid);
            if let Ok(text) = read("schedstat") {
                sum.0 += text
                    .split_whitespace()
                    .filter_map(|n| n.parse::<u64>().ok())
                    .fold(0, u64::wrapping_add);
            }
            if depth < 12 {
                for child in read(&format!("task/{pid}/children"))
                    .unwrap_or_default()
                    .split_whitespace()
                {
                    walk(child.parse().unwrap_or(0), depth + 1, busy, sum);
                }
            }
        }
        let (mut busy, mut sum) = (false, (0, 0));
        walk(self.child.id(), 0, &mut busy, &mut sum);
        (busy, sum)
    }

    /// Look once. Whether nothing has happened since the last look, which was a moment ago.
    fn quiet(&mut self) -> bool {
        let mut came = false;
        for t in &mut self.terminals {
            came |= t.read();
        }
        if self.status.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.status = Some(status.code().unwrap_or(-1));
                for t in &mut self.terminals {
                    t.read();
                }
            }
        }
        if self.status.is_some() {
            return true;
        }
        let (busy, mark) = self.work();
        let same =
            !came && !busy && mark == self.mark && !self.terminals.iter().any(Terminal::waits);
        self.mark = mark;
        if !same {
            self.since = Instant::now();
        }
        same
    }

    fn end(mut self) {
        if let Ok(text) =
            fs::read_to_string(format!("/proc/{0}/task/{0}/children", self.child.id()))
        {
            for pid in text.split_whitespace().filter_map(|p| p.parse().ok()) {
                let _ = bu_sys::process::kill(pid, 9);
            }
        }
        if self.status.is_none() {
            let _ = self.child.wait();
        }
    }
}

/// Wait until both sides stand still. False if one of them never does.
fn settle(sides: &mut [Side; 2], least: Duration) -> bool {
    let start = Instant::now();
    let before = [sides[0].mark, sides[1].mark];
    loop {
        let mut still = true;
        for (side, before) in sides.iter_mut().zip(before) {
            let quiet = side.quiet();
            // A program that has not even begun gets a moment for it.
            still &= side.status.is_some()
                || quiet
                    && side.since.elapsed() >= Duration::from_micros(1500)
                    && (side.mark != before || start.elapsed() > Duration::from_millis(12));
        }
        if still && start.elapsed() >= least {
            return true;
        }
        if start.elapsed() > LIMIT {
            return false;
        }
        std::thread::sleep(Duration::from_micros(700));
    }
}

fn run(session: &Session, answers: &mut impl FnMut() -> String) -> io::Result<()> {
    let mut sides = [Side::start(session, "a")?, Side::start(session, "b")?];
    let out = io::stdout();
    let mut at = 0;
    let begin = Instant::now();
    while begin.elapsed() < LIMIT
        && sides.iter_mut().any(|s| {
            !s.terminals[0].read()
                && s.terminals[0].last == s.terminals[0].sent
                && s.child.try_wait().is_ok_and(|s| s.is_none())
        })
    {
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut step = 0;
    let mut least = Duration::ZERO;
    let result = loop {
        // The screens, when they stand still. Until they are equal, ask again after a while.
        let mut asked = false;
        let begin = Instant::now();
        let (stop, shown) = loop {
            let still = settle(&mut sides, least);
            let show = [sides[0].terminals[at].show(), sides[1].terminals[at].show()];
            let ended = [sides[0].status, sides[1].status];
            if show[0] == show[1] && ended == [None, None] && still {
                break (false, false);
            }
            if show[0] == show[1] && ended[0].is_some() && ended[1].is_some() {
                break (true, false);
            }
            let last = begin.elapsed() > Duration::from_millis(session.patience);
            if !asked || last {
                asked = true;
                let mut out = out.lock();
                writeln!(out, "differs {step} {} {still} {ended:?}", u8::from(last))?;
                for s in &show {
                    writeln!(out, "{}", s.lines().count())?;
                    out.write_all(s.as_bytes())?;
                }
                out.flush()?;
                match answers().as_str() {
                    "go" => break (ended != [None, None], false),
                    "stop" => break (true, true),
                    _ => (),
                }
                if last {
                    break (true, true);
                }
            }
            std::thread::sleep(Duration::from_millis(4));
        };
        if step > 0 {
            let time = |s: &Side| {
                let t = &s.terminals[at];
                t.last.saturating_duration_since(t.sent).as_micros() / 100
            };
            let (a, b) = (time(&sides[0]), time(&sides[1]));
            if a > 300 && a > 2 * b && !asked {
                writeln!(out.lock(), "slow {step} {a} {b}")?;
            }
        }
        if session.shows {
            let mut out = out.lock();
            writeln!(out, "shown {step}")?;
            for side in &sides {
                let s = side.terminals[at].show();
                writeln!(out, "{}", s.lines().count())?;
                out.write_all(s.as_bytes())?;
            }
        }
        if stop || step == session.steps.len() {
            break shown;
        }
        least = Duration::ZERO;
        let action = &session.steps[step];
        step += 1;
        for side in &mut sides {
            match action {
                Action::Keys(keys, rest) => {
                    let t = &mut side.terminals[at];
                    t.sent = Instant::now();
                    t.last = t.sent;
                    let mut keys = &keys[..];
                    while let Ok(n @ 1..) = t.master.write(keys) {
                        keys = &keys[n..];
                    }
                    least = Duration::from_millis(*rest);
                }
                Action::Size(rows, cols, _) => {
                    let t = &mut side.terminals[at];
                    t.sent = Instant::now();
                    t.last = t.sent;
                    t.resize(*rows, *cols)?;
                }
                Action::Terminal(n) => {
                    at = *n;
                    if let (1, Some(mut pipe)) = (*n, side.child.stdin.take()) {
                        pipe.write_all(b"\n")?;
                    }
                }
            }
        }
        if let Action::Size(_, _, keys) = action {
            if !keys.is_empty() {
                settle(&mut sides, least);
                for side in &mut sides {
                    side.terminals[at].master.write_all(keys)?;
                }
            }
        }
    };
    let status = [sides[0].status, sides[1].status];
    for side in sides {
        side.end();
    }
    let mut out = out.lock();
    writeln!(out, "done {step} {} {status:?}", u8::from(result))?;
    out.flush()
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "__first") {
        std::process::exit(first_process(&args[1..])?);
    }
    let mut lines = io::stdin().lock().lines();
    let mut session = Session::default();
    while let Some(line) = lines.next() {
        let line = line?;
        let (word, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let numbers: Vec<u64> = rest.split(' ').filter_map(|n| n.parse().ok()).collect();
        match word {
            "folder" => session.folder = rest.into(),
            "command" => session.command = words(rest),
            "second" => session.second = words(rest),
            "env" => {
                if let [k, v] = &words(rest)[..] {
                    session.env.push((k.clone(), v.clone()));
                }
            }
            "input" => session.input = Some(rest.into()),
            "patience" => session.patience = numbers[0],
            "show" => session.shows = true,
            "start" => session.size = (numbers[0] as u16, numbers[1] as u16),
            "keys" => {
                let (rest, keys) = rest.split_once(' ').unwrap_or((rest, ""));
                session
                    .steps
                    .push(Action::Keys(bytes(keys), rest.parse().unwrap_or(0)));
            }
            "size" => {
                let keys = rest.split(' ').nth(2).unwrap_or_default();
                let (rows, cols) = (numbers[0] as u16, numbers[1] as u16);
                session.steps.push(Action::Size(rows, cols, bytes(keys)));
            }
            "terminal" => session.steps.push(Action::Terminal(numbers[0] as usize)),
            _ => {
                run(&session, &mut || {
                    lines.next().and_then(Result::ok).unwrap_or_default()
                })?;
                session = Session::default();
            }
        }
    }
    Ok(())
}
