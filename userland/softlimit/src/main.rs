#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    softlimit::main(std::env::args_os())
}
