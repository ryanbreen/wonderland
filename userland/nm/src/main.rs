#![forbid(unsafe_code)]

/// The names and the rows of a table are small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    nm::main(std::env::args_os())
}
