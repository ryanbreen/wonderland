#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    pinentry::main(std::env::args_os())
}
