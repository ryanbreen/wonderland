#![forbid(unsafe_code)]
pub fn main(args: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    ifup::dispatch(ifup::Task::Query, env!("CARGO_PKG_VERSION"), args)
}
