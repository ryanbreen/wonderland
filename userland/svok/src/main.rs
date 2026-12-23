#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    svok::main(std::env::args_os())
}
