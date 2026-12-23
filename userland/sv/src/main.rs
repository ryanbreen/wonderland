#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    sv::main(std::env::args_os())
}
