//! --color: headings in bold and warnings in red, in the words of terminal-colors.d(5).
use super::*;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static ON: AtomicBool = AtomicBool::new(false);

/// Take what --color was given, or None without the option. `auto` means at a terminal. An
/// equals sign at the start, as after a short option, is not part of the value.
pub fn choose(option: Option<Option<&OsStr>>) -> Result<()> {
    let mode = option.flatten().unwrap_or(OsStr::new("auto"));
    let mode = mode.as_bytes();
    let mode = mode.strip_prefix(b"=").unwrap_or(mode);
    ON.store(
        match mode {
            b"always" => true,
            b"never" => false,
            b"auto" => {
                let plain = std::env::var_os("TERM").is_none_or(|term| term == "dumb");
                !plain && std::env::var_os("NO_COLOR").is_none() && io::IsTerminal::is_terminal(&io::stdout())
            }
            _ => {
                let mode = String::from_utf8_lossy(mode);
                return Err(Error::other(format!("unsupported color mode: '{mode}'")));
            }
        },
        Relaxed,
    );
    Ok(())
}
/// The sequences that begin and end a style.
fn style(code: &'static str) -> [&'static str; 2] {
    if ON.load(Relaxed) {
        [code, "\x1b[0m"]
    } else {
        ["", ""]
    }
}
pub fn bold() -> [&'static str; 2] {
    style("\x1b[1m")
}
pub fn green() -> [&'static str; 2] {
    style("\x1b[32m")
}
/// What a user at a terminal sees first.
pub fn welcome(out: &mut impl Write, program: &str) -> Result<()> {
    let [on, off] = green();
    let version = env!("CARGO_PKG_VERSION");
    writeln!(out, "{on}\nWelcome to {program} (Wonderland {version}).\n{off}Changes will remain in memory only, until you decide to write them.\nBe careful before using the write command.\n")
}
/// Tell something on standard error, as a line of its own.
pub fn warn(text: &str) -> Result<()> {
    let [on, off] = style("\x1b[31m");
    writeln!(bu_sys::messages(), "{on}{text}{off}")
}
