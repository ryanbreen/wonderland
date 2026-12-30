#![forbid(unsafe_code)]
use bu_netcfg::*;
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    os::unix::ffi::OsStrExt,
};
mod change;

const HELP: &str = "Usage: route [-nNvee] [-FC] [-4] [-6] [-A FAMILY]
       route [-4] [-6] {add|del} [-net|-host] DEST [WORD]...
List the kernel's IPv4 routes, or change one path. DEST is default, a host, or a
network with its LENGTH after a slash.
  -n, --numeric         show addresses as numbers
  -e, --extend          show the netstat columns, or all of them with -ee
  -4, --inet            IPv4, the default
  -6, --inet6           IPv6
  -A FAMILY[,FAMILY]    inet or inet6
  -F, --fib             show the routes, as without it
  -C, --cache           show the cache of routes, which Linux keeps empty
  -N, --symbolic        accepted, with nothing to change
  -v, --verbose         accepted, with nothing to add
  -V, --version         show the version
  -h, --help            show this text
Words for add and del:
  gw ADDRESS            the next hop
  netmask MASK          the mask of a network
  metric N              the metric
  mss N, window N, irtt N
                        the largest packet, the TCP window, and the first round
                        trip in milliseconds
  reject                refuse what goes there
  mod, dyn, reinstate   set a flag
  [dev] IFACE           the interface";

const TABLE: &[Spec] = &[
    Spec::new("cache", Some('C'), Arg::Flag),
    Spec::new("extend", Some('e'), Arg::Flag),
    Spec::new("fib", Some('F'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("inet", Some('4'), Arg::Flag),
    Spec::new("inet6", Some('6'), Arg::Flag),
    Spec::new("numeric", Some('n'), Arg::Flag),
    Spec::new("symbolic", Some('N'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::new("", Some('A'), Arg::Required),
];

/// How long a name server has to name one address.
const NAME_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

pub fn main(args: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    entry("route", env!("CARGO_PKG_VERSION"), HELP, args, run)
}
/// Refuse with one line, as a mistake in the words.
fn mistake(text: &str) -> std::io::Error {
    let more = "Try 'route --help' for more information.";
    refuse(format!("route: {text}\n{more}\n"), 3)
}
fn run(n: &mut Net, a: Args, w: &mut dyn Write) -> Result<()> {
    let args: Vec<_> = a.iter().map(|a| OsStr::from_bytes(a).to_owned()).collect();
    let posix = std::env::var_os("POSIXLY_CORRECT").is_some();
    // These two are words of a change, and begin with one dash.
    let kind = |word: &[u8]| matches!(word, b"-net" | b"-host");
    let parsed = bu_opt::parse_native(TABLE, &args, posix, kind).map_err(|e| {
        let more = b"\nTry 'route --help' for more information.\n";
        refuse([b"route: ", e.as_bytes(), more].concat(), 3)
    })?;
    let mut families = vec![];
    let (mut numeric, mut fib, mut cache, mut extend) = (false, false, false, 0);
    for option in &parsed.options {
        match option.name {
            "help" => return writeln!(w, "{HELP}"),
            "version" => {
                let line = bu_diag::version_line("route", env!("CARGO_PKG_VERSION"));
                return writeln!(w, "{line}");
            }
            "cache" => cache = true,
            "fib" => fib = true,
            "extend" => extend += 1,
            "numeric" => numeric = true,
            name @ ("inet" | "inet6") => families.push(name),
            "" => families.extend(bu_netcfg::families(
                option.value.unwrap_or_default().as_bytes(),
            )?),
            _ => (),
        }
    }
    for family in &families {
        if *family == "unix" {
            return Err(refuse("No routing for address family `unix'.\n", 3));
        }
        if !matches!(*family, "inet" | "inet6") {
            let text = format!("route: the address family `{family}' is not supported\n");
            return Err(refuse(text, 1));
        }
    }
    let mut seen = vec![];
    families.retain(|f| {
        !seen.contains(f) && {
            seen.push(*f);
            true
        }
    });
    if families.is_empty() {
        families.push("inet")
    }
    let inet6 = families.contains(&"inet6");
    if let Some((verb, words)) = parsed.operands.split_first() {
        let words: Vec<_> = words.iter().map(|w| w.as_bytes()).collect();
        let family = if inet6 { "inet6" } else { "inet" };
        let add = match verb.as_bytes() {
            _ if families.len() > 1 => {
                return Err(mistake("a change takes one address family"));
            }
            b"add" | b"del" if cache => {
                let text = format!("Modifying `{family}' routing cache not supported\n");
                return Err(refuse(text, 3));
            }
            b"flush" => {
                let text = format!("Flushing `{family}' routing table not supported\n");
                return Err(refuse(text, 3));
            }
            b"add" => true,
            b"del" => false,
            _ => return Err(mistake("the first word must be add or del")),
        };
        return change::change(n, add, inet6, &words);
    }
    n.take_host_tables();
    let ask = bu_dns::names::asker(NAME_WAIT);
    let names = if numeric {
        Names::numeric()
    } else {
        Names::load(n, ask)?
    };
    let routing = Routing {
        names: &names,
        columns: match extend {
            0 => Columns::Metric,
            1 => Columns::Sizes,
            _ => Columns::Both,
        },
        families: &families,
        table: fib || !cache,
        cache,
    };
    if !routing.print(n, w)? {
        w.flush()?;
        return Err(refuse("", 1));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn help_names_every_option() {
    assert_eq!(bu_opt::unlisted(TABLE, HELP), Vec::<String>::new());
}
