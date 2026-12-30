//! `nft` as bcapture runs it in a private network: it also writes down what the kernel says, in
//! the file that BCAPTURE_RECORD names. See tools/bcapture/README.md.
#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    if let Some(path) = std::env::var_os("BCAPTURE_RECORD") {
        nft::link::record(path.into());
    }
    nft::main(std::env::args_os())
}
