//! ip(8) and the address, link, route, neighbour, and rule manuals.
//!
//! A command asks the kernel over rtnetlink(7). An older Breenix's kernel has
//! no netlink: `fallback` builds the same messages from its proc(5) tables and
//! ioctls, so one printer serves both.
#![forbid(unsafe_code)]
mod addr;
mod addrlabel;
mod args;
mod encap;
mod extra;
mod fallback;
mod fou;
mod help;
mod kinds;
mod l2tp;
mod link;
mod macsec;
mod maddress;
mod monitor;
mod mptcp;
mod mroute;
mod names;
mod neigh;
mod netconf;
mod netns;
mod nexthop;
mod ntable;
mod out;
mod route;
mod rule;
mod save;
mod stats;
mod tcpmetrics;
mod token;
mod tunnel;
mod tunnels;
mod tuntap;
mod vf;
mod vrf;
mod wrap;
mod xfrm;

use args::*;
use bu_netcfg::kernel::{Message, Netlink, Request, DUMP};
use bu_netcfg::Names as Hosts;
use bu_netcfg::{entry, refuse, Args, Net, Refusal, Result};
use names::{Names, Set};
use out::{Color, Json, Paint, Printer};
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Read, Write};
use std::time::Duration;

/// How long a name server has for a name.
const NAME_WAIT: Duration = Duration::from_secs(2);

const HELP: &str = "Usage: ip [OPTION]... OBJECT [COMMAND [ARGUMENT]...]
       ip [-force] -batch FILE
Show, change, or watch the network's links, addresses, routes, and rules.

  address   show|add|change|replace|del|flush|save|restore|showdump
  link      show|set|add|del|property
  route     show|get|add|change|replace|append|del|flush|save|restore|showdump
  neigh     show|get|add|change|replace|del|flush
  rule      show|add|del|flush|save|restore
  mrule     show|add|del|flush|save|restore
  nexthop   show|get|add|replace|del|flush|bucket
  netns     list|add|attach|set|delete|identify|pids|exec|list-id|
            monitor
  tuntap    show|add|del
  maddress  show|add|del
  mroute    show
  netconf   show
  ntable    show|change
  stats     show|set
  tcp_metrics show|delete|flush
  token     list|get|set|del
  addrlabel list|add|del|flush
  vrf       show|identify|pids|exec
  xfrm      state|policy|monitor
  tunnel    show|add|change|del|6rd
  fou       show|add|del
  l2tp      show|add|del
  macsec    show|add|set|del|offload
  mptcp     endpoint|limits|monitor
  monitor   [OBJECT]...

  -4, -6, -0         use IPv4, IPv6, or link addresses only
  -f FAMILY          use inet, inet6, link, bridge, or mpls (-M)
  -s, -d             show statistics (twice for errors), or details
  -h, -iec           print statistics with units, or with powers of 1024
  -br, -o            print brief rows, or each record on one line
  -j, -p             print JSON, or JSON with indentation
  -c[=WHEN]          colour the output: always, auto, or never
  -r, -N             print host names, or numbers in place of names
  -echo              print what the kernel recorded for a change
  -t, -ts            print the time before each row of monitor
  -l COUNT           flush in at most COUNT rounds
  -n NETNS           work in the network namespace of this name
  -a                 delete or exec in every named network namespace
  -b FILE, -force    run commands from FILE, and go on after a failure
  -V                 print the version

ip OBJECT help lists the arguments of an object's commands.";

pub fn main(args: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    entry("ip", env!("CARGO_PKG_VERSION"), HELP, args, run)
}

#[derive(Clone, Default)]
struct Options {
    family: u8,
    stats: u8,
    details: bool,
    brief: bool,
    json: bool,
    pretty: bool,
    oneline: bool,
    /// Whether to print colors. Without the option, a terminal has them.
    color: Option<bool>,
    human: bool,
    iec: bool,
    numeric: bool,
    resolve: bool,
    echo: bool,
    /// Whether ip monitor prints the time, and in its short form.
    time: Option<bool>,
    force: bool,
    loops: Option<u32>,
    batch: Option<Vec<u8>>,
    /// The named network namespace that this command is in.
    network: Option<Vec<u8>>,
    /// Whether it also has the files of that namespace, among mounts of its
    /// own.
    dressed: bool,
    /// Every named namespace, for ip netns.
    all: bool,
    /// Whether this is one line of a batch.
    batched: bool,
    /// Print the version, whatever else is asked.
    version: bool,
}
impl Options {
    /// Read the options before the object. Each may be cut short to the
    /// letters ip(8) shows outside brackets, or to any longer prefix.
    fn read(&mut self, net: &Net, words: &mut Words) -> Result<()> {
        while let Some(word) = words.peek().filter(|w| w.starts_with(b"-")) {
            words.next();
            let unknown = || {
                say(
                    &[b"Option \"", word, b"\" is unknown, try \"ip -help\"."],
                    255,
                )
            };
            let option = word.strip_prefix(b"--").unwrap_or(&word[1..]);
            if let Some(when) = option
                .iter()
                .position(|&b| b == b'=')
                .filter(|&i| i > 0 && b"color".starts_with(&option[..i]))
                .map(|i| &option[i + 1..])
            {
                self.color = match when {
                    b"always" => Some(true),
                    b"never" => Some(false),
                    b"auto" => Some(io::stdout().is_terminal()),
                    _ => return Err(unknown()),
                };
                continue;
            }
            let is = |full: &str, least: usize| {
                option.len() >= least && full.as_bytes().starts_with(option)
            };
            match option {
                b"4" => self.family = INET,
                b"6" => self.family = INET6,
                b"0" => self.family = LINK,
                b"B" => self.family = BRIDGE,
                b"M" => self.family = MPLS,
                b"N" | b"Numeric" => self.numeric = true,
                _ if is("family", 1) => {
                    self.family = match words.given("family type")? {
                        b"inet" => INET,
                        b"inet6" => INET6,
                        b"link" => LINK,
                        b"bridge" => BRIDGE,
                        b"mpls" => MPLS,
                        other => return Err(wrong(other, "invalid protocol family")),
                    }
                }
                _ if is("force", 2) => self.force = true,
                _ if is("batch", 1) => self.batch = Some(words.given("batch file")?.into()),
                _ if is("brief", 2) => self.brief = true,
                _ if is("statistics", 1) => self.stats = self.stats.saturating_add(1),
                _ if is("details", 1) => self.details = true,
                _ if is("human-readable", 1) => self.human = true,
                _ if is("iec", 1) => self.iec = true,
                _ if is("json", 1) => self.json = true,
                _ if is("pretty", 1) => self.pretty = true,
                _ if is("oneline", 1) => self.oneline = true,
                _ if is("color", 1) => self.color = Some(true),
                _ if is("resolve", 1) => self.resolve = true,
                _ if is("echo", 3) => self.echo = true,
                _ if is("timestamp", 1) => self.time = Some(false),
                _ if is("tshort", 2) => self.time = Some(true),
                // The answer is read into a buffer that always holds it.
                _ if is("rcvbuf", 2) => {
                    let size = words.given("rcvbuf size")?;
                    if number(size).is_none() {
                        return Err(say(&[b"Invalid rcvbuf size '", size, b"'"], 255));
                    }
                }
                _ if is("loops", 1) => {
                    let word = words.given("loop count")?;
                    let n = number(word).ok_or_else(|| wrong(word, "loops value is invalid\n"));
                    self.loops = Some(n?)
                }
                _ if is("netns", 1) => {
                    let name = words.given("netns")?;
                    netns::enter(net, name)?;
                    self.network = Some(name.into())
                }
                _ if is("all", 1) => self.all = true,
                _ if is("Version", 1) => {
                    self.version = true;
                    break;
                }
                _ => return Err(unknown()),
            }
        }
        Ok(())
    }
}

/// Whether output has colors when no option says so: on a terminal, unless NO_COLOR is there.
fn colored() -> bool {
    std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) && io::stdout().is_terminal()
}

/// One command in progress.
struct Ip<'a> {
    net: &'a mut Net,
    w: &'a mut dyn Write,
    opt: Options,
    out: Printer,
    names: Names,
    /// The names of addresses, once -resolve needs one.
    hosts: OnceCell<Hosts>,
    /// The names and flags of the links seen so far, by index.
    links: BTreeMap<u32, (Vec<u8>, u32)>,
    /// The named network namespaces that have a number, once one is needed.
    namespaces: Option<Vec<(u32, Vec<u8>)>>,
    /// Leave the virtual functions of links out of what the kernel is asked.
    /// Whether the rules are those of multicast routes.
    multicast: bool,
    plain: bool,
    /// The batch that this command is a line of.
    lines: Option<&'a mut Batch>,
}

impl<'a> Ip<'a> {
    fn new(
        net: &'a mut Net,
        opt: Options,
        w: &'a mut dyn Write,
        lines: Option<&'a mut Batch>,
    ) -> Self {
        Self {
            net,
            w,
            out: Printer {
                json: opt.json,
                pretty: opt.pretty,
                oneline: opt.oneline,
                color: match opt.color.unwrap_or_else(colored) {
                    true => Color::of_terminal(),
                    false => Color::None,
                },
                ..Printer::default()
            },
            names: Names {
                numeric: opt.numeric,
                ..Names::default()
            },
            hosts: OnceCell::new(),
            opt,
            links: BTreeMap::new(),
            namespaces: None,
            plain: false,
            multicast: false,
            lines,
        }
    }
    /// The number of a family of generic netlink, for WHAT.
    fn generic(&mut self, family: &[u8], what: &str) -> Result<u16> {
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let missing = || say(&[b"ip: this kernel has no ", what.as_bytes()], 1);
        self.net.family(family)?.ok_or_else(missing)
    }
}

fn run(net: &mut Net, argv: Args, w: &mut dyn Write) -> Result<()> {
    let mut words = Words(argv);
    let mut opt = Options::default();
    opt.read(net, &mut words)?;
    if opt.version {
        let version = bu_diag::version_line("ip", env!("CARGO_PKG_VERSION"));
        return writeln!(w, "{version}");
    }
    opt.batched = opt.batch.is_some();
    // ip netns names namespaces, which must not happen among other mounts.
    if let Some(name) = &opt.network {
        let names = |object: &[u8]| object.len() > 2 && b"netns".starts_with(object);
        if (opt.batched || !words.peek().is_some_and(names)) && netns::has_files(name) {
            netns::dress(name)?;
            opt.dressed = true
        }
    }
    match opt.batch.take() {
        Some(file) => batch(net, &opt, &file, w),
        None => command(net, opt, words, w, None),
    }
}
fn usage() -> io::Error {
    refuse(format!("{HELP}\n"), 255)
}

fn command<'a>(
    net: &'a mut Net,
    opt: Options,
    mut words: Words,
    w: &'a mut dyn Write,
    lines: Option<&'a mut Batch>,
) -> Result<()> {
    let object = words.next().ok_or_else(usage)?;
    let is = |full: &str| !object.is_empty() && full.as_bytes().starts_with(object);
    // Labels are what routes hold, and what a device takes in or does not.
    let names = [
        "address",
        "link",
        "route",
        "rule",
        "neighbour",
        "neighbor",
        "netns",
        "netconf",
        "nexthop",
        "maddress",
        "monitor",
        "vrf",
        "help",
    ];
    let named = names.into_iter().find(|n| is(n));
    let labels = [
        "link", "route", "netns", "netconf", "monitor", "vrf", "help",
    ];
    if opt.family == MPLS && !named.is_some_and(|n| labels.contains(&n)) {
        return Err(say(&[b"ip: ", object, b" has no family mpls"], 1));
    }
    let mut ip = Ip::new(net, opt, w, lines);
    if is("help") {
        Err(usage())
    // An object goes by the first of these names that starts with its letters.
    } else if is("address") {
        ip.address(words)
    } else if is("link") {
        ip.link(words)
    } else if is("route") {
        ip.route(words)
    } else if is("rule") {
        ip.rule(words)
    } else if is("neighbor") || is("neighbour") {
        ip.neighbour(words)
    } else if is("netns") {
        ip.namespaces(words)
    } else if is("netconf") {
        ip.netconf(words)
    } else if is("nexthop") {
        ip.nexthop(words)
    } else if is("maddress") {
        ip.maddress(words)
    } else if is("monitor") {
        ip.monitor(words)
    } else if is("mroute") {
        ip.mroute(words)
    } else if is("mrule") {
        ip.multicast_rule(words)
    } else if object.len() > 1 && (is("tunnel") || is("tunl")) {
        ip.tunnel(words)
    } else if object.len() > 1 && (is("tuntap") || is("tap")) {
        ip.tuntap(words)
    } else if object.len() > 1 && (is("tcp_metrics") || is("tcpmetrics")) {
        ip.tcp_metrics(words)
    } else if object.len() > 1 && is("token") {
        ip.tokens(words)
    } else if object.len() > 1 && (is("ntable") || is("ntbl")) {
        ip.tables(words)
    } else if object.len() > 1 && is("stats") {
        // "s" is short for the original's sr.
        ip.stats(words)
    } else if object.len() > 1 && is("l2tp") {
        ip.l2tp(words)
    } else if object.len() > 1 && is("macsec") {
        ip.macsec(words)
    } else if object.len() > 1 && is("mptcp") {
        ip.mptcp(words)
    } else if is("fou") || is("gue") {
        ip.fou(words)
    } else if is("vrf") {
        ip.vrfs(words)
    } else if is("xfrm") {
        ip.xfrm(words)
    } else if object.len() > 4 && is("addrlabel") {
        ip.labels(words)
    } else {
        Err(say(
            &[b"Object \"", object, b"\" is unknown, try \"ip help\"."],
            1,
        ))
    }
}

/// Run the commands in a file. A malformed one ends the run. One that fails
/// does too, unless -force is given.
fn batch(net: &mut Net, opt: &Options, file: &[u8], w: &mut dyn Write) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let data = if file == b"-" {
        let mut data = vec![];
        io::stdin().lock().read_to_end(&mut data)?;
        data
    } else {
        std::fs::read(std::ffi::OsStr::from_bytes(file)).map_err(|e| {
            let why = bu_netcfg::kernel::strerror(e.raw_os_error().unwrap_or(0));
            say(
                &[
                    b"Cannot open file \"",
                    file,
                    b"\" for reading: ",
                    why.as_bytes(),
                ],
                1,
            )
        })?
    };
    let mut failed = false;
    let mut lines = Batch::new(data);
    while let Some((number, line)) = lines.command()? {
        let argv: Vec<&[u8]> = line.iter().map(Vec::as_slice).collect();
        // The options before the batch hold for each of its lines, which
        // have none of their own.
        let Err(e) = command(net, opt.clone(), Words(&argv), w, Some(&mut lines)) else {
            continue;
        };
        w.flush()?;
        match e.get_ref().and_then(|x| x.downcast_ref::<Refusal>()) {
            Some(r) if r.status == 255 || malformed(r) => return Err(e),
            Some(r) => io::stderr().lock().write_all(&r.text)?,
            None => bu_sys::eprintln!("ip: {}", bu_diag::file_error(&e)),
        }
        let mut err = io::stderr().lock();
        err.write_all(&[b"Command failed ", file].concat())?;
        writeln!(err, ":{number}")?;
        failed = true;
        if !opt.force {
            break;
        }
    }
    if failed {
        return Err(refuse("", 1));
    }
    Ok(())
}

/// Whether a command had an address that is none.
fn malformed(r: &Refusal) -> bool {
    r.text.windows(EXPECTED.len()).any(|w| w == EXPECTED)
}

/// A batch file: words split at blanks, quotes around a word with blanks, `#`
/// before a comment, and a backslash before a line that continues.
struct Batch {
    data: Vec<u8>,
    at: usize,
    number: usize,
}
impl Batch {
    fn new(data: Vec<u8>) -> Self {
        Self {
            data,
            at: 0,
            number: 0,
        }
    }
    /// What follows the command in progress, which then is the last one.
    fn rest(&mut self) -> Vec<u8> {
        let rest = self.data.split_off(self.at.min(self.data.len()));
        self.at = self.data.len();
        rest
    }
    /// The next command, with the number of its last line.
    fn command(&mut self) -> Result<Option<(usize, Vec<Vec<u8>>)>> {
        let mut words: Vec<Vec<u8>> = vec![];
        while self.at < self.data.len() {
            let rest = &self.data[self.at..];
            let line = rest.split(|&b| b == b'\n').next().unwrap_or_default();
            self.at += line.len() + 1;
            self.number += 1;
            let (line, more) = match line.strip_suffix(b"\\") {
                Some(l) => (l, true),
                None => (line, false),
            };
            let mut word: Option<Vec<u8>> = None;
            let mut quote = None;
            for &b in line {
                match (quote, b) {
                    (Some(q), _) if q == b => quote = None,
                    (None, b'"' | b'\'') => {
                        quote = Some(b);
                        word.get_or_insert_default();
                    }
                    (None, b'#') => break,
                    (None, _) if b.is_ascii_whitespace() => words.extend(word.take()),
                    _ => word.get_or_insert_default().push(b),
                }
            }
            if quote.is_some() {
                return Err(say(&[b"Unterminated quoted string"], 1));
            }
            words.extend(word);
            if !more && !words.is_empty() {
                break;
            }
        }
        Ok((!words.is_empty()).then_some((self.number, words)))
    }
}

impl Ip<'_> {
    fn ask(&mut self, request: Request) -> Result<Vec<Message>> {
        self.net.ask(Netlink::Route, request)?.check()
    }
    /// Ask for a change, and print what the kernel recorded with -echo.
    fn change(
        &mut self,
        mut request: Request,
        show: fn(&mut Self, &Message) -> Result<()>,
    ) -> Result<()> {
        if self.opt.echo {
            request.echo();
        }
        let messages = self.ask(request)?;
        if self.opt.echo {
            for m in &messages {
                show(self, m)?
            }
            self.out.close(self.w)?
        }
        Ok(())
    }
    /// An address's colour, by its family.
    fn paint(address: &[u8]) -> Option<Paint> {
        match address.len() {
            4 => Some(Paint::Inet),
            16 => Some(Paint::Inet6),
            _ => None,
        }
    }
    /// An address in text, or its host name with -resolve.
    fn address_text(&self, bytes: &[u8]) -> Vec<u8> {
        if self.opt.resolve {
            let load = || {
                let load = Hosts::load(self.net, bu_dns::names::asker(NAME_WAIT));
                load.unwrap_or_else(|_| Hosts::numeric())
            };
            let hosts = self.hosts.get_or_init(load);
            // No host has the address of any host.
            let ip = address(bytes).map(|ip| ip.to_canonical());
            let ip = ip.filter(|ip| !ip.is_unspecified());
            if let Some(name) = ip.and_then(|ip| hosts.host(ip)) {
                return name;
            }
        }
        Self::number_text(bytes)
    }
    fn number_text(bytes: &[u8]) -> Vec<u8> {
        match address(bytes) {
            Some(ip) => bu_inet::presentation(ip).to_string().into(),
            None => link::hexadecimal(bytes),
        }
    }
    fn name(&mut self, set: Set, n: u32) -> Result<Vec<u8>> {
        self.names.text(self.net, set, n)
    }
    /// A protocol, table, scope, group, or realm by name or number.
    fn numbered(&mut self, set: Set, word: &[u8], why: &str) -> Result<u32> {
        self.names.number(self.net, set, word, why)
    }
    /// The same for a field of one byte. A greater number is refused: cut
    /// short, it would stand for another one.
    fn byte(&mut self, set: Set, word: &[u8], why: &str) -> Result<u8> {
        u8::try_from(self.numbered(set, word, why)?).map_err(|_| wrong(word, why))
    }
    /// Delete what `list` finds until it finds nothing, as each flush does.
    fn flush(
        &mut self,
        what: &str,
        list: impl FnMut(&mut Self, bool) -> Result<Vec<Request>>,
    ) -> Result<()> {
        self.flush_over(Netlink::Route, what, list)
    }
    fn flush_over(
        &mut self,
        protocol: Netlink,
        what: &str,
        mut list: impl FnMut(&mut Self, bool) -> Result<Vec<Request>>,
    ) -> Result<()> {
        let most = self.opt.loops.unwrap_or(10);
        let mut round = 0;
        loop {
            let requests = list(self, round == 0)?;
            if requests.is_empty() {
                if self.opt.stats > 0 {
                    if round == 0 {
                        writeln!(self.w, "Nothing to flush.")?
                    } else {
                        let s = if round == 1 { "" } else { "s" };
                        writeln!(self.w, "*** Flush is complete after {round} round{s} ***")?
                    }
                }
                return Ok(());
            }
            if most != 0 && round == most {
                return Err(refuse(
                    format!("*** Flush not completed bailing out after {most} rounds\n"),
                    1,
                ));
            }
            round += 1;
            if self.opt.stats > 0 {
                writeln!(
                    self.w,
                    "\n*** Round {round}, deleting {} {what} ***",
                    requests.len()
                )?;
                self.w.flush()?
            }
            for r in requests {
                let answer = self.net.ask(protocol, r)?;
                // Deleting a primary address or a link's route deletes the
                // ones that depend on it: they are gone before their turn.
                if answer
                    .error
                    .as_ref()
                    .is_none_or(|e| matches!(e.errno, 2 | 3 | 99))
                {
                    continue;
                }
                answer.check()?;
            }
        }
    }
    /// Every message of one kind that a dump returns.
    fn dump(&mut self, kind: u16, header: &[u8]) -> Result<Vec<Message>> {
        self.ask(Request::new(kind, DUMP, header))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_files_split_into_commands() {
        let text =
            b"# only a comment\nlink show \"a b\" # rest\n\naddr \\\n  add ''\nrule\nlink\nrest\n";
        let mut lines = Batch::new(text.to_vec());
        let mut got: Vec<(usize, Vec<String>)> = vec![];
        while let Some((n, l)) = lines.command().unwrap() {
            let link = n == 7;
            let words = l.into_iter().map(|w| String::from_utf8(w).unwrap());
            got.push((n, words.collect()));
            if link {
                assert_eq!(lines.rest(), b"rest\n");
            }
        }
        let want = [
            (2, vec!["link", "show", "a b"]),
            (5, vec!["addr", "add", ""]),
            (6, vec!["rule"]),
            (7, vec!["link"]),
        ];
        assert_eq!(
            got,
            want.map(|(n, l)| (n, l.into_iter().map(String::from).collect()))
        );
        assert!(Batch::new(b"link show \"d0\n".to_vec()).command().is_err());
    }
}
