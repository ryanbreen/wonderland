#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    ssh_keygen::main(std::env::args_os())
}
