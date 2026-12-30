#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    parted::main(std::env::args_os())
}
