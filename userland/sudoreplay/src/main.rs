#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    sudoreplay::main(std::env::args_os())
}
