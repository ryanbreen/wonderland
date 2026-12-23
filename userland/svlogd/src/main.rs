#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    svlogd::main(std::env::args_os())
}
