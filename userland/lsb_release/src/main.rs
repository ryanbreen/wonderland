#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    lsb_release::main(std::env::args_os())
}
