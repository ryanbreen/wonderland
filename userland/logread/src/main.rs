#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    logread::main(std::env::args_os())
}
