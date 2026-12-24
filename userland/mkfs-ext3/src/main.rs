#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    mkfs_ext3::main(std::env::args_os())
}
