//! The log of the system, which takes what the programs of SSH say.
use crate::log::{self, Level};
use std::sync::{
    atomic::{AtomicU8, Ordering::Relaxed},
    OnceLock,
};

/// The bits of SyslogFacility.
static FACILITY: AtomicU8 = AtomicU8::new(8);
/// Who says it.
static NAME: OnceLock<String> = OnceLock::new();

/// Send the messages there from now on, under this name.
pub fn open(facility: &[u8], name: String) {
    prepare(facility, name);
    log::to_sink(|level, text| {
        // Without a log there is nobody to tell.
        send(level, text);
    });
}
/// Get ready for `send`.
pub fn prepare(facility: &[u8], name: String) {
    let priority = [facility, b".emerg"].concat();
    if let Some(bits) = bu_syslog::priority(&priority) {
        FACILITY.store(bits, Relaxed);
    }
    let _ = NAME.set(name);
}
/// Send one message. The answer is whether there is a log that took it.
pub fn send(level: Level, text: &str) -> bool {
    let (level, what) = match level {
        Level::Quiet | Level::Fatal => (2, "fatal: "),
        Level::Error => (3, "error: "),
        Level::Info | Level::Verbose => (6, ""),
        _ => (7, ""),
    };
    let name = NAME.get().map_or("", String::as_str);
    let tag = format!("{name}[{}]", std::process::id());
    // A message is one line there.
    let text = log::shown(text).replace('\n', "\\n");
    let body = format!("{what}{text}");
    let bits = FACILITY.load(Relaxed) | level;
    bu_syslog::local(bits, tag.as_bytes(), body.as_bytes()).is_ok()
}
