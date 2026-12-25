#![forbid(unsafe_code)]
mod files;
mod headers;
mod indent;
mod later;
mod options;
mod session;
mod write;
use bu_diag::Diagnostics;
use std::{io, process::ExitCode};
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("patch");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 2);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_long(options::OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            diag.error(e, 2);
            return diag.error("Try 'patch --help' for more information.", 2);
        }
    };
    for o in &parsed.options {
        match o.name {
            "help" => return shown(diag.help(HELP, 0)),
            "version" => return shown(diag.version(env!("CARGO_PKG_VERSION"), 0)),
            _ => {}
        }
    }
    match session::run(&parsed) {
        Ok(s) => ExitCode::from(s),
        Err(e) => diag.error(format!("**** {}", bu_diag::file_error(&e)), 2),
    }
}

/// Every trouble of patch has status 2.
fn shown(status: ExitCode) -> ExitCode {
    if status == ExitCode::SUCCESS {
        status
    } else {
        2.into()
    }
}

const HELP: &str = "Usage: patch [OPTION]... [ORIGINAL [PATCH]]
Apply text edits from a file or standard input.
  -p N -d DIR -i FILE    strip N components, change directory, read FILE
  -R -N -t -f            reverse, skip applied changes, batch, or force
  -u -c -n -e            unified, context, normal, or ed input
  -F N -l --binary       limit fuzz, relax spacing, or keep carriage returns
  -b -V METHOD           keep backups, and choose how to name them
  -B TEXT -Y TEXT -z SUFFIX    begin a backup's path or name, or end it
  --backup-if-mismatch --no-backup-if-mismatch --posix
                         decide on a backup when a patch fits imperfectly
  -o FILE -r FILE -E     output, rejects, and removal of empty files
  --reject-format=FORMAT write rejects as context or unified text
  -D NAME                keep both versions, chosen by the macro NAME
  -Z -T                  set file times from headers in UTC or local time
  --merge[=diff3]        merge each hunk and mark conflicts in the output
  --read-only=ACTION     ignore, warn about, or fail on a read-only file
  --follow-symlinks      patch the file that a symbolic link names
  --quoting-style=STYLE  choose how messages quote file names
  --dry-run              check without writing
  -s, --quiet, --silent  report only problems    --verbose  report more
  --help                 display usage    -v, --version  show release
";
const GARBAGE: &str = "Only garbage was found in the patch input.";
const NO_PATCH: &[u8] = b"Hmm...  I can't seem to find a patch in there anywhere.";
fn invalid(s: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s.into())
}
