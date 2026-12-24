#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    ifquery::main(std::env::args_os())
}
