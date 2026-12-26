//! What the daemon says: to syslog, and to stderr while it is in the foreground.
use std::io::Write;

// The priorities of syslog(3), all of them for the facility daemon.
pub const ALERT: u8 = 25;
pub const ERR: u8 = 27;
pub const WARNING: u8 = 28;
pub const NOTICE: u8 = 29;
pub const INFO: u8 = 30;
pub const DEBUG: u8 = 31;

pub struct Log {
    pub screen: bool,
    #[cfg(test)]
    pub kept: std::cell::RefCell<Vec<String>>,
}
impl Log {
    pub fn new() -> Self {
        Self {
            screen: true,
            #[cfg(test)]
            kept: Default::default(),
        }
    }
    pub fn line(&self, priority: u8, parts: &[&[u8]]) {
        let text = parts.concat();
        #[cfg(test)]
        {
            let _ = priority;
            self.kept.borrow_mut().push(String::from_utf8_lossy(&text).into_owned());
        }
        #[cfg(not(test))]
        {
            // Without a syslog there is nobody else to tell.
            let tag = format!("watchdog[{}]", std::process::id());
            let _ = bu_syslog::local(priority, tag.as_bytes(), &text);
        }
        if self.screen {
            let _ = std::io::stderr().write_all(&[b"watchdog: ", &text[..], b"\n"].concat());
        }
    }
}

/// Log the parts, one after another, as one line.
macro_rules! say {
    ($log:expr, $priority:expr, $($part:expr),+ $(,)?) => {
        $log.line($priority, &[$(AsRef::<[u8]>::as_ref(&$part)),+])
    };
}
pub(crate) use say;

/// An error as the lines give it: its number, and its text. One of ours has no number.
pub fn cause(error: &std::io::Error) -> String {
    let reason = bu_sys::errno::reason(error);
    error.raw_os_error().map_or_else(|| reason.to_string(), |number| format!("errno = {number} = '{reason}'"))
}

/// What the result of a check, a test, or a repair stands for: watchdog(8) gives the
/// numbers from 245 on, and the others are those of errno(3).
pub fn meaning(code: i32) -> String {
    let own = match code {
        0 => "no error",
        245 => "unknown (neither good nor bad)",
        246 => "user-reserved code",
        247 => "child process did not return in time",
        248 => "child process was killed by signal",
        249 => "meminfo contains invalid data",
        250 => "file was not changed in the given interval",
        251 => "loadavg contains no data",
        252 => "too hot",
        253 => "load average too high",
        254 => "unconditional hard reset requested",
        255 => "unconditional reboot requested",
        _ if cfg!(any(target_os = "linux", target_os = "breenix")) => match bu_sys::errno::words(code) {
            Some(words) => words,
            None => return format!("Unknown error {code}"),
        },
        _ => return bu_sys::errno::reason(&std::io::Error::from_raw_os_error(code)),
    };
    own.into()
}
