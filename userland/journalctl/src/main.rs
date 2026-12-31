#![forbid(unsafe_code)]

/// Each field of a message is a small block, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    journalctl::main(std::env::args_os())
}
