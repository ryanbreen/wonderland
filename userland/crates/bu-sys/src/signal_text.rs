use crate::signal::{real_time, Signal};

/// What strsignal(3) says of the signal that ended a program.
pub fn describe(number: i32) -> String {
    let range = real_time();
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
