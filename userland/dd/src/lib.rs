#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use std::process::ExitCode;

mod charset;
mod copy;
mod job;
mod stats;

const HELP: &str = "Usage: dd [NAME=VALUE]...
Transfer blocks between files or standard streams.
  if=FILE of=FILE     Select input and output
  bs=N ibs=N obs=N    Set both block sizes or each separately (default 512)
  skip=N seek=N       Advance by input or output blocks (or iseek=N, oseek=N)
  count=N             Limit input blocks
  cbs=N               Record width for conv=block, unblock, ascii, ebcdic, or ibm
  conv=LIST           ascii, ebcdic, ibm, block, unblock, lcase, ucase, swab, sync,
                      sparse, noerror, notrunc, nocreat, excl, fsync, or fdatasync
  iflag=LIST          fullblock, count_bytes, or skip_bytes, and the flags below
  oflag=LIST          seek_bytes, and the flags below
                      append, direct, directory, dsync, sync, nonblock, noatime,
                      nocache, noctty, or nofollow
  status=LEVEL        none, noxfer, or progress
  --help              Show usage
  --version           Show release
A number may end in c (1), w (2), b (512), kB (1000), K or KiB (1024), and so on
for M, G, T, P, E, Z, Y, R, and Q. NxM multiplies. With skip, seek, or count, a
number that ends in B counts bytes. SIGUSR1 prints the statistics so far.
";

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let d = Diagnostics("dd");
    if let Err(e) = bu_sys::default_sigpipe() {
        return d.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    match job::request(&args) {
        Ok(Some(job::Request::Help)) => return d.help(HELP, 0),
        Ok(Some(job::Request::Version)) => return d.version(env!("CARGO_PKG_VERSION"), 0),
        Ok(None) => (),
        Err(e) => return d.error(e, 1),
    }
    let job = match job::Job::parse(args.into_iter()) {
        Ok(job) => job,
        Err(e) => return d.error(e, 1),
    };
    match copy::run(&job) {
        Ok(()) => ExitCode::SUCCESS,
        Err(copy::Failed) => ExitCode::FAILURE,
    }
}
