//! Byte-oriented FTP command interpreter.
#![forbid(unsafe_code)]
mod client;
mod input;
mod names;
mod netrc;
mod table;
mod transfer;
mod typing;

use bu_opt::{Arg, Spec};
use bu_sys::signal::{sigaction, Sigaction, SIGINT};
use client::Client;
use input::Input;
use std::{
    ffi::OsString,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const HELP: &str = "Usage: ftp [OPTION...] [[USER@]HOST [PORT]]
Move files to and from an FTP server.

  -4, --ipv4                 connect to IPv4 addresses only
  -6, --ipv6                 connect to IPv6 addresses only
  -A, --active               let the server connect for each transfer, as it
                             does without an option
  -d, --debug                show the commands for the server
  -e, --no-edit              read plain lines, without editing or a history
  -g, --no-glob              take the names of files as they are
  -i, --no-prompt            do not ask before each file of several
  -n, --no-login             leave the login to the user command
  -N, --netrc=FILE           read FILE and not .netrc in the home directory
      --prompt[=TEXT]        show a prompt even without a terminal
  -p, --passive              connect to the server for each transfer
  -t, --trace                let the system record the packets
  -v, --verbose              show all replies and the speed of transfers
  -?, --help                 show this help
      --usage                show the options in short
  -V, --version              show the version

The command help lists the commands.";

const USAGE: &str = "Usage: ftp [-46Adeginptv?V] [-N FILE] [--ipv4] [--ipv6] [--active] [--debug]
            [--no-edit] [--no-glob] [--no-prompt] [--no-login] [--netrc=FILE]
            [--prompt[=TEXT]] [--passive] [--trace] [--verbose] [--help]
            [--usage] [--version] [[USER@]HOST [PORT]]";

const OPTIONS: &[Spec] = &[
    Spec::new("ipv4", Some('4'), Arg::Flag),
    Spec::new("ipv6", Some('6'), Arg::Flag),
    Spec::new("active", Some('A'), Arg::Flag),
    Spec::new("debug", Some('d'), Arg::Flag),
    Spec::new("no-edit", Some('e'), Arg::Flag),
    Spec::new("no-glob", Some('g'), Arg::Flag),
    Spec::new("no-prompt", Some('i'), Arg::Flag),
    Spec::new("no-login", Some('n'), Arg::Flag),
    Spec::new("netrc", Some('N'), Arg::Required),
    Spec::new("prompt", None, Arg::Optional),
    Spec::new("passive", Some('p'), Arg::Flag),
    Spec::new("trace", Some('t'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("help", Some('?'), Arg::Flag),
    Spec::new("usage", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

fn run(args: &[OsString], passive: bool) -> io::Result<ExitCode> {
    let input = Input::new()?;
    let mut prompt = input.terminal.then(|| b"ftp> ".to_vec());
    let mut client = Client::new(input);
    let mut edit = true;
    let set = &mut client.set;
    set.verbose = client.input.terminal;
    set.passive = passive;
    let (parsed, result) = bu_opt::getopt_partial(OPTIONS, args);
    for option in parsed.options {
        match option.name {
            "ipv4" => set.family = Some(true),
            "ipv6" => set.family = Some(false),
            "active" => set.passive = false,
            "debug" => set.debug = 1,
            "no-edit" => edit = false,
            "no-glob" => set.glob = false,
            "no-prompt" => set.ask = false,
            "no-login" => client.login = false,
            "netrc" => client.netrc = option.value.map(Into::into),
            "prompt" => {
                let text = option.value.map(|text| text.as_bytes().to_vec());
                prompt = Some(text.unwrap_or_else(|| b"ftp> ".to_vec()));
            }
            "passive" => set.passive = true,
            "trace" => set.trace = true,
            "verbose" => set.verbose = true,
            "help" => return writeln!(bu_sys::stdout(), "{HELP}").map(|()| ExitCode::SUCCESS),
            "usage" => return writeln!(bu_sys::stdout(), "{USAGE}").map(|()| ExitCode::SUCCESS),
            _ => {
                bu_diag::print_version("ftp", env!("CARGO_PKG_VERSION"))?;
                return Ok(ExitCode::SUCCESS);
            }
        }
    }
    if let Err(error) = result {
        // The message holds the option as it is.
        let text = [
            b"ftp: ",
            error.as_bytes(),
            b"\nTry 'ftp --help' or 'ftp --usage' for more information.\n",
        ];
        bu_sys::messages().write_all(&text.concat())?;
        return Ok(ExitCode::from(64));
    }
    sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
    if edit {
        client.input.edit()?;
    }
    if !parsed.operands.is_empty() {
        let words = parsed.operands.iter().map(|word| word.as_bytes().to_vec());
        if !client.start(&words.collect::<Vec<_>>())? {
            return Ok(ExitCode::SUCCESS);
        }
    }
    loop {
        let line = match client.input.command(prompt.as_deref().unwrap_or_default()) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            line => line?,
        };
        let go = match line {
            Some(line) => client.run(&line),
            None => {
                if prompt.is_some() && !client.input.edits() {
                    writeln!(bu_sys::stdout())?;
                }
                client.run(b"quit")
            }
        };
        match go {
            Ok(true) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => return result.map(|_| ExitCode::SUCCESS),
        }
    }
}

pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let name = argv.next().unwrap_or_default();
    // Debian has the command under this name too.
    let passive = name.as_bytes().rsplit(|b| *b == b'/').next() == Some(b"pftp");
    run(&argv.collect::<Vec<_>>(), passive).unwrap_or_else(|error| {
        bu_sys::eprintln!("ftp: {}", bu_diag::file_error(&error));
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn help_lists_every_option() {
        assert_eq!(bu_opt::unlisted(super::OPTIONS, super::HELP), [""; 0]);
    }
}
