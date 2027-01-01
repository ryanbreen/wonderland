#![forbid(unsafe_code)]

/// Each number under -M is a small block, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    gawk::main(std::env::args_os())
}
