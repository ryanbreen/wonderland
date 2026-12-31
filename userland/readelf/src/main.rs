#![forbid(unsafe_code)]

/// The parts of a report are small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    readelf::main(std::env::args_os())
}
