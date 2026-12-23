#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    httpd::main(std::env::args_os())
}
