#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    htop::main(std::env::args_os())
}
