//! -y: the log of the system takes what ssh says.
use crate::log::{self, Level};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// The bits of SyslogFacility.
static FACILITY: AtomicU8 = AtomicU8::new(8);

/// Send the messages there from now on.
pub fn open(facility: &[u8]) {
    let name = [facility, b".emerg"].concat();
    if let Some(bits) = bu_syslog::priority(&name) {
        FACILITY.store(bits, Relaxed);
    }
    log::to_sink(send);
}
fn send(level: Level, text: &str) {
    let (level, what) = match level {
        Level::Quiet | Level::Fatal => (2, "fatal: "),
        Level::Error => (3, "error: "),
        Level::Info | Level::Verbose => (6, ""),
        _ => (7, ""),
    };
    let name = std::env::args_os().next().unwrap_or_default();
    let tag = format!("{}[{}]", name.to_string_lossy(), std::process::id());
    // A message is one line there.
    let text = log::shown(text).replace('\n', "\\n");
    let body = format!("{what}{text}");
    // Without a log there is nobody to tell.
    let _ = bu_syslog::local(
        FACILITY.load(Relaxed) | level,
        tag.as_bytes(),
        body.as_bytes(),
    );
}
