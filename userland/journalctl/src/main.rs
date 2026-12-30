#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    journalctl::main(std::env::args_os())
}
