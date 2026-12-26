#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    tones::main(std::env::args_os())
}
