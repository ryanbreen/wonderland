//! How the shell waits for its children, which the suite cannot show: a stop that comes just
//! as a program starts, and children that the shell did not start.
use bu_sys::{launch, process, shell, signal};
use std::{
    io::{Read, Write},
    os::unix::process::{CommandExt, ExitStatusExt},
    process::Command,
    sync::mpsc,
    thread::{self, sleep},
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

/// Ctrl-Z that comes while the shell still sets a job up stops each process of the job, and
/// the shell can read the terminal afterwards. Debian's loses the key.
#[test]
fn a_stop_typed_at_once_reaches_the_job() {
    let (mut keyboard, terminal) = process::terminal_pair().unwrap();
    let mut screen = keyboard.try_clone().unwrap();
    let mut command = Command::new(BASH);
    command.args(["--noprofile", "--norc", "-i"]).envs([
        ("PS1", "ready> "),
        ("TERM", "dumb"),
        ("HISTFILE", "/dev/null"),
    ]);
    launch::give_terminal(&mut command, terminal, [true; 3]).unwrap();
    launch::new_session(&mut command, false);
    launch::controlling_stdout(&mut command);
    let mut child = command.spawn().unwrap();
    drop(command);
    let (parts, shown) = mpsc::channel();
    thread::spawn(move || {
        let mut part = [0; 4096];
        while let Ok(count @ 1..) = screen.read(&mut part) {
            let text = String::from_utf8_lossy(&part[..count]).into_owned();
            if parts.send(text).is_err() {
                break;
            }
        }
    });
    let mut text = String::new();
    let mut until = |wanted: &str| {
        let limit = Instant::now() + Duration::from_secs(10);
        while !text.contains(wanted) {
            let rest = limit.saturating_duration_since(Instant::now());
            let Ok(part) = shown.recv_timeout(rest) else {
                panic!("no {wanted:?} in {text:?}");
            };
            text += &part;
        }
        text = text.split_off(text.find(wanted).unwrap() + wanted.len());
    };
    until("ready> ");
    let shell = child.id().to_string();
    for _ in 0..20 {
        keyboard.write_all(b"{ read x; } | read y\r").unwrap();
        until("\n");
        keyboard.write_all(b"\x1a").unwrap();
        until("Stopped");
        until("ready> ");
        let list = Command::new("ps")
            .args(["-A", "-o", "ppid=", "-o", "stat="])
            .output()
            .unwrap();
        let list = String::from_utf8(list.stdout).unwrap();
        let own = list.lines().filter_map(|line| {
            let (parent, state) = line.trim().split_once(char::is_whitespace)?;
            (parent == shell).then(|| state.trim())
        });
        let job: Vec<_> = own.collect();
        let stopped = job.iter().all(|state| state.starts_with('T'));
        assert!(job.len() == 2 && stopped, "{job:?}");
        keyboard
            .write_all(b"kill -9 %1; wait; jobs; echo $((6 * 7))\r")
            .unwrap();
        until("42\r\n");
        until("ready> ");
    }
    // Without the editor, the news comes at once, also when an action has looked at the jobs.
    keyboard
        .write_all(b"set +o emacs -b; trap : CHLD; sleep 0.3 &\r")
        .unwrap();
    until("Done");
    keyboard.write_all(b"exit 0\r").unwrap();
    assert!(child.wait().unwrap().success());
}
