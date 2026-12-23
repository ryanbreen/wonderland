#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    runsv::main(std::env::args_os())
}
