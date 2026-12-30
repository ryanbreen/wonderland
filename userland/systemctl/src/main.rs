#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    systemctl::main(std::env::args_os())
}
