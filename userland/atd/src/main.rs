#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    atd::main(std::env::args_os())
}
