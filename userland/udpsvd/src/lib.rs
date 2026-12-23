#![forbid(unsafe_code)]
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    tcpsvd::run_with_args("udpsvd", env!("CARGO_PKG_VERSION"), argv)
}
