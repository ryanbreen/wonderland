#![forbid(unsafe_code)]

use bu_sys::held::Held;

/// A document is made of very many small blocks. They are counted, so that a stranger's page
/// cannot take all of the memory.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: Held<bu_sys::hoard::Hoard> = Held(bu_sys::hoard::Hoard);
#[cfg(not(target_os = "linux"))]
#[global_allocator]
static HEAP: Held<std::alloc::System> = Held(std::alloc::System);

fn main() -> std::process::ExitCode {
    man::main(std::env::args_os())
}
