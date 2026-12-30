#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    faillock::main(std::env::args_os())
}
