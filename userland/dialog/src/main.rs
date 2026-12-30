#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    dialog::main(std::env::args_os())
}
