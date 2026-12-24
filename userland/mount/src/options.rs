//! What -o, an fstab row, and the options that stand for either ask for.
use crate::image::Words;
use bu_opt::Parsed;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

// mount(2).
pub const READ_ONLY: u64 = 1;
pub const REMOUNT: u64 = 32;
pub const MOVE: u64 = 8192;
pub const BIND: u64 = 4096;
pub const REC: u64 = 16384;
const RELATIVE: u64 = 1 << 21;
const STRICT: u64 = 1 << 24;
/// Read-only, nosuid, nodev, and noexec: what a bind mount takes over from
/// the mount that it shows.
const LOCKS: u64 = 1 | 2 | 4 | 8;

/// How a mount passes on what is mounted below it (mount_namespaces(7)).
const PROPAGATION: [(&str, u64); 8] = [
    ("unbindable", 1 << 17),
    ("private", 1 << 18),
    ("slave", 1 << 19),
    ("shared", 1 << 20),
    ("runbindable", 1 << 17 | REC),
    ("rprivate", 1 << 18 | REC),
    ("rslave", 1 << 19 | REC),
    ("rshared", 1 << 20 | REC),
];

fn propagation(word: &[u8]) -> Option<u64> {
    let mut all = PROPAGATION.iter();
    all.find(|(name, _)| name.as_bytes() == word)
        .map(|&(_, flags)| flags)
}

#[derive(Default)]
pub struct Options {
    pub flags: u64,
    /// The flags that a word such as rw or suid turned off.
    cleared: u64,
    pub data: OsString,
    pub propagation: Vec<u64>,
    /// The mode for a missing target's directories, or a word that is none.
    pub mkdir: Option<Result<u32, OsString>>,
    pub noauto: bool,
    pub nofail: bool,
    pub image: Words,
    /// -w was given, which rules out a read-only mount instead.
    pub writable: bool,
}

/// Which options count when both an fstab row and the command line have some.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Ignore,
    Append,
    Prepend,
    Replace,
}

impl Options {
    pub fn add(&mut self, s: &OsStr) {
        for word in s.as_bytes().split(|&b| b == b',') {
            if let Some(flags) = propagation(word) {
                self.propagation.push(flags);
                continue;
            }
            let (mask, set) = match word {
                b"defaults" | b"" | b"none" | b"_netdev" => continue,
                b"user" | b"users" => (2 | 4 | 8, true),
                b"nouser" => continue,
                w if w.starts_with(b"x-") || w.starts_with(b"X-") => {
                    if let Some(mode) = w[2..].strip_prefix(b"mount.mkdir") {
                        self.make_directory(mode.strip_prefix(b"=").unwrap_or(mode));
                    }
                    continue;
                }
                b"rbind" => (BIND | REC, true),
                b"strictatime" => {
                    self.flags &= !(RELATIVE | 1024);
                    (STRICT, true)
                }
                b"nostrictatime" => (STRICT, false),
                b"fail" | b"nofail" => {
                    self.nofail = word == b"nofail";
                    continue;
                }
                b"auto" | b"noauto" => {
                    self.noauto = word == b"noauto";
                    continue;
                }
                w if self.image.take(w) => continue,
                b"ro" | b"rw" => (READ_ONLY, word == b"ro"),
                b"nosuid" | b"suid" => (2, word == b"nosuid"),
                b"nodev" | b"dev" => (4, word == b"nodev"),
                b"noexec" | b"exec" => (8, word == b"noexec"),
                b"sync" | b"async" => (16, word == b"sync"),
                b"remount" => (REMOUNT, true),
                b"dirsync" => (128, true),
                b"noatime" | b"atime" => (1024, word == b"noatime"),
                b"nodiratime" | b"diratime" => (2048, word == b"nodiratime"),
                b"bind" => (BIND, true),
                b"move" => (MOVE, true),
                b"relatime" | b"norelatime" => (RELATIVE, word == b"relatime"),
                _ => {
                    if !self.data.is_empty() {
                        self.data.push(",")
                    }
                    self.data.push(OsStr::from_bytes(word));
                    continue;
                }
            };
            if set {
                if mask == RELATIVE || mask == 1024 {
                    self.flags &= !(STRICT | RELATIVE | 1024);
                }
                self.flags |= mask;
                self.cleared &= !mask;
            } else {
                self.flags &= !mask;
                self.cleared |= mask;
            }
        }
    }

    fn make_directory(&mut self, mode: &[u8]) {
        let mode = mode.strip_prefix(b"\"").unwrap_or(mode);
        let mode = mode.strip_suffix(b"\"").unwrap_or(mode);
        let text = std::str::from_utf8(mode).unwrap_or("?");
        let octal = !text.is_empty() && text.bytes().all(|b| (b'0'..=b'7').contains(&b));
        self.mkdir = Some(match u32::from_str_radix(text, 8) {
            _ if text.is_empty() => Ok(0o755),
            Ok(mode) if octal && mode <= 0o7777 => Ok(mode),
            _ => Err(OsStr::from_bytes(mode).to_owned()),
        });
    }

    fn command_line(&mut self, p: &Parsed<'_>) {
        for o in &p.options {
            match o.name {
                "options" => self.add(o.value.unwrap()),
                "bind" | "move" | "rbind" => self.add(OsStr::new(o.name)),
                "read-only" | "ro" => self.add(OsStr::new("ro")),
                "rw" | "read-write" => {
                    self.writable = true;
                    self.add(OsStr::new("rw"))
                }
                "mkdir" => self.make_directory(o.value.unwrap_or_default().as_bytes()),
                name => {
                    if let Some(kind) = name.strip_prefix("make-") {
                        self.add(OsStr::new(kind));
                    }
                }
            }
        }
    }

    pub fn parse(p: &Parsed<'_>, base: &OsStr, mode: Mode) -> Self {
        let mut opts = Self::default();
        if mode == Mode::Append {
            opts.command_line(p);
        }
        if mode != Mode::Ignore {
            opts.add(base);
        }
        if matches!(mode, Mode::Prepend | Mode::Ignore) {
            opts.command_line(p);
        }
        opts
    }

    /// The flags for the second step of a bind mount. The original's nosuid,
    /// nodev, noexec, and ro stay unless an option turns them off.
    pub fn over(&self, existing: &OsStr) -> u64 {
        let mut now = Self::default();
        now.add(existing);
        self.flags & !REC | now.flags & LOCKS & !self.cleared
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(text: &str) -> Options {
        let mut opts = Options::default();
        opts.add(OsStr::new(text));
        opts
    }

    #[test]
    fn user_policy_and_atime_are_not_filesystem_data() {
        let opts = options("user,noauto,exec,relatime,strictatime,x-systemd.automount,size=1m");
        assert!(opts.noauto);
        assert_eq!(opts.flags, (1 << 24) | 6);
        assert_eq!(opts.data, "size=1m");
    }

    #[test]
    fn remount_and_bind_flags_do_not_leak_into_filesystem_data() {
        let opts = options("rw,exec,ro,noexec,bind,remount,size=8k");
        assert_eq!(opts.flags, 4096 + 32 + 8 + 1);
        assert_eq!(opts.data, "size=8k");
    }

    #[test]
    fn a_bind_mount_keeps_what_the_original_forbids() {
        let existing = OsStr::new("ro,nosuid,nodev,relatime");
        assert_eq!(options("rbind,noexec").over(existing), BIND | 1 | 2 | 4 | 8);
        assert_eq!(options("bind,rw,suid").over(existing), BIND | 4);
    }

    #[test]
    fn directory_modes_are_octal() {
        let mode = |text| options(text).mkdir;
        assert_eq!(mode("X-mount.mkdir"), Some(Ok(0o755)));
        assert_eq!(mode("x-mount.mkdir=\"0711\""), Some(Ok(0o711)));
        assert_eq!(mode("X-mount.mkdir=9"), Some(Err("9".into())));
        assert_eq!(mode("X-mount.mkdir=+7"), Some(Err("+7".into())));
    }
}
