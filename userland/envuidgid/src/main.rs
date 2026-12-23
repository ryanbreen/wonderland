#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    envuidgid::main(std::env::args_os())
}
