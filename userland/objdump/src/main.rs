#![forbid(unsafe_code)]
/// The parts of an instruction are small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HOARD: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    objdump::main(std::env::args_os())
}
