//! sudoedit(8): sudo -e under a name of its own.
#![forbid(unsafe_code)]
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    sudo::edit(argv)
}
