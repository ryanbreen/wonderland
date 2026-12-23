#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    fakeidentd::main(std::env::args_os())
}
