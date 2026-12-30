#![forbid(unsafe_code)]
use bu_at::client::{main as run, Program};
fn main() -> std::process::ExitCode {
    run(Program::Batch, env!("CARGO_PKG_VERSION"), std::env::args_os())
}
