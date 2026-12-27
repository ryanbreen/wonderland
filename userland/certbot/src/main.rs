#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    certbot::main(std::env::args_os())
}
