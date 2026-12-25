#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    fsck_ext3::main(std::env::args_os())
}
