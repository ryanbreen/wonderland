#![forbid(unsafe_code)]
/// Each record of the log has a few small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: bu_sys::heap::Heap = bu_sys::heap::Heap;

fn main() -> std::process::ExitCode {
    // The process ends without giving the blocks back.
    #[cfg(target_os = "linux")]
    std::mem::forget(bu_sys::heap::keep());
    dmesg::main(std::env::args_os())
}
