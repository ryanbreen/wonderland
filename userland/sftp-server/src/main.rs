#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    sftp_server::main(std::env::args_os())
}
