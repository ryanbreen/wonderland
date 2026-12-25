#![forbid(unsafe_code)]

/// With -Z, all the threads want small blocks at once, and the allocator of musl has one lock.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: bu_sys::heap::Heap = bu_sys::heap::Heap;

fn main() -> std::process::ExitCode {
    curl::main(std::env::args_os())
}
