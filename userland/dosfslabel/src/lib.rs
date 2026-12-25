#![forbid(unsafe_code)]
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    bu_fat::fatlabel(env!("CARGO_PKG_VERSION"), argv)
}
