//! gpgv(1): check signatures with the keys of keyrings that hold nothing but trusted ones. Written
//! from the manual page, the RFCs, and what the program of Debian prints.
#![forbid(unsafe_code)]

use bu_pgp::{
    files::{self, Target},
    keyblock::Rules,
    options::{flag, parse, value, Known},
    packet::Packets,
    ring::{Ring, Rings},
    say::{shown, Console, Result},
    verify::{Checker, Shows, Task},
};
use std::{ffi::OsString, path::PathBuf, process::ExitCode};

const OPTIONS: &[Known] = &[
    flag("verbose").or('v'),
    flag("quiet").or('q'),
    value("keyring"),
    value("output").or('o'),
    flag("ignore-time-conflict"),
    value("status-fd"),
    value("logger-fd"),
    value("log-file"),
    value("homedir"),
    value("weak-digest"),
    flag("enable-special-filenames"),
    value("debug"),
    value("assert-pubkey-algo"),
    flag("help").or('h'),
    flag("version"),
    flag("warranty"),
    flag("dump-option-table"),
    flag("dump-options"),
];
const HELP: &str = "\
Usage: gpgv [OPTION]... [FILE]...
Check signatures with the keys of a keyring, all of which are trusted.

With one FILE, check a signed message, or with no FILE one from standard input.
With more, the first FILE has the signatures of what is in the others, where a
hyphen is standard input.

  -v, --verbose                 also tell how a signature was made
  -q, --quiet                   say less
      --keyring FILE            take the keys from FILE, which is in the home
                                folder unless it has a slash (default:
                                trustedkeys.kbx, or else trustedkeys.gpg)
  -o, --output FILE             write the text of a signed message to FILE
      --ignore-time-conflict    take a signature that is older than its key
      --status-fd N             write lines for a program to descriptor N
      --logger-fd N             write messages to descriptor N
      --log-file FILE           write messages to FILE, with their time
      --homedir FOLDER          look for keyrings in FOLDER
      --weak-digest NAME        reject signatures with the hash NAME
      --assert-pubkey-algo LIST only take signatures by keys of these kinds,
                                as in rsa3072,ed25519 or >=rsa2048
      --enable-special-filenames
                                let -&N as a FILE stand for descriptor N
      --help                    show this help and exit
      --version                 show the version and exit
      --warranty                show the license and exit
      --dump-options            list the options and exit

The exit status is 0 if every signature is good, 1 if one is bad, and 2 for
other trouble.
";

pub fn main(args: std::env::ArgsOs) -> ExitCode {
    let con = Console::new("gpgv");
    let code = run(args.skip(1), &con).unwrap_or_else(|why| {
        con.log(why);
        2
    });
    ExitCode::from(code)
}
/// How the program ends, or a line that ends it.
fn run(args: impl Iterator<Item = OsString>, con: &Console) -> std::result::Result<u8, String> {
    let (given, operands) = parse(OPTIONS, args)?;
    let mut rules = Rules::new(false);
    let (mut rings, mut kinds) = (Vec::new(), Vec::new());
    let (mut home, mut output, mut special) = (None, None, false);
    for own in &given {
        let value = &own.value;
        match own.name {
            "verbose" => con.verbose.set(con.verbose.get().saturating_add(1)),
            "quiet" => con.quiet.set(true),
            "keyring" => rings.push(value),
            "output" => output = Some(value),
            "ignore-time-conflict" => rules.any_time = true,
            "status-fd" | "logger-fd" | "log-file" => files::channel(own.name, value, con)?,
            "homedir" => home = Some(&value[..]),
            "weak-digest" => rules.weak.push(files::weak(value)?),
            "enable-special-filenames" => special = true,
            "assert-pubkey-algo" => {
                let list = value.to_string_lossy();
                kinds.extend(
                    list.split([',', ' '])
                        .filter(|own| !own.is_empty())
                        .map(String::from),
                );
            }
            "help" => con.out(HELP),
            "version" => con.line(format!(
                "{}\n\n{}",
                bu_diag::version_line("gpgv", env!("CARGO_PKG_VERSION")),
                bu_diag::LICENSE.trim_end()
            )),
            "warranty" => con.out(bu_diag::LICENSE),
            "dump-options" | "dump-option-table" => {
                for own in OPTIONS {
                    con.line(format!("--{}", own.name));
                }
            }
            _ => {}
        }
        if matches!(own.name, "help" | "version" | "warranty") || own.name.starts_with("dump") {
            return Ok(con.code());
        }
    }
    let folder = files::folder(home);
    let mut paths: Vec<PathBuf> = rings
        .iter()
        .map(|own| files::keyring(own, &folder))
        .collect();
    if paths.is_empty() {
        let usual = ["trustedkeys.kbx", "trustedkeys.gpg"].map(|own| folder.join(own));
        let there = usual.iter().find(|own| own.exists());
        paths.push(there.unwrap_or(&usual[0]).clone());
    }
    let mut keys = Rings::default();
    for path in paths {
        match Ring::open(&path) {
            Ok(own) => keys.0.push(own),
            Err(e) => {
                let path = shown(path.as_os_str().as_encoded_bytes());
                let why = bu_diag::file_error(&e);
                con.error(format_args!("keyblock resource '{path}': {why}"));
            }
        }
    }
    let checker = Checker {
        con,
        rules: &rules,
        rings: &keys,
        trust: None,
        renews: false,
        shows: Shows::default(),
        signers: Vec::new(),
        kinds,
        most: None,
        secrets: None,
        finds: None,
    };
    if let Err(e) = check(&checker, &operands, output, special) {
        con.error(format_args!("verify signatures failed: {}", e.text));
    }
    let code = con.code();
    // A bad signature is worse than other trouble.
    Ok(if con.is_bad() { 1 } else { code })
}
fn check(
    checker: &Checker<'_>,
    operands: &[OsString],
    output: Option<&OsString>,
    special: bool,
) -> Result<()> {
    let con = checker.con;
    let hyphen = OsString::from("-");
    let first = operands.first().unwrap_or(&hyphen);
    let from = files::input(first, special).inspect_err(|e| {
        let name = shown(first.as_encoded_bytes());
        con.error(format_args!("can't open '{name}': {}", e.text));
    })?;
    let mut packets = Packets::new(from, true);
    let data = operands.get(1..).unwrap_or_default();
    let mut open = || checker.data(data, special);
    if !data.is_empty() {
        return checker.detached(&mut packets, &mut open);
    }
    let mut out = |_: &_| -> Result<Option<Box<dyn Target>>> {
        let open = |path: &OsString| files::output(path, special, con);
        output.map(open).transpose()
    };
    checker.message(&mut packets, Task::Verify(&mut out), &mut open)
}

#[test]
fn help_names_every_option() {
    for own in OPTIONS {
        let hidden = matches!(own.name, "debug" | "dump-option-table");
        assert_eq!(
            HELP.contains(&format!("--{}", own.name)),
            !hidden,
            "{}",
            own.name
        );
    }
}
