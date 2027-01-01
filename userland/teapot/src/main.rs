#![forbid(unsafe_code)]

/// Each request asks for many small blocks, and for some large ones, which the allocator of musl gives
/// slowly. A worker keeps some of them for the next request.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: bu_sys::heap::Heap = bu_sys::heap::Heap;

fn main() -> std::process::ExitCode {
    let _keeper = bu_sys::heap::keep();
    teapot::main(std::env::args_os())
}
