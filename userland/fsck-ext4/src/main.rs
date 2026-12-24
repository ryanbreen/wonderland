#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    fsck_ext4::main(std::env::args_os())
}
