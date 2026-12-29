#![forbid(unsafe_code)]
/// Values are many small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    jq::main(std::env::args_os().skip(1).collect())
}
