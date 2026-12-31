#![forbid(unsafe_code)]

/// This counts the memory, so that a stranger's page cannot take all of it.
#[global_allocator]
static HEAP: bu_sys::held::Held<std::alloc::System> = bu_sys::held::Held(std::alloc::System);

fn main() -> std::process::ExitCode {
    catman::main(std::env::args_os())
}
