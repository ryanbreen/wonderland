#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    make::main(std::env::args_os())
}
