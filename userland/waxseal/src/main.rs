#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    waxseal::main(std::env::args_os())
}
