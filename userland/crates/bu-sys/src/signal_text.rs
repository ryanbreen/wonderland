use crate::signal::{signame, Signal, LAST_NAMED, SIGIO};

/// What strsignal(3) says of the signal that ended a program.
pub fn describe(number: i32) -> String {
    let range = crate::real_time::range();
    if range.contains(&number) {
        return format!("Real-time signal {}", number - range.start());
    }
    let name = match Signal::from_number(number) {
        Some(Signal::HUP) => "Hangup",
        Some(Signal::INT) => "Interrupt",
        Some(Signal::QUIT) => "Quit",
        Some(Signal::ILL) => "Illegal instruction",
        Some(Signal::TRAP) => "Trace/breakpoint trap",
        Some(Signal::ABRT) => "Aborted",
        Some(Signal::BUS) => "Bus error",
        Some(Signal::FPE) => "Floating point exception",
        Some(Signal::KILL) => "Killed",
        Some(Signal::SEGV) => "Segmentation fault",
        Some(Signal::PIPE) => "Broken pipe",
        Some(Signal::ALRM) => "Alarm clock",
        Some(Signal::TERM) => "Terminated",
        Some(Signal::USR1) => "User defined signal 1",
        Some(Signal::USR2) => "User defined signal 2",
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        Some(Signal::STKFLT) => "Stack fault",
        Some(Signal::XCPU) => "CPU time limit exceeded",
        Some(Signal::XFSZ) => "File size limit exceeded",
        Some(Signal::VTALRM) => "Virtual timer expired",
        Some(Signal::PROF) => "Profiling timer expired",
        Some(Signal::IO) => "I/O possible",
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        Some(Signal::PWR) => "Power failure",
        Some(Signal::SYS) => "Bad system call",
        Some(signal) => signal.name(),
        None => "Unknown signal",
    };
    name.into()
}

/// The names of all signals in rows of at most 77 columns, as fuser(1) and killall(1) list them.
pub fn list() -> String {
    let mut text = String::new();
    let mut columns = 0;
    for number in 1..=LAST_NAMED {
        let name = match signame(number) {
            _ if number == SIGIO => "POLL",
            name if name.contains("UNKNOWN") => continue,
            name => name.strip_prefix("SIG").unwrap_or(name),
        };
        if columns + name.len() > 77 {
            text.push('\n');
            columns = 0;
        } else if columns > 0 {
            text.push(' ');
            columns += 1;
        }
        text.push_str(name);
        columns += name.len();
    }
    text
}
