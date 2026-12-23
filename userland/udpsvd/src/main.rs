#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    udpsvd::main(std::env::args_os())
}
