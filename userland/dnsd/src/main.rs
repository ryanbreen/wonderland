#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    dnsd::main(std::env::args_os())
}
