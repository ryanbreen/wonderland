#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    whiptail::main(std::env::args_os())
}
