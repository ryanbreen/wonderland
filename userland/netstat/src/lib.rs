#![forbid(unsafe_code)]
use bu_netcfg::*;
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    time::Duration,
};
mod groups;
mod sockets;
mod stats;

const HELP: &str = "Usage: netstat [-vWnNceopal] [-t] [-u] [-U] [-w] [-x] [-4] [-6] [-A FAMILY]
       netstat -r [-nvecFC] [-4] [-6] [-A FAMILY]
       netstat -i [-aec]
       netstat -g [-nc] [-4] [-6]
       netstat -s [-tuUwS] [-6]
List sockets, or show what the kernel knows of the network. Without an option,
show the sockets that are connected, of the Internet and of the host itself.
What to show:
  -r, --route           the routes
  -i, --interfaces      the interfaces and their counters
  -g, --groups          the multicast groups
  -s, --statistics      the counters of each protocol
Which sockets:
  -t, --tcp  -u, --udp  -U, --udplite  -S, --sctp  -w, --raw  -x, --unix
  -4, --inet, --ip, --tcpip  -6, --inet6
  -A, --protocol FAMILY[,FAMILY]
                        inet, inet6, or unix
  -a, --all             all, connected or not
  -l, --listening       the ones that wait for a connection
How to show them:
  -n, --numeric         addresses, ports, and users as numbers
  --numeric-hosts, --numeric-ports, --numeric-users
                        one of these as numbers
  -p, --programs        the process and its program
  -e, --extend          the user and the inode, or more columns
  -o, --timers          the timer
  -W, --wide            addresses in full
  -c, --continuous      again each second
  -F, --fib             the routes, as without it
  -C, --cache           the cache of routes, which Linux keeps empty
  -v, --verbose         also say which families are not there
  -N, --symbolic        the hosts of SCTP sockets as numbers
  -V, --version         show the version
  -h, --help            show this text
The options -M, -Z, -2, -f, --masquerade, --context, --l2cap, --rfcomm,
  --bluetooth, --ipx, --ax25, --x25, --netrom, and --rose are refused.
The families --appletalk and --ddp are accepted, and show nothing.";

const fn flag(name: &'static str, short: Option<char>) -> Spec {
    Spec::new(name, short, Arg::Flag)
}
/// In the order that an unclear abbreviation lists them.
const TABLE: &[Spec] = &[
    flag("all", Some('a')),
    flag("appletalk", None),
    flag("ax25", None),
    flag("bluetooth", None),
    flag("cache", Some('C')),
    flag("context", Some('Z')),
    flag("continuous", Some('c')),
    flag("ddp", None),
    flag("extend", Some('e')),
    flag("fib", Some('F')),
    flag("groups", Some('g')),
    flag("help", Some('h')),
    flag("inet", Some('4')),
    flag("inet6", Some('6')),
    flag("interfaces", Some('i')),
    flag("ip", None),
    flag("ipx", None),
    flag("l2cap", Some('2')),
    flag("listening", Some('l')),
    flag("masquerade", Some('M')),
    flag("netrom", None),
    flag("numeric", Some('n')),
    flag("numeric-hosts", None),
    flag("numeric-ports", None),
    flag("numeric-users", None),
    Spec::new("protocol", Some('A'), Arg::Required),
    flag("programs", Some('p')),
    flag("rose", None),
    flag("route", Some('r')),
    flag("raw", Some('w')),
    flag("rfcomm", Some('f')),
    flag("sctp", Some('S')),
    flag("statistics", Some('s')),
    flag("symbolic", Some('N')),
    flag("tcpip", None),
    flag("tcp", Some('t')),
    flag("timers", Some('o')),
    flag("unix", Some('x')),
    flag("udp", Some('u')),
    flag("udplite", Some('U')),
    flag("verbose", Some('v')),
    flag("version", Some('V')),
    flag("wide", Some('W')),
    flag("x25", None),
];

/// How long a name server has to name one address.
const NAME_WAIT: Duration = Duration::from_secs(2);

pub fn main(args: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    entry("netstat", env!("CARGO_PKG_VERSION"), HELP, args, run)
}
/// Refuse with one line, as a mistake in the words.
fn mistake(text: &[u8]) -> io::Error {
    let more = b"\nTry 'netstat --help' for more information.\n";
    refuse([b"netstat: ", text, more].concat(), 3)
}
fn unsupported(what: &str) -> io::Error {
    let text = format!("netstat: no support for `{what}' on this system.\n");
    refuse(text, 1)
}

/// The options, once they are read.
struct Options {
    set: Vec<&'static str>,
    /// The families, in the order that they were given.
    families: Vec<&'static str>,
    extend: usize,
}
impl Options {
    fn has(&self, name: &str) -> bool {
        self.set.contains(&name)
    }
    fn family(&self, name: &str) -> bool {
        self.families.contains(&name)
    }
    /// Whether something, such as hosts, is shown as numbers.
    fn numeric(&self, what: &str) -> bool {
        self.has("numeric") || self.has(what)
    }
    /// The protocols that were chosen, or none for all.
    fn protocols(&self) -> bool {
        ["tcp", "udp", "udplite", "raw", "sctp"]
            .iter()
            .any(|p| self.has(p))
    }
    fn names(&self, n: &Net) -> Result<Names> {
        if self.numeric("numeric-hosts") {
            return Ok(Names::numeric());
        }
        Names::load(n, bu_dns::names::asker(NAME_WAIT))
    }
}

fn run(n: &mut Net, a: Args, w: &mut dyn Write) -> Result<()> {
    let args: Vec<_> = a.iter().map(|a| OsStr::from_bytes(a).to_owned()).collect();
    // Other words are ignored, as the reference does.
    let parsed = bu_opt::getopt_native(TABLE, &args).map_err(|e| mistake(e.as_bytes()))?;
    let mut o = Options {
        set: vec![],
        families: vec![],
        extend: 0,
    };
    for option in &parsed.options {
        let family = match option.name {
            "help" => return writeln!(w, "{HELP}"),
            "version" => {
                let line = bu_diag::version_line("netstat", env!("CARGO_PKG_VERSION"));
                return writeln!(w, "{line}");
            }
            "protocol" => families(option.value.unwrap_or_default().as_bytes())?,
            "ip" | "tcpip" => vec!["inet"],
            name @ ("inet" | "inet6" | "unix" | "ipx" | "ax25" | "x25" | "netrom" | "rose") => {
                vec![name]
            }
            "extend" => {
                o.extend += 1;
                vec![]
            }
            name => {
                o.set.push(name);
                vec![]
            }
        };
        for name in family {
            if !o.families.contains(&name) {
                o.families.push(name)
            }
        }
    }
    let shown = ["route", "interfaces", "statistics", "masquerade"];
    if shown.iter().filter(|s| o.has(s)).count() > 1 {
        return Err(mistake(b"only one of -r, -i, -s, and -M can be used"));
    }
    if ["bluetooth", "l2cap", "rfcomm"].iter().any(|s| o.has(s)) {
        return Err(refuse(
            "netstat: the address family `bluetooth' is not supported\n",
            1,
        ));
    }
    if o.has("context") {
        let on = n.root.join("sys/fs/selinux/enforce").exists();
        let text = if on {
            "netstat: security contexts are not supported\n"
        } else {
            "SELinux is not enabled on this machine.\n"
        };
        return Err(refuse(text, 1));
    }
    if o.has("masquerade") {
        return Err(unsupported("ip_masquerade"));
    }
    // FreeBSD's kernel does not tell of these in a way that Linux's words fit.
    if cfg!(target_os = "freebsd") && !n.fixture() {
        if let Some(what) = ["groups", "timers"].iter().find(|s| o.has(s)) {
            return Err(unsupported(&format!("--{what}")));
        }
        if o.has("statistics") && o.family("inet6") {
            return Err(unsupported("--statistics --inet6"));
        }
        if o.has("interfaces") && o.extend > 0 {
            return Err(unsupported("--interfaces --extend"));
        }
        if o.has("route") && o.has("cache") {
            return Err(unsupported("--route --cache"));
        }
    }
    n.take_host_tables();
    if o.has("statistics") {
        return stats::print(n, &o, w);
    }
    if o.has("interfaces") {
        writeln!(w, "Kernel Interface table")?;
    }
    let names = o.names(n)?;
    loop {
        match () {
            _ if o.has("route") => routes(n, &o, &names, w)?,
            _ if o.has("interfaces") => {
                let list = Listing {
                    only: None,
                    all: o.has("all"),
                    table: (o.extend == 0).then_some("Iface             MTU    RX-OK RX-ERR RX-DRP RX-OVR    TX-OK TX-ERR TX-DRP TX-OVR Flg"),
                };
                list.print(n, w)?;
            }
            _ => sockets::print(n, &o, &names, w)?,
        }
        if !o.has("continuous") {
            return Ok(());
        }
        w.flush()?;
        std::thread::sleep(Duration::from_secs(1));
    }
}
fn routes(n: &Net, o: &Options, names: &Names, w: &mut dyn Write) -> Result<()> {
    let families = if o.families.is_empty() {
        &["inet"][..]
    } else {
        &o.families
    };
    for family in families {
        match *family {
            "inet" | "inet6" | "ddp" => (),
            "unix" => return Err(refuse("No routing for address family `unix'.\n", 3)),
            _ => {
                let text = format!("netstat: the address family `{family}' is not supported\n");
                return Err(refuse(text, 1));
            }
        }
    }
    let routing = Routing {
        names,
        columns: match o.extend {
            0 => Columns::Sizes,
            1 => Columns::Metric,
            _ => Columns::Both,
        },
        families,
        table: o.has("fib") || !o.has("cache"),
        cache: o.has("cache"),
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
