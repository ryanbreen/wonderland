//! The timer run.py puts in front of a command: it runs /box/target/NAME under the name it
//! was called by, and appends "NAME START END CPU" to /box/out/times, in nanoseconds of the
//! wall clock and microseconds of processor time.
use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::time::{SystemTime, UNIX_EPOCH};

extern "C" {
    fn getrusage(who: i32, usage: *mut [i64; 18]) -> i32;
}

fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
}

fn main() {
    let mut args = std::env::args_os();
    let called = args.next().unwrap();
    let name = std::path::Path::new(&called).file_name().unwrap().to_owned();
    let program = std::path::Path::new("/box/target").join(&name);
    let start = now();
    let status = std::process::Command::new(program).arg0(&called).args(args).status();
    let end = now();
    let mut usage = [0i64; 18];
    // SAFETY: getrusage(2) fills one struct rusage, which is 144 bytes on 64-bit Linux, the
    // size of `usage`; -1 is RUSAGE_CHILDREN. It starts with the user and system timevals.
    unsafe { getrusage(-1, &mut usage) };
    let cpu = (usage[0] + usage[2]) * 1_000_000 + usage[1] + usage[3];
    let line = format!("{} {start} {end} {cpu}\n", name.to_string_lossy());
    let log = std::fs::OpenOptions::new().append(true).open("/box/out/times");
    if let Ok(mut log) = log {
        let _ = log.write_all(line.as_bytes());
    }
    std::process::exit(match status {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        Err(_) => 127,
    });
}
