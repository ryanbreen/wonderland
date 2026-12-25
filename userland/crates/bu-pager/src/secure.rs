//! less(1) SECURITY. LESSSECURE turns off what can reach other files and
//! programs, and LESSSECURE_ALLOW names what stays on all the same.
use std::{env, os::unix::ffi::OsStrExt};

/// The names in alphabetical order, as the variable gives them.
#[derive(Clone, Copy)]
pub(crate) enum Feature {
    Edit,
    Examine,
    Glob,
    History,
    Lesskey,
    Lessopen,
    Logfile,
    // osc8 is about commands that less(1) has under LIMITS.
    Pipe = 8,
    Shell,
    Stop,
    Tags,
}
const NAMES: [&str; 12] = [
    "edit", "examine", "glob", "history", "lesskey", "lessopen", "logfile", "osc8", "pipe",
    "shell", "stop", "tags",
];

/// Which features LESSSECURE has turned off.
#[derive(Clone, Copy, Default)]
pub(crate) struct Closed(u16);
impl Closed {
    pub fn has(self, feature: Feature) -> bool {
        self.0 & (1 << feature as u16) != 0
    }

    /// Read the two variables, and tell which names mean nothing.
    pub fn from_environment() -> (Self, Vec<Vec<u8>>) {
        let mut faults = Vec::new();
        if env::var_os("LESSSECURE").is_none_or(|s| s.is_empty()) {
            return (Self::default(), faults);
        }
        let mut closed = Self((1 << NAMES.len()) - 1);
        let allow = env::var_os("LESSSECURE_ALLOW").unwrap_or_default();
        for name in allow.as_bytes().split(|&c| c == b',') {
            let name = name.trim_ascii();
            if name.is_empty() {
                continue;
            }
            // The beginning of a name does where no other name begins that way.
            let mut found = NAMES
                .iter()
                .enumerate()
                .filter(|(_, full)| full.as_bytes().starts_with(name));
            match (found.next(), found.next()) {
                (Some((at, _)), None) => closed.0 &= !(1 << at),
                _ => faults.push(
                    [
                        b"LESSSECURE_ALLOW: invalid feature name \"",
                        crate::layout::printable(name).as_slice(),
                        b"\"",
                    ]
                    .concat(),
                ),
            }
        }
        (closed, faults)
    }
}
