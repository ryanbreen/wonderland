#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    hostnamectl::main(std::env::args_os())
}
