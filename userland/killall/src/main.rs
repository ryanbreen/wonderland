#![forbid(unsafe_code)]
/// What is read of each process is in small blocks, which the allocator of musl gives slowly.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: bu_sys::heap::Heap = bu_sys::heap::Heap;

fn main() -> std::process::ExitCode {
    // The process ends without giving the blocks back.
    #[cfg(target_os = "linux")]
    std::mem::forget(bu_sys::heap::keep());
    killall::main(std::env::args_os())
}
