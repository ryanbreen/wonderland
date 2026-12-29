#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    tmux::main(std::env::args_os())
}
