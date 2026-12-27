#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    ssh_agent::main(std::env::args_os())
}
