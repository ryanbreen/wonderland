#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    ssh_keyscan::main(std::env::args_os())
}
