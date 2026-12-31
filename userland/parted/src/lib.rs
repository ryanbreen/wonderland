//! Partition a disk or an image file. Each command writes its change at once.
#![forbid(unsafe_code)]
mod disk;
mod help;
mod kind;
mod place;
mod rescue;
mod room;
mod session;
mod show;
mod start;
mod talk;
mod typing;
mod unit;
mod words;

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use session::{Align, Session};
use show::Form;
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

const OPTIONS: &[Spec] = &[
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("machine", Some('m'), Arg::Flag),
    Spec::new("json", Some('j'), Arg::Flag),
    Spec::new("script", Some('s'), Arg::Flag),
    Spec::new("fix", Some('f'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
    Spec::new("align", Some('a'), Arg::Required),
];

const USAGE: &str = "Usage: parted [OPTIONS] [DISK [COMMAND [WORDS]]...]
Show or change the partition table of a disk or an image file.
Without a command, ask for commands. Each command writes its change at once.
  -a, --align KIND   How to align new partitions: none, cylinder, minimal, or
                     optimal, which is the default
  -f, --fix          In a script, repair a table that does not use all of the disk
  -j, --json         Show tables as JSON
  -l, --list         Show the tables of all disks
  -m, --machine      Show tables for a program, with colons between the fields
  -s, --script       Never ask a question
  -h, --help         Show this guide
  -v, --version      Show the version
A number with a minus counts from the end of the disk. Put -- before the first.
Commands:
";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("parted");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => return diag.usage_os(&e, 1),
    };
    let mut align = Align::Optimal;
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(&help_text(), 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "align" => match Align::read(o.value.unwrap_or_default()) {
                Ok(kind) => align = kind,
                Err(e) => return diag.error(e, 1),
            },
            _ => {}
        }
    }
    let has = |name| parsed.options.iter().any(|o| o.name == name);
    let form = match (has("json"), has("machine")) {
        (true, _) => Form::Json,
        (_, true) => Form::Machine,
        _ => Form::Table,
    };
    let mut session = Session::new(has("script"), has("fix"), align, form);
    let status = match has("list") {
        true => session.list(),
        false => session.run(&parsed.operands),
    };
    let flushed = io::stdout().flush().and_then(|()| bu_sys::stdout().flush());
    match (status, flushed) {
        (Err(e), _) | (Ok(0), Err(e)) => diag.error(e, 1),
        (Ok(status), _) => status.into(),
    }
}

fn help_text() -> String {
    let mut text = USAGE.as_bytes().to_vec();
    let _ = help::list(&mut text);
    String::from_utf8_lossy(&text).into_owned()
}
