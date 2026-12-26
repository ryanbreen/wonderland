#![forbid(unsafe_code)]

/// Each request asks for many small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    nginx::main(std::env::args_os())
}
