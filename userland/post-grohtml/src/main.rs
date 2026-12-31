#![forbid(unsafe_code)]

/// A document is made of very many small blocks.
#[cfg(target_os = "linux")]
#[global_allocator]
static HEAP: bu_sys::hoard::Hoard = bu_sys::hoard::Hoard;

fn main() -> std::process::ExitCode {
    bu_groff::grohtml::main(std::env::args_os(), env!("CARGO_PKG_VERSION"))
}
