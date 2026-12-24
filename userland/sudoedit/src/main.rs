#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    sudoedit::main(std::env::args_os())
}
