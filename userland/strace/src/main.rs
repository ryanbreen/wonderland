#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    strace::main(std::env::args_os())
}
