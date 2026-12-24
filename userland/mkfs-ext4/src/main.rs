#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    mkfs_ext4::main(std::env::args_os())
}
