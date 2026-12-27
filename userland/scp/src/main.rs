#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    scp::main(std::env::args_os())
}
