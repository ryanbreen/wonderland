//! What a program does first that can have more rights than whoever starts it: one that is installed
//! set-user-ID or set-group-ID.
//!
//! The system's loader takes some variables out for such a program, as ld.so(8) has it. Ours are
//! linked without a loader, so they do it themselves, and every program that they start is spared too.
use crate::shell::{self, Limit};
use std::{
    ffi::{OsStr, OsString},
    io,
    sync::OnceLock,
};

/// What ld.so(8) takes out, besides all of `LD_*`.
const TAKEN: &[&str] = &[
    "GCONV_PATH",
    "GETCONF_DIR",
    "GLIBC_TUNABLES",
    "HOSTALIASES",
    "LOCALDOMAIN",
    "LOCPATH",
    "MALLOC_TRACE",
    "NIS_PATH",
    "NLSPATH",
    "RESOLV_HOST_CONF",
    "RES_OPTIONS",
    "TMPDIR",
    "TZDIR",
];

/// Whether the system says so. It also knows of capabilities(7), which no ID shows.
fn told() -> bool {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    {
        extern "C" {
            fn getauxval(kind: std::ffi::c_ulong) -> std::ffi::c_ulong;
        }
        // getauxval(3), from linux/auxvec.h.
        const AT_SECURE: std::ffi::c_ulong = 23;
        // SAFETY: getauxval only reads the process's auxiliary vector.
        unsafe { getauxval(AT_SECURE) != 0 }
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    {
        extern "C" {
            fn issetugid() -> i32;
        }
        // SAFETY: issetugid(2) takes nothing, and only reads a flag of the process.
        unsafe { issetugid() != 0 }
    }
}

/// Whether this process started with more rights than its caller. The answer stays the same when it
/// gives them up later.
pub fn elevated() -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| {
        let (real, effective) = crate::user_ids();
        told() || real != effective || crate::real_gid() != crate::effective_gid()
    })
}

fn is_taken(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"LD_") || TAKEN.iter().any(|taken| taken.as_bytes() == name)
}

/// To be called before anything else, while there is one thread.
pub fn begin() {
    if elevated() {
        let names = std::env::vars_os().map(|(name, _)| name);
        names.filter(|name| is_taken(name)).for_each(|name| std::env::remove_var(name));
    }
}

/// A variable that names a file for a program of ours to read or write. One with more rights than
/// its caller does without, and leaves the variable to the programs that it starts.
pub fn own_file(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|_| !elevated())
}

/// For a program that has no use for more rights than its caller has: give up the others, if a
/// system gave it any all the same.
pub fn refuse() -> io::Result<()> {
    begin();
    if !elevated() {
        return Ok(());
    }
    let (user, group) = (crate::user_ids().0, crate::real_gid());
    crate::process::setresgid(group, group, group)?;
    crate::process::setresuid(user, user, user)?;
    // Those of a file, as setcap(8) gives them, do not go with the IDs.
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    if user != 0 && crate::privilege::capabilities().is_ok_and(|has| has != Default::default()) {
        crate::privilege::set_capabilities(Default::default())?;
    }
    Ok(())
}

/// Limits of this process, and what they were.
pub type Limits = Vec<(Limit, [Option<u64>; 2])>;

/// For a set-user-ID program. A low limit must not end it in the middle of a file of root's, stop an
/// account file from being read, or a refusal from being logged. The result has the caller's limits,
/// for the program that runs later.
pub fn raise_limits() -> Limits {
    let mut limits = Vec::new();
    if crate::user_ids().1 != 0 {
        return limits;
    }
    for which in [Limit::Cpu, Limit::FileSize, Limit::Data, Limit::AddressSpace, Limit::Files] {
        let Ok(values) = shell::limit(which) else {
            continue;
        };
        let wanted = match which {
            Limit::Files => values.map(|v| v.map(|n| n.max(64))),
            _ => [None, None],
        };
        if wanted != values && shell::set_limit(which, wanted).is_ok() {
            limits.push((which, values));
        }
    }
    limits
}

/// The signals that can be blocked.
pub fn all_signals() -> crate::SignalSet {
    let mut set = crate::SignalSet::default();
    for signal in (1..=crate::signal::LAST_NAMED).filter_map(crate::Signal::from_number) {
        if !matches!(signal, crate::Signal::KILL | crate::Signal::STOP) {
            set.insert(signal);
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_loader_or_a_library_reads_is_taken() {
        for name in ["LD_PRELOAD", "LD_AUDIT", "LOCPATH", "TMPDIR", "TZDIR"] {
            assert!(is_taken(OsStr::new(name)), "{name}");
        }
        for name in ["PATH", "HOME", "TZ", "TERM", "LANG", "EDITOR", "OLD_LD_X", "TMPDIRS", "KRB5CCNAME", ""] {
            assert!(!is_taken(OsStr::new(name)), "{name}");
        }
        // The tests run with the rights of their caller.
        assert!(!elevated());
    }
}
