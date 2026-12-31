#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    gpgconf::main(std::env::args_os())
}
