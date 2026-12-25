//! The user's side of the network terminal of RFC 854.
#![forbid(unsafe_code)]
mod client;
mod commands;
mod environ;
mod keys;
mod options;
mod session;
mod tables;
mod terminal;
mod trace;

use bu_opt::{Arg, Spec};
use bu_sys::signal::{kill, SIGPIPE};
use client::{Client, Way};
use commands::Next;
use environ::Environ;
use session::Session;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    process::ExitCode,
};

const HELP: &str = "Usage: telnet [OPTION...] [HOST [PORT]]
Use a terminal on another computer, or talk to one of its services.

  -4, --ipv4                 connect to IPv4 addresses only
  -6, --ipv6                 connect to IPv6 addresses only
  -8, --binary               ask for all 8 bits in both directions
  -a, --login                send the name of the user
  -b, --bind=ADDRESS         connect from this address
  -c, --no-rc                do not read .telnetrc in the home directory
  -d, --debug                let the system record the packets
  -e, --escape=CHAR          the key that leads to the commands; none if empty
  -E, --no-escape            have no such key
  -K, --no-login             do not send the name of the user
  -l, --user=USER            send this name
  -L, --binary-output        ask for all 8 bits on the way out
  -n, --trace=FILE           write what the commands trace to FILE
  -r, --rlogin               have the key ~ at the start of a line, as rlogin
  -X, --disable-auth=TYPE    do not use this type of authentication
  -?, --help                 show this help
      --usage                show the options in short
  -V, --version              show the version

Without a HOST, telnet asks for commands. The command help lists them.";

const USAGE: &str =
    "Usage: telnet [-468acdEKLr?V] [-b ADDRESS] [-e CHAR] [-l USER] [-n FILE] [-X TYPE]
            [--ipv4] [--ipv6] [--binary] [--login] [--bind=ADDRESS] [--no-rc]
            [--debug] [--escape=CHAR] [--no-escape] [--no-login] [--user=USER]
            [--binary-output] [--trace=FILE] [--rlogin] [--disable-auth=TYPE]
            [--help] [--usage] [--version] [HOST [PORT]]";

const OPTIONS: &[Spec] = &[
    Spec::new("ipv4", Some('4'), Arg::Flag),
    Spec::new("ipv6", Some('6'), Arg::Flag),
    Spec::new("binary", Some('8'), Arg::Flag),
    Spec::new("login", Some('a'), Arg::Flag),
    Spec::new("bind", Some('b'), Arg::Required),
    Spec::new("no-rc", Some('c'), Arg::Flag),
    Spec::new("debug", Some('d'), Arg::Flag),
    Spec::new("escape", Some('e'), Arg::Required),
    Spec::new("no-escape", Some('E'), Arg::Flag),
    Spec::new("no-login", Some('K'), Arg::Flag),
    Spec::new("user", Some('l'), Arg::Required),
    Spec::new("binary-output", Some('L'), Arg::Flag),
    Spec::new("trace", Some('n'), Arg::Required),
    Spec::new("rlogin", Some('r'), Arg::Flag),
    Spec::new("disable-auth", Some('X'), Arg::Required),
    Spec::new("encrypt", Some('x'), Arg::Flag),
    Spec::new("realm", Some('k'), Arg::Required),
    Spec::new("help", Some('?'), Arg::Flag),
    Spec::new("usage", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

fn run(args: &[OsString]) -> io::Result<ExitCode> {
    let input = terminal::Input::new()?;
    let host = bu_sys::system_fields().map_or_else(|_| Vec::new(), |[_, name, ..]| name.into_vec());
    let variables = Environ::new(std::env::vars_os(), &host);
    let kind = variables.value(b"TERM").filter(|kind| !kind.is_empty());
    let kind = kind.unwrap_or(b"unknown").to_ascii_uppercase();
    let mut session = Session::new(input.terminal, variables, kind);
    if let Some(terminal) = &input.terminal {
        session.speed = terminal::speed(terminal);
    }
    let mut client = Client {
        own: session.variables.clone(),
        session,
        input,
        link: None,
        host: Vec::new(),
        single: false,
        way: Way::default(),
        given: Way::default(),
        binary: [false; 2],
        hidden: false,
        ending: false,
        received: 0,
    };
    let (parsed, result) = bu_opt::getopt_partial(OPTIONS, args);
    for option in parsed.options {
        let value = option.value.map(|value| value.as_bytes().to_vec());
        let value = value.unwrap_or_default();
        let session = &mut client.session;
        match option.name {
            "ipv4" => client.given.four = Some(true),
            "ipv6" => client.given.four = Some(false),
            "binary" => client.binary = [true; 2],
            "binary-output" => client.binary[1] = true,
            "login" => session.toggles.login = true,
            "user" => {
                session.toggles.login = true;
                client.given.user = Some(value);
            }
            "no-login" => session.toggles.login = false,
            "bind" => client.given.local = Some(value),
            "no-rc" => session.toggles.skip = true,
            "debug" => session.toggles.debug = true,
            "escape" => {
                let key = keys::parse(&value);
                let rlogin = session.keys.rlogin != 0;
                let name = if rlogin { "rlogin escape" } else { "escape" };
                *match rlogin {
                    true => &mut session.keys.rlogin,
                    false => &mut session.keys.escape,
                } = key;
                let text = format!("Telnet {name} character is '{}'.\n", keys::show(key));
                terminal::say(text.as_bytes())?;
            }
            "no-escape" => {
                session.keys.escape = 0;
                session.keys.rlogin = 0;
            }
            "trace" => client.trace_to(&value)?,
            "rlogin" => {
                session.keys.rlogin = b'~';
                session.toggles.login = true;
            }
            // The one that Debian's telnet has is not here, so it is not used.
            "disable-auth" => {}
            "encrypt" => return Err(io::Error::other("encryption is not supported")),
            "realm" => return Err(io::Error::other("Kerberos is not supported")),
            "help" => return writeln!(bu_sys::stdout(), "{HELP}").map(|()| ExitCode::SUCCESS),
            "usage" => return writeln!(bu_sys::stdout(), "{USAGE}").map(|()| ExitCode::SUCCESS),
            _ => {
                bu_diag::print_version("telnet", env!("CARGO_PKG_VERSION"))?;
                return Ok(ExitCode::SUCCESS);
            }
        }
    }
    if let Err(error) = result {
        // The message holds the option as it is.
        let text = [
            b"telnet: ",
            error.as_bytes(),
            b"\nTry 'telnet --help' or 'telnet --usage' for more information.\n",
        ];
        bu_sys::messages().write_all(&text.concat())?;
        return Ok(ExitCode::from(64));
    }
    if parsed.operands.len() > 2 {
        return Err(io::Error::other("too many arguments"));
    }
    let result = talk(&mut client, &parsed.operands);
    // The signals have their usual meaning again.
    client.link = None;
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
    {
        // Nobody reads the output, which ends this as it does any program in a pipeline.
        kill(std::process::id() as i32, SIGPIPE)?;
    }
    result
}

fn talk(client: &mut Client, operands: &[&OsStr]) -> io::Result<ExitCode> {
    let mut next = Next::Stay;
    if let Some(host) = operands.first() {
        client.single = true;
        client.way = client.given.clone();
        let port = operands.get(1).map(|port| port.as_bytes());
        next = client.open(host.as_bytes(), port)?;
        match next {
            Next::Stay => return Ok(ExitCode::FAILURE),
            Next::Exit => return Ok(ExitCode::SUCCESS),
            Next::Resume => {}
        }
    }
    let result = client.run(next);
    client.input.apply(None);
    result.map(|()| ExitCode::SUCCESS)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    run(&argv.skip(1).collect::<Vec<_>>()).unwrap_or_else(|error| {
        bu_sys::eprintln!("telnet: {}", bu_diag::file_error(&error));
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn help_lists_every_option() {
        // These two are only there to be refused.
        let left = bu_opt::unlisted(super::OPTIONS, super::HELP);
        assert_eq!(left, ["--encrypt", "-x", "--realm", "-k"]);
    }
}
