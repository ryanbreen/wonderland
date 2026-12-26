#![forbid(unsafe_code)]
//! What chrt tells of a process that it changed. As root the real-time policies too, and always
//! for a process that sleeps.
#![cfg(target_os = "linux")]
use std::process::{Child, Command, Stdio};

struct Sleeper(Child);
impl Sleeper {
    fn new() -> Self {
        Self(Command::new("sleep").arg("5").stdout(Stdio::null()).spawn().unwrap())
    }
    fn chrt(&self, args: &str) -> Result<String, String> {
        let pid = self.0.id().to_string();
        let words = args.split(' ').filter(|word| !word.is_empty());
        let output = Command::new(env!("CARGO_BIN_EXE_chrt")).args(words).arg(&pid).output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap().replace(&format!("pid {pid}'s "), "");
        if output.status.success() { Ok(text(output.stdout)) } else { Err(text(output.stderr)) }
    }
}
impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_runtime_of_an_ordinary_process_is_shown_and_set() {
    let sleeper = Sleeper::new();
    if !sleeper.chrt("-p").unwrap().contains("runtime") {
        return; // Linux before 6.12
    }
    assert_eq!(sleeper.chrt("-b -T 200000 -p 0").unwrap(), "");
    let expected = "current scheduling policy: SCHED_BATCH\ncurrent scheduling priority: 0\ncurrent runtime parameter: 200000\n";
    assert_eq!(sleeper.chrt("-p").unwrap(), expected);
    // Without -T it is the usual one again.
    assert!(!sleeper.chrt("-v -b -p 0").unwrap().split_once("new").unwrap().1.contains(": 200000\n"));
    // It is meaningless for this policy.
    let refused = sleeper.chrt("-i -T 200000 -p 0").unwrap_err();
    assert!(refused.contains("--sched-runtime option is supported for"), "{refused}");
}

#[test]
fn a_second_process_is_not_passed_over() {
    let sleeper = Sleeper::new();
    let refused = sleeper.chrt("-i -p 0 1").unwrap_err();
    assert!(refused.starts_with("chrt: only one PID can be given\n"), "{refused}");
    assert!(sleeper.chrt("-p").unwrap().starts_with("current scheduling policy: SCHED_OTHER\n"));
}

#[test]
fn a_deadline_has_three_parameters() {
    let sleeper = Sleeper::new();
    if let Err(refused) = sleeper.chrt("-d -R -T 5000000 -D 10000000 -P 20000000 -p 0") {
        // Only root may, and only while the kernel has so much time left to promise.
        let reason = refused.strip_prefix("chrt: failed to set policy: ").unwrap();
        assert!(matches!(reason, "Operation not permitted\n" | "Device or resource busy\n"), "{refused}");
        return;
    }
    let policy = "current scheduling policy: SCHED_DEADLINE|SCHED_RESET_ON_FORK\ncurrent scheduling priority: 0\n";
    let numbers = "current runtime/deadline/period parameters: 5000000/10000000/20000000\n";
    assert_eq!(sleeper.chrt("-p").unwrap(), format!("{policy}{numbers}"));
    // The deadline is the period where there is none.
    assert_eq!(sleeper.chrt("-d -T 5000000 -P 20000000 -p 0").unwrap(), "");
    assert!(sleeper.chrt("-p").unwrap().ends_with(": 5000000/20000000/20000000\n"));
    assert!(sleeper.chrt("-v -o -p 0").unwrap().contains("new scheduling policy: SCHED_OTHER\n"));
}
