#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    bu_groff::pic::main(std::env::args_os(), env!("CARGO_PKG_VERSION"))
}
