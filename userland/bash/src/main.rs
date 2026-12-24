#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    bash::main(std::env::args_os())
}
