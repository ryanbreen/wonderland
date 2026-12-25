#![forbid(unsafe_code)]
mod command;
use bu_proc::Proc;
use std::io::{self, Write};

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    bu_sys::quiet_sigpipe();
    let args = argv.skip(1).collect::<Vec<_>>();
    let args = args
        .iter()
        .map(|a| a.as_encoded_bytes())
        .collect::<Vec<_>>();
    let mut err = bu_sys::messages().lock();
    match command::run(
        &Proc::new("/"),
        &args,
        &mut io::stdin().lock(),
        &mut bu_sys::stdout(),
        &mut err,
        bu_sys::process::kill,
    ) {
        Ok(s) => s.into(),
        Err(e) => {
            let _ = writeln!(err, "fuser: {}", bu_diag::file_error(&e));
            1.into()
        }
    }
}
#[cfg(test)]
mod tests;
