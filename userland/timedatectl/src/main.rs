#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    timedatectl::main(std::env::args_os())
}
