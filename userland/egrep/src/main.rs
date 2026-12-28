#![forbid(unsafe_code)]

/// Each name in a directory is in a small block, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    egrep::main(std::env::args_os())
}
