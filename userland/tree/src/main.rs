#![forbid(unsafe_code)]

/// Each entry of a tree has small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    tree::main(std::env::args_os())
}
