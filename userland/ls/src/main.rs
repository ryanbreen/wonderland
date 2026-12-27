#![forbid(unsafe_code)]

/// Each file of a long listing has small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    ls::main(std::env::args_os())
}
