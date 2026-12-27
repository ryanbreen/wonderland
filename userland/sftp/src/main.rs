#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    sftp::main(std::env::args_os())
}
