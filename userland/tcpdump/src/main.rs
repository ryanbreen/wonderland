#![forbid(unsafe_code)]
/// Each packet asks for no memory, but its names and its conversations do, and the allocator of
/// musl is slow.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    tcpdump::main(std::env::args_os())
}
