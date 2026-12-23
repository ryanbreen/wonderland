#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    runsvdir::main(std::env::args_os())
}
