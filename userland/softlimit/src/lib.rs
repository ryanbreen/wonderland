#![forbid(unsafe_code)]
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    chpst::run_with_args("softlimit", env!("CARGO_PKG_VERSION"), argv)
}
