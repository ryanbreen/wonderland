#![forbid(unsafe_code)]

/// A command gets each of its words in a small block, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    xargs::main(std::env::args_os())
}
