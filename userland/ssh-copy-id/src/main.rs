#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    ssh_copy_id::main(std::env::args_os())
}
