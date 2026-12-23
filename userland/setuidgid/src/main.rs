#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    setuidgid::main(std::env::args_os())
}
