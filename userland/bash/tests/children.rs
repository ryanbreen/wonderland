//! How the shell waits for its children, which the suite cannot show: a stop that comes just
//! as a program starts, and children that the shell did not start.
use bu_sys::{shell, signal};
use std::{
    os::unix::process::{CommandExt, ExitStatusExt},
    process::Command,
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
