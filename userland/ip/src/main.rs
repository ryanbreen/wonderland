#![forbid(unsafe_code)]
/// Each address and route has small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    ip::main(std::env::args_os())
}
