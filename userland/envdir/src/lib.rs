#![forbid(unsafe_code)]
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    chpst::run_with_args("envdir", env!("CARGO_PKG_VERSION"), argv)
}
