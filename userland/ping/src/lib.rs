//! ping(8), as Debian's package iputils-ping has it, and ping6, which is the
//! same program with IPv6 as its default.
#![forbid(unsafe_code)]
use bu_inet::Family;
use std::{ffi::OsString, path::Path, process::ExitCode};
mod options;
mod report;
mod run;
mod show;
#[cfg(test)]
mod tests;

/// ping6, with the version of its own package.
pub fn main6(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    bu_sys::quiet_sigpipe();
    run::main(
        "ping6",
        version,
        Family::V6,
        &argv.skip(1).collect::<Vec<_>>(),
    )
}

pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let program = argv.next().unwrap_or_default();
    let version = env!("CARGO_PKG_VERSION");
    if Path::new(&program)
        .file_name()
        .is_some_and(|name| name == "ping6")
    {
        return main6([program].into_iter().chain(argv), version);
    }
    bu_sys::quiet_sigpipe();
    run::main("ping", version, Family::Any, &argv.collect::<Vec<_>>())
}
