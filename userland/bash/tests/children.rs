//! How the shell waits for its children, which the suite cannot show: a stop that comes just
//! as a program starts, children that the shell did not start, and a connection that ends.
use bu_sys::{launch, process, screen, shell, signal};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::AsFd,
        unix::process::{CommandExt, ExitStatusExt},
    },
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const BASH: &str = env!("CARGO_BIN_EXE_bash");

/// A stop that reaches a program just before it begins must also reach the shell. While the
/// shell waited in the kernel for that, one of four tries hung on Linux.
#[test]
fn a_stop_reaches_a_shell_that_starts_programs() {
    for turn in 0..40u64 {
        let mut child = Command::new(BASH)
            .args(["-c", "while :; do /bin/sleep 0; done"])
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        sleep(Duration::from_micros(20_000 + turn * 137));
        signal::kill(-pid, signal::SIGTSTP).unwrap();
        let limit = Instant::now() + Duration::from_secs(10);
        let stopped = loop {
            if let Some((_, status)) = shell::wait(pid, false, true).unwrap() {
                break status.stopped_signal() == Some(signal::SIGTSTP);
            }
            if Instant::now() > limit {
                break false;
            }
            sleep(Duration::from_millis(1));
        };
        signal::kill(-pid, signal::SIGKILL).unwrap();
        child.wait().unwrap();
        assert!(stopped, "try {turn}");
    }
}

/// A signal for the shell alone, which has an action for it, does not end the program or the
/// subshell that starts just then.
#[test]
fn a_signal_for_the_shell_spares_its_children() {
    let script = "trap : HUP; echo; for i in {1..300}; do
        /bin/sleep 0 || exit 3; (exit 5); (($? == 5)) || exit 4; done";
    let mut child = Command::new(BASH)
        .args(["-c", script])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // The trap is there after this.
    let mut output = child.stdout.take().unwrap();
    output.read_exact(&mut [0]).unwrap();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        signal::kill(child.id() as i32, signal::SIGHUP).unwrap();
        sleep(Duration::from_micros(50));
    };
    assert_eq!(status.code(), Some(0), "{status}");
}

/// Each child runs the trap for CHLD once, also one that ends while the shell still starts the
/// pipeline, or before the shell leaves the last command of it. Debian's can lose the first.
#[test]
fn every_end_in_a_pipeline_counts() {
    let long = [":"; 20].join(" | ");
    let script = format!(
        "shopt -s lastpipe; n=0; trap '((n++))' CHLD; {long} & wait; echo $n
        n=0; f() {{ : | {{ sleep 0.2; return; }}; }}; f; wait; echo $n"
    );
    let output = Command::new(BASH).args(["-c", &script]).output().unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "20\n2\n");
}

/// The first process of a container gets the orphans of all others, and a program whose place
/// the shell took can have had children. The shell collects both, and leaves no zombie.
#[test]
fn children_of_others_leave_no_zombie() {
    let script = "sleep 0.1 & exec \"$0\" -c 'sleep 1; ps -A -o ppid= -o stat=; echo own $$'";
    let output = Command::new(BASH)
        .args(["-c", script, BASH])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let own = text
        .lines()
        .last()
        .and_then(|line| line.strip_prefix("own "))
        .unwrap();
    let zombie = |line: &&str| {
        let mut words = line.split_whitespace();
        words.next() == Some(own) && words.next().is_some_and(|state| state.starts_with('Z'))
    };
    assert_eq!(text.lines().filter(zombie).count(), 0, "{text}");
}

/// A shell at a terminal.
struct Typed {
    shell: Child,
    terminal: File,
    /// What it wrote after the text that `until` found last.
    text: String,
}

impl Typed {
    fn start() -> Self {
        let (keyboard, terminal) = process::terminal_pair().unwrap();
        let mut command = Command::new(BASH);
        command.args(["--noprofile", "--norc", "-i"]).envs([
            ("PS1", "ready> "),
            ("TERM", "dumb"),
            ("HISTFILE", "/dev/null"),
        ]);
        launch::give_terminal(&mut command, terminal, [true; 3]).unwrap();
        launch::new_session(&mut command, false);
        launch::controlling_stdout(&mut command);
        let mut typed = Self {
            shell: command.spawn().unwrap(),
            terminal: keyboard,
            text: String::new(),
        };
        typed.until("ready> ");
        typed
    }

    fn keys(&mut self, keys: &str) {
        self.terminal.write_all(keys.as_bytes()).unwrap();
    }

    fn until(&mut self, wanted: &str) {
        let limit = Instant::now() + Duration::from_secs(10);
        while !self.text.contains(wanted) {
            let rest = limit.saturating_duration_since(Instant::now());
            if !screen::poll_input(Some(self.terminal.as_fd()), rest).unwrap() {
                panic!("no {wanted:?} in {:?}", self.text);
            }
            let mut part = [0; 4096];
            let count = self.terminal.read(&mut part).unwrap();
            self.text += &String::from_utf8_lossy(&part[..count]);
        }
        self.text = self
            .text
            .split_off(self.text.find(wanted).unwrap() + wanted.len());
    }
}

/// A connection that ends while the shell waits at its prompt ends the shell and its jobs, as
/// one does that ends while a program runs.
#[test]
fn a_cut_connection_ends_the_jobs() {
    let name = std::env::temp_dir().join(format!("cut-{}", std::process::id()));
    for keys in ["", "set +o emacs; "] {
        let mut typed = Typed::start();
        let name = name.display();
        typed.keys(&format!(
            "{keys}(trap 'echo end > {name}; exit' HUP; echo on; while :; do sleep 0.1; done) &\r"
        ));
        typed.until("on\r\n");
        typed.keys("echo $((6 * 7))\r");
        typed.until("42\r\n");
        typed.until("ready> ");
        let Typed {
            mut shell,
            terminal,
            ..
        } = typed;
        drop(terminal);
        assert_eq!(shell.wait().unwrap().signal(), Some(signal::SIGHUP));
        let limit = Instant::now() + Duration::from_secs(10);
        while fs::read_to_string(name.to_string()).unwrap_or_default() != "end\n" {
            assert!(Instant::now() < limit, "the job goes on");
            sleep(Duration::from_millis(10));
        }
        fs::remove_file(name.to_string()).unwrap();
    }
}

/// An action for HUP runs when the connection ends at a prompt only if EXIT has one too, as in
/// Debian's bash and dash.
#[test]
fn a_cut_connection_runs_an_action_before_that_for_exit() {
    let name = std::env::temp_dir().join(format!("acted-{}", std::process::id()));
    let name = name.display().to_string();
    for (exit, expected) in [("", ""), ("trap 'echo exit >> $f' EXIT", "hup\nexit\n")] {
        let mut typed = Typed::start();
        typed.keys(&format!("f={name}; trap 'echo hup >> $f' HUP; {exit}\r"));
        typed.until("ready> ");
        let Typed {
            mut shell,
            terminal,
            ..
        } = typed;
        drop(terminal);
        assert_eq!(shell.wait().unwrap().code(), Some(0));
        let found = fs::read_to_string(&name).unwrap_or_default();
        assert_eq!(found, expected, "{exit}");
    }
    fs::remove_file(&name).unwrap();
}

/// The states of the children of a process, as ps shows them.
fn children_of(pid: &str) -> Vec<String> {
    let list = Command::new("ps")
        .args(["-A", "-o", "ppid=", "-o", "stat="])
        .output()
        .unwrap();
    let list = String::from_utf8(list.stdout).unwrap();
    let own = list.lines().filter_map(|line| {
        let (parent, state) = line.trim().split_once(char::is_whitespace)?;
        (parent == pid).then(|| state.trim().to_owned())
    });
    own.collect()
}

/// Ctrl-Z that comes while the shell still sets a job up stops each process of the job, and
/// the shell can read the terminal afterwards. Debian's loses the key.
#[test]
fn a_stop_typed_at_once_reaches_the_job() {
    let mut typed = Typed::start();
    let shell = typed.shell.id().to_string();
    for _ in 0..20 {
        typed.keys("{ read x; } | read y\r");
        typed.until("\n");
        typed.keys("\x1a");
        typed.until("Stopped");
        typed.until("ready> ");
        // The first process that stops suspends the job. The other one has the signal too, and
        // stops when it runs next.
        let limit = Instant::now() + Duration::from_secs(10);
        loop {
            let job = children_of(&shell);
            assert!(job.len() == 2 && Instant::now() < limit, "{job:?}");
            if job.iter().all(|state| state.starts_with('T')) {
                break;
            }
            sleep(Duration::from_millis(5));
        }
        typed.keys("kill -9 %1; wait; jobs; echo $((6 * 7))\r");
        typed.until("42\r\n");
        typed.until("ready> ");
    }
    // Without the editor, the news comes at once, also when an action has looked at the jobs.
    typed.keys("set +o emacs -b; trap : CHLD; sleep 0.3 &\r");
    typed.until("Done");
    typed.keys("exit 0\r");
    // On macOS a process does not end before somebody has read what it wrote.
    typed.until("exit\r\n");
    assert!(typed.shell.wait().unwrap().success());
}

/// The terminal forgets the keys before Ctrl-C, also one that it has just told the shell of.
/// The shell then sees Ctrl-C at once, and not with the next key.
#[test]
fn ctrl_c_right_after_a_key_shows_at_once() {
    let mut typed = Typed::start();
    for turn in 0..200 {
        typed.keys("a");
        // A sleep is too long for this.
        let start = Instant::now();
        while start.elapsed() < Duration::from_nanos(turn * 500) {}
        typed.keys("\x03");
        typed.until("ready> ");
    }
    typed.keys("exit 0\r");
    typed.until("exit\r\n");
    assert!(typed.shell.wait().unwrap().success());
}

/// Commands come also from input that another program left so that a read with nothing there
/// fails.
#[test]
fn commands_come_from_input_that_does_not_wait() {
    let (input, mut commands) = std::io::pipe().unwrap();
    bu_sys::nonblocking(std::os::fd::AsFd::as_fd(&input)).unwrap();
    let mut child = Command::new(BASH)
        .stdin(input)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    commands.write_all(b"echo one; ec").unwrap();
    sleep(Duration::from_millis(100));
    commands.write_all(b"ho two\nexit 3\n").unwrap();
    let mut output = String::new();
    let mut shown = child.stdout.take().unwrap();
    std::io::Read::read_to_string(&mut shown, &mut output).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(3), "{output}");
    assert_eq!(output, "one\ntwo\n");
}
