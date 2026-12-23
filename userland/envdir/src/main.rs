#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    envdir::main(std::env::args_os())
}
