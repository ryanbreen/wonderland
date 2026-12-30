#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    mail::main(std::env::args_os())
}
