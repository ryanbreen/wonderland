#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    rsync_ssl::main(std::env::args_os())
}
