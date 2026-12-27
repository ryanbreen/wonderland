#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    ssh_add::main(std::env::args_os())
}
