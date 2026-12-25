#![forbid(unsafe_code)]
mod command;
use bu_proc::Proc;
use std::io::{self, Write};

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    bu_sys::quiet_sigpipe();
    let p = Proc::new("/");
    let args = argv.skip(1).collect::<Vec<_>>();
    let args = args
        .iter()
        .map(|a| a.as_encoded_bytes())
        .collect::<Vec<_>>();
    let work = || {
        let mut err = bu_sys::messages().lock();
        let done = command::run(
            &p,
            &args,
            &mut io::stdin().lock(),
            &mut bu_sys::stdout(),
            &mut err,
            bu_sys::process::kill,
        );
        done.unwrap_or_else(|e| {
            let _ = writeln!(err, "fuser: {}", bu_diag::file_error(&e));
            1
        })
    };
    bu_holds::patience::beside(&p, work).into()
}
#[cfg(test)]
mod tests;
