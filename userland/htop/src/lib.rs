//! htop(1): the processes and the meters of the system on one screen.
#![forbid(unsafe_code)]
mod app;
mod cells;
mod cgroup;
mod delays;
mod fields;
mod keys;
mod list;
mod meters;
mod number;
mod options;
mod panel;
mod process;
mod screens;
mod settings;
mod setup;
mod system;
mod theme;

use app::{App, End};
use bu_proc::Proc;
use options::Run;
use settings::Settings;
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};
use system::System;

const NAME: bu_diag::Diagnostics<'static> = bu_diag::Diagnostics("htop");

/// Runs htop with argv, whose first item is the program name.
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let proc = Proc::new(std::env::var_os("HTOP_ROOT").unwrap_or("/".into()));
    let wanted = match options::read(argv.skip(1), &proc) {
        Ok(Run::Help) => return NAME.report_help(options::HELP, 0),
        Ok(Run::Version) => return NAME.report_version(env!("CARGO_PKG_VERSION"), 0),
        Ok(Run::Columns) => return NAME.report_help(&options::columns(proc.native()), 0),
        Ok(Run::Screen(wanted)) => wanted,
        Err(message) => {
            let _ = io::stderr().write_all(&[message.as_encoded_bytes(), b"\n"].concat());
            return ExitCode::FAILURE;
        }
    };
    let mut system = System::default();
    system.read(&proc, &[], 0.);
    let mut settings = Settings::new(system.processors(), proc.native());
    settings.load();
    wanted.apply(&mut settings);
    let mut app = match App::new(proc, system, settings, wanted.asked) {
        Ok(app) => app,
        Err(e) => {
            bu_sys::eprintln!("htop: {e}");
            return ExitCode::FAILURE;
        }
    };
    let end = app.run();
    app.close();
    match end {
        Err(End::Failed(e)) => {
            bu_sys::eprintln!("htop: {}", bu_diag::file_error(&e));
            return ExitCode::FAILURE;
        }
        Err(End::Signal(signal)) => {
            use bu_sys::signal::{SIGINT, SIGQUIT, SIGTERM};
            let names = [
                (SIGINT, "Interrupt"),
                (SIGQUIT, "Quit"),
                (SIGTERM, "Terminated"),
            ];
            if let Some((_, name)) = names.iter().find(|n| n.0 == signal) {
                bu_sys::eprintln!("A signal {signal} ({name}) was received, exiting without persisting settings to htoprc.");
                return ExitCode::SUCCESS;
            }
            // The terminal is gone, or the reader of what goes to it.
            return ExitCode::FAILURE;
        }
        _ => (),
    }
    if app.settings.changed {
        if let Err(e) = app.settings.save() {
            let path = app.settings.path().unwrap_or("htoprc".as_ref());
            let e = bu_diag::file_error(&e);
            bu_sys::eprintln!("Can not save configuration to {}: {e}", path.display());
        }
    }
    ExitCode::SUCCESS
}
