//! Placeholder for libbreenix. Each edge to it is gated to `target_os = "breenix"`, so
//! builds for macOS, Linux, and FreeBSD do not compile it. Builds for Breenix come from
//! the Breenix tree, which supplies the real library at this path.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(target_os = "breenix")]
compile_error!("Build for Breenix from the Breenix tree, which supplies the real libbreenix.");
