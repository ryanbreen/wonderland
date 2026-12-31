#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    gpg_agent::main(std::env::args_os())
}
