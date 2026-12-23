#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    tcpsvd::main(std::env::args_os())
}
