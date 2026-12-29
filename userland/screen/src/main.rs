#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    screen::main(std::env::args_os())
}
