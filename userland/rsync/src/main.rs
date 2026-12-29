#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    rsync::main(std::env::args_os())
}
