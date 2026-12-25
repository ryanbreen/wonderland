#![forbid(unsafe_code)]
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    bu_sys::quiet_sigpipe();
    let mut argv = argv.peekable();
    let program = argv.next();
    if argv.peek().is_some_and(|arg| arg == "--version") {
        return bu_diag::Diagnostics("telinit").version(env!("CARGO_PKG_VERSION"), 0);
    }
    // The original says this before it reads its arguments.
    if bu_sys::user_ids().1 != 0 {
        return bu_diag::Diagnostics("telinit").error("must be superuser.", 1);
    }
    let argv = program.into_iter().chain(argv);
    bu_initctl::client("telinit", argv)
}
