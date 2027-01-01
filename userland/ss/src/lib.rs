//! Sockets, as ss(8) lists them: from sock_diag(7), and from the
//! proc_pid_net(5) tables where a kernel leaves something out there, as Breenix does.
#![forbid(unsafe_code)]
mod detail;
mod filter;
mod sock;
mod table;

use bu_netcfg::kernel::Netlink;
use bu_netcfg::Names;
use bu_netcfg::{entry, fields, lines, optional, printable, refuse, Args, Net, Result};
use bu_opt::{getopt_native, Arg, Spec};
use filter::{Filter, Parser, ALL, BOUND, CLOSED, ESTABLISHED, LISTENING, OPEN, STATES};
use sock::{End, Kind, Socket, Wanted, INET, PACKET, TOLD, UNIX, VSOCK};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::net::IpAddr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::time::Duration;
use table::{Column, Printer, Rows, COLUMNS};

/// How long a name server has for a name.
const NAME_WAIT: Duration = Duration::from_secs(2);

const HELP: &str = "Usage: ss [OPTION]... [state STATE]... [exclude STATE]... [EXPRESSION]
Show sockets: the connected ones unless an option or a filter says otherwise.

  -a, --all             show sockets in every state
  -l, --listening       show listening and unconnected sockets
  -B, --bound-inactive  show TCP sockets that are bound, and no more
  -t, -u, -w            show TCP, UDP, or raw sockets (--tcp, --udp, --raw)
  -M, -S, -d            show MPTCP, SCTP, or DCCP sockets (--mptcp, --sctp,
                        --dccp)
  -x, -0                show Unix or packet sockets (--unix, --packet)
      --vsock           show the sockets between virtual machines and hosts
  -4, -6                show one IP version (--ipv4, --ipv6)
  -f, --family=FAMILY   show inet, inet6, unix, link, netlink, or vsock sockets
  -A, --query=KIND,...  show these kinds, less those after a `!': all,
                        inet, tcp, mptcp, sctp, dccp, udp, raw, unix,
                        unix_stream, unix_dgram, unix_seqpacket, packet,
                        packet_raw, packet_dgram, netlink, vsock,
                        vsock_stream, and vsock_dgram (also --socket)
  -F, --filter=FILE     read an expression from FILE
  -n, --numeric         show numbers in place of service names
  -r, --resolve         show host names in place of addresses
  -o, --options         show timers
  -e, --extended        show the user, inode, and cookie of each socket
  -m, --memory          show the memory each socket uses
  -i, --info            show the state of TCP connections
  -p, --processes       show the processes that hold each socket
  -T, --threads         with -p, show their threads too
  -b, --bpf             show the packet filter of each packet socket
      --tos             show the type of service
      --cgroup          show the control group
      --inet-sockopt    show the options set on each socket
  -s, --summary         count the sockets
  -E, --events          show TCP and UDP sockets as they close
  -K, --kill            close the sockets, and show those that did
  -D, --diag=FILE       write what the kernel says about TCP sockets to FILE,
                        and show nothing
  -N, --net=NAME        show the sockets of a named network namespace
  -Z, --context         show security contexts, which need SELinux
  -z, --contexts        show those of the sockets too
  -H, --no-header       leave the headings out
  -Q, --no-queues       leave the queues out
  -O, --oneline         keep the details of a socket on its line
  -h, --help            show this help
  -V, --version         show the version

STATE is a TCP state such as established or listening, or one of all,
connected, synchronized, bucket, and big. EXPRESSION joins tests with and, or,
not, and parentheses: src HOST:PORT, dst HOST:PORT, sport = :PORT, dport = :PORT,
dev DEVICE, fwmark MARK, cgroup PATH, and autobound. ss(8) describes them.";

pub fn main(args: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    entry("ss", env!("CARGO_PKG_VERSION"), HELP, args, run)
}

const OPTIONS: [Spec; 41] = [
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::new("numeric", Some('n'), Arg::Flag),
    Spec::new("resolve", Some('r'), Arg::Flag),
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("listening", Some('l'), Arg::Flag),
    Spec::new("options", Some('o'), Arg::Flag),
    Spec::new("extended", Some('e'), Arg::Flag),
    Spec::new("memory", Some('m'), Arg::Flag),
    Spec::new("processes", Some('p'), Arg::Flag),
    Spec::new("info", Some('i'), Arg::Flag),
    Spec::new("summary", Some('s'), Arg::Flag),
    Spec::new("tos", None, Arg::Flag),
    Spec::new("cgroup", None, Arg::Flag),
    Spec::new("inet-sockopt", None, Arg::Flag),
    Spec::new("ipv4", Some('4'), Arg::Flag),
    Spec::new("ipv6", Some('6'), Arg::Flag),
    Spec::new("packet", Some('0'), Arg::Flag),
    Spec::new("tcp", Some('t'), Arg::Flag),
    Spec::new("udp", Some('u'), Arg::Flag),
    Spec::new("raw", Some('w'), Arg::Flag),
    Spec::new("unix", Some('x'), Arg::Flag),
    Spec::new("family", Some('f'), Arg::Required),
    Spec::new("query", Some('A'), Arg::Required),
    Spec::new("socket", None, Arg::Required),
    Spec::new("filter", Some('F'), Arg::Required),
    Spec::new("no-header", Some('H'), Arg::Flag),
    Spec::new("oneline", Some('O'), Arg::Flag),
    Spec::new("bound-inactive", Some('B'), Arg::Flag),
    Spec::new("mptcp", Some('M'), Arg::Flag),
    Spec::new("sctp", Some('S'), Arg::Flag),
    Spec::new("dccp", Some('d'), Arg::Flag),
    Spec::new("vsock", None, Arg::Flag),
    Spec::new("threads", Some('T'), Arg::Flag),
    Spec::new("bpf", Some('b'), Arg::Flag),
    Spec::new("events", Some('E'), Arg::Flag),
    Spec::new("kill", Some('K'), Arg::Flag),
    Spec::new("diag", Some('D'), Arg::Required),
    Spec::new("net", Some('N'), Arg::Required),
    Spec::new("context", Some('Z'), Arg::Flag),
    Spec::new("contexts", Some('z'), Arg::Flag),
];
const NO_QUEUES: Spec = Spec::new("no-queues", Some('Q'), Arg::Flag);

/// The kinds that a word of -A names.
fn query(word: &[u8]) -> Option<u16> {
    Some(match word {
        b"all" => Kind::Netlink as u16 | PACKET | UNIX | INET | VSOCK,
        b"inet" => INET,
        b"tcp" => Kind::Tcp as u16,
        b"udp" => Kind::Udp as u16,
        b"raw" => Kind::Raw as u16,
        b"mptcp" => Kind::Mptcp as u16,
        b"sctp" => Kind::Sctp as u16,
        b"dccp" => Kind::Dccp as u16,
        b"vsock" => VSOCK,
        b"vsock_stream" => Kind::VsockStream as u16,
        b"vsock_dgram" => Kind::VsockDatagram as u16,
        b"unix" => UNIX,
        b"unix_stream" => Kind::UnixStream as u16,
        b"unix_dgram" => Kind::UnixDatagram as u16,
        b"unix_seqpacket" => Kind::UnixPacket as u16,
        b"packet" => PACKET,
        b"packet_raw" => Kind::PacketRaw as u16,
        b"packet_dgram" => Kind::PacketDatagram as u16,
        b"netlink" => Kind::Netlink as u16,
        _ => return None,
    })
}

/// The options that choose sockets, as they add up.
#[derive(Default)]
struct Choice {
    kinds: u16,
    states: u16,
    version: Option<u8>,
    inet: bool,
}
impl Choice {
    fn add(&mut self, kinds: u16, states: u16) {
        self.kinds |= kinds;
        self.states |= states
    }
    fn family(&mut self, word: &[u8]) -> Result<()> {
        match word {
            b"inet" | b"inet6" => {
                self.version = Some(if word == b"inet" { 4 } else { 6 });
                self.states |= OPEN;
                self.inet = true
            }
            b"unix" => self.add(UNIX, OPEN),
            b"link" => self.add(PACKET, CLOSED),
            b"netlink" => self.add(Kind::Netlink as u16, CLOSED),
            b"vsock" => self.add(VSOCK, OPEN),
            _ => return Err(misuse(&[b"\"", word, b"\" is invalid family"])),
        }
        Ok(())
    }
    fn query(&mut self, list: &[u8]) -> Result<()> {
        self.states |= OPEN;
        for word in list.split(|&b| b == b',') {
            let (name, off) = match word.strip_prefix(b"!") {
                Some(w) => (w, true),
                None => (word, false),
            };
            let bits = match query(name) {
                Some(bits) => bits,
                // Kinds that no table here holds are never listed.
                None if off && UNSUPPORTED.contains(&name) => 0,
                None => return Err(misuse(&[b"\"", name, b"\" is illegal socket table id"])),
            };
            if off {
                self.kinds &= !bits
            } else {
                self.kinds |= bits
            }
        }
        Ok(())
    }
}
const UNSUPPORTED: [&[u8]; 2] = [b"tipc", b"xdp"];

fn misuse(text: &[&[u8]]) -> std::io::Error {
    refuse(
        [b"ss: ", &text.concat()[..], b"\n", HELP.as_bytes(), b"\n"].concat(),
        255,
    )
}

/// macOS has neither sock_diag(7) nor the tables of proc(5).
fn readable(net: &Net) -> Result<()> {
    if cfg!(target_os = "macos") && !net.fixture() {
        return Err(std::io::Error::other("not supported on macOS"));
    }
    Ok(())
}

fn run(net: &mut Net, argv: Args, w: &mut dyn Write) -> Result<()> {
    let args: Vec<OsString> = argv
        .iter()
        .map(|a| OsString::from_vec(a.to_vec()))
        .collect();
    let table: Vec<Spec> = OPTIONS.into_iter().chain([NO_QUEUES]).collect();
    let parsed = getopt_native(&table, &args).map_err(|e| misuse(&[e.as_bytes()]))?;
    let mut chosen = Choice::default();
    let mut text = vec![];
    let mut file = false;
    let mut dump = None;
    for o in &parsed.options {
        let value = o.value.map(OsStr::as_bytes).unwrap_or_default();
        match o.name {
            "help" => return Ok(writeln!(w, "{HELP}")?),
            "version" => {
                return Ok(writeln!(
                    w,
                    "{}",
                    bu_diag::version_line("ss", env!("CARGO_PKG_VERSION"))
                )?)
            }
            "tcp" => chosen.add(Kind::Tcp as u16, OPEN),
            "udp" => chosen.add(Kind::Udp as u16, ESTABLISHED),
            "raw" => chosen.add(Kind::Raw as u16, ESTABLISHED),
            "mptcp" => chosen.add(Kind::Mptcp as u16, OPEN),
            "sctp" => chosen.add(Kind::Sctp as u16, OPEN),
            "dccp" => chosen.add(Kind::Dccp as u16, OPEN),
            "vsock" => chosen.family(b"vsock")?,
            "diag" => dump = Some(value),
            "net" => bu_netcfg::netns::enter(net, value, 1)?,
            "context" | "contexts" => {
                let why: &[u8] = if net.root.join("sys/fs/selinux/enforce").exists() {
                    b"ss: showing SELinux contexts is not supported\n"
                } else {
                    b"ss: SELinux is not enabled.\n"
                };
                return Err(refuse(why, 1));
            }
            "unix" => chosen.family(b"unix")?,
            "packet" => chosen.family(b"link")?,
            "ipv4" => chosen.family(b"inet")?,
            "ipv6" => chosen.family(b"inet6")?,
            "family" if value == b"help" => return Ok(writeln!(w, "{HELP}")?),
            "family" => chosen.family(value)?,
            "query" | "socket" => chosen.query(value)?,
            "filter" if file => return Err(refuse("More than one filter file\n", 255)),
            "filter" => {
                file = true;
                let data = match value {
                    b"-" => {
                        let mut data = Vec::new();
                        std::io::stdin().read_to_end(&mut data).map(|_| data)
                    }
                    path => std::fs::read(OsStr::from_bytes(path)),
                };
                text = data.map_err(|e| {
                    let why = bu_netcfg::kernel::strerror(e.raw_os_error().unwrap_or(0));
                    refuse(format!("fopen filter file: {why}\n"), 255)
                })?
            }
            _ => (),
        }
    }
    let has = |name: &str| parsed.options.iter().any(|o| o.name == name);
    if has("summary") {
        readable(net)?;
        summary(net, w)?;
        if chosen.kinds == 0 && !chosen.inet && parsed.operands.is_empty() {
            return Ok(());
        }
    }
    // The states named before the expression replace every other choice.
    let mut words = parsed.operands.iter().map(|o| o.as_bytes()).peekable();
    let mut states = None;
    while let Some(key) = words.next_if(|w| matches!(*w, b"state" | b"exclude")) {
        let incomplete = || refuse("Command line is not complete. Try option \"help\"\n", 255);
        let bits = filter::states(words.next().ok_or_else(incomplete)?)?;
        states = Some(if key == b"state" {
            states.unwrap_or(0) | bits
        } else {
            filter::all_but(states.unwrap_or(ALL), bits)
        })
    }
    // The kernel lists a raw socket in any state, but -K must not close one that
    // the user's choice of states leaves out, or that nothing asked for.
    let named = chosen.kinds & Kind::Raw as u16 != 0;
    let any = named && states.is_none() && !has("bound-inactive") && !has("listening");
    let states = states.unwrap_or(if has("bound-inactive") {
        BOUND
    } else if has("all") {
        ALL
    } else if has("listening") {
        LISTENING | CLOSED
    } else if chosen.states != 0 {
        chosen.states
    } else {
        OPEN
    });
    if chosen.inet && chosen.kinds & INET == 0 {
        chosen.kinds |= INET
    } else if chosen.kinds == 0 && (has("query") || has("socket")) {
        return Err(refuse(
            "ss: no socket tables to show with such filter.\n",
            0,
        ));
    } else if chosen.kinds == 0 {
        chosen.kinds = query(b"all").unwrap_or(0)
    }
    let kinds = chosen.kinds;
    let expression = words.collect::<Vec<_>>().join(&b' ');
    let needs = Parser::needs_interfaces(&expression) || Parser::needs_interfaces(&text);
    let mut interfaces = if needs {
        readable(net)?;
        sock::interfaces(net)?
    } else {
        vec![]
    };
    let first = Parser::new(net, kinds, chosen.version, &interfaces, &text).parse()?;
    let filter = Filter::And(
        first.into(),
        Parser::new(net, kinds, chosen.version, &interfaces, &expression)
            .parse()?
            .into(),
    );

    // The bits of inet_diag_req_v2's extensions are their numbers less one.
    let extensions = [
        ("memory", 7),
        ("info", 2),
        ("info", 4),
        ("tos", 5),
        ("tos", 6),
    ];
    let more = extensions
        .iter()
        .filter(|x| has(x.0))
        .fold(0, |m, x| m | 1u8 << (x.1 - 1));
    let wanted = Wanted {
        kinds,
        states,
        version: chosen.version,
        more,
        automatic: filter.asks_automatic(),
        whole: has("kill"),
    };
    readable(net)?;
    if let Some(name) = dump {
        return raw(net, &wanted, &filter, name, w);
    }
    let events = has("events");
    if events && kinds & TOLD == 0 {
        return Err(misuse(&[b"only TCP and UDP sockets have events"]));
    }
    if events && (has("kill") || wanted.automatic) {
        return Err(misuse(&[b"-E takes neither -K nor autobound"]));
    }
    // Breenix's sock_diag(7) has no groups that hear of the sockets that close.
    let silent = events && cfg!(target_os = "breenix") && !net.fixture();
    if silent || !net.answers(Netlink::SockDiag) {
        // Without sock_diag(7) nothing below can be done or known.
        let why = [
            (events, "tell of sockets that close"),
            (has("kill"), "close sockets"),
            (wanted.automatic, "say which ports it chose"),
        ];
        if let Some((_, what)) = why.iter().find(|w| w.0) {
            return Err(refuse(format!("ss: this kernel does not {what}\n"), 1));
        }
    }
    let (mut list, mut others) = (vec![], vec![]);
    if !events {
        list = sock::sockets(net, &wanted)?;
        let spared =
            |s: &Socket| has("kill") && s.kind == Kind::Raw && !any && states & (1 << s.state) == 0;
        (list, others) = list
            .into_iter()
            .partition(|s| filter.admits(s) && !spared(s));
    }
    let mut failure = None;
    if has("kill") {
        // The kernel may take a wider raw socket for a narrower one, so the
        // wider ones go first.
        let mut order: Vec<_> = (0..list.len()).collect();
        order.sort_by_key(|&i| sock::settled(&list[i]));
        let mut closed = vec![false; list.len()];
        let mut kept = vec![];
        for i in order {
            let s = &list[i];
            if others.iter().any(|o| sock::mistaken(s, o)) {
                kept.push(s.inode.to_string());
                continue;
            }
            match sock::close(net, s) {
                Ok(done) => closed[i] = done,
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        if !kept.is_empty() && failure.is_none() {
            let text = format!(
                "ss: did not close the raw sockets with these inodes: {}\n\
                 ss: the kernel may close another one like them in their place\n",
                kept.join(" ")
            );
            failure = Some(refuse(text, 1))
        }
        let mut closed = closed.into_iter();
        list.retain(|_| closed.next() == Some(true))
    }
    let bound = |s: &Socket| s.interface != 0 || matches!(s.local, End::Packet(_, n) if n != 0);
    if !needs && list.iter().any(bound) {
        interfaces = match sock::interfaces(net) {
            // What was closed is still shown, with the first failure.
            Err(_) if failure.is_some() => vec![],
            other => other?,
        }
    }

    let mut shown = [true; COLUMNS];
    shown[Column::Kind as usize] = kinds.count_ones() > 1;
    shown[Column::State as usize] = states.count_ones() > 1;
    shown[Column::Received as usize] = !has("no-queues");
    shown[Column::Sent as usize] = !has("no-queues");
    shown[Column::Process as usize] = has("processes");
    let mut show = Show {
        hosts: match has("resolve") {
            true => Names::load(net, bu_dns::names::asker(NAME_WAIT))?,
            false => Names::numeric(),
        },
        owners: if has("processes") {
            owners(net, has("threads"))
        } else {
            HashMap::new()
        },
        services: services(net),
        protocols: optional(net.root.join("etc/protocols")).unwrap_or_default(),
        groups: HashMap::new(),
        interfaces,
        net,
        kinds,
        numeric: has("numeric"),
        timer: has("options") || has("extended") || has("bpf"),
        extended: has("extended"),
        memory: has("memory"),
        info: has("info"),
        bpf: has("bpf"),
        tos: has("tos"),
        cgroup: has("cgroup"),
        options: has("inet-sockopt"),
        oneline: has("oneline"),
    };
    let mut printer = Printer::new(shown, !has("no-header"), room());
    if events {
        return watch(&mut show, &wanted, &filter, &mut printer, w);
    }
    let mut rows = Rows::default();
    for s in &list {
        show.row(s, &mut rows)
    }
    printer.print(&rows, w)?;
    failure.map_or(Ok(()), Err)
}
/// The width that the table fills: the terminal's, or else that of COLUMNS.
fn room() -> Option<usize> {
    let out = std::io::stdout();
    let columns = || std::env::var("COLUMNS").ok()?.parse().ok();
    bu_sys::terminal_columns(std::os::fd::AsFd::as_fd(&out))
        .map(usize::from)
        .or_else(columns)
        .filter(|&n| n > 0)
}
/// Show each socket that closes, until something ends this command.
fn watch(
    show: &mut Show,
    wanted: &Wanted,
    filter: &Filter,
    printer: &mut Printer,
    w: &mut dyn Write,
) -> Result<()> {
    let mut events = show
        .net
        .listen(Netlink::SockDiag, &sock::groups(wanted.kinds))?;
    loop {
        let messages = match events.next() {
            Ok(Some(messages)) => messages,
            Ok(None) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::OutOfMemory => {
                w.flush()?;
                bu_sys::eprintln!("ss: the kernel closed sockets faster than they could be shown");
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut rows = Rows::default();
        let mut named = false;
        for m in messages.iter().filter(|m| m.kind == sock::BY_FAMILY) {
            let Some(s) = sock::closed(&m.body)? else {
                continue;
            };
            let one = wanted.version.is_none_or(|v| match s.local {
                End::Inet(ip, _) => (v == 4) == ip.is_ipv4(),
                _ => false,
            });
            if one && filter.admits(&s) {
                // An interface may be new, or have a new name.
                if s.interface != 0 && !named {
                    show.interfaces = sock::interfaces(show.net)?;
                    named = true
                }
                show.row(&s, &mut rows)
            }
        }
        if !rows.is_empty() {
            printer.print(&rows, w)?;
            w.flush()?
        }
    }
}
/// -D: the messages about TCP sockets, as the kernel sent them.
fn raw(
    net: &mut Net,
    wanted: &Wanted,
    filter: &Filter,
    name: &[u8],
    w: &mut dyn Write,
) -> Result<()> {
    if wanted.kinds & Kind::Tcp as u16 == 0 {
        let why = "ss: tcpdiag dump requested and no tcp in filter.\n";
        return Err(refuse(why, 0));
    }
    if wanted.automatic || !net.answers(Netlink::SockDiag) {
        let why = "ss: this dump of the kernel's messages is not supported\n";
        return Err(refuse(why, 1));
    }
    let data = sock::dump(net, wanted, &|s| filter.admits(s))?;
    if name == b"-" {
        return w.write_all(&data);
    }
    std::fs::write(OsStr::from_bytes(name), data).map_err(|e| {
        let why = bu_diag::file_error(&e);
        refuse([b"ss: ", name, b": ", why.as_bytes(), b"\n"].concat(), 1)
    })
}

/// The services(5) file.
pub(crate) struct Services {
    data: Vec<u8>,
    /// The first name of each port, for each kind of row that was asked for.
    names: HashMap<&'static str, HashMap<u16, Vec<u8>>>,
}
pub(crate) fn services(net: &Net) -> Services {
    Services {
        data: optional(net.root.join("etc/services")).unwrap_or_default(),
        names: HashMap::new(),
    }
}
impl Services {
    /// The rows that end in a word such as "/tcp", or in anything.
    fn rows<'a>(
        data: &'a [u8],
        protocol: &'a str,
    ) -> impl Iterator<Item = (u16, impl Iterator<Item = &'a [u8]>)> {
        lines(data).filter_map(move |line| {
            let mut f = bu_inet::fields(line);
            let name = f.next()?;
            let port = f.next()?.strip_suffix(protocol.as_bytes())?;
            let port = port.split(|&b| b == b'/').next()?;
            Some((bu_netcfg::num(port).ok()?, std::iter::once(name).chain(f)))
        })
    }
    pub(crate) fn port(&self, name: &[u8], protocol: &str) -> Option<u32> {
        let protocol = format!("/{protocol}");
        let mut rows = Self::rows(&self.data, &protocol);
        rows.find_map(|(port, mut names)| names.any(|n| n == name).then_some(port.into()))
    }
    fn name(&mut self, port: u16, protocol: &'static str) -> Option<&[u8]> {
        let names = self.names.entry(protocol).or_insert_with(|| {
            let mut names = HashMap::new();
            for (port, mut list) in Self::rows(&self.data, protocol) {
                let name = || list.next().unwrap_or_default().to_vec();
                names.entry(port).or_insert_with(name);
            }
            names
        });
        names.get(&port).map(|n| &n[..])
    }
}

/// Every process that has a socket open, or every thread of one, by the
/// socket's inode.
fn owners(net: &Net, threads: bool) -> HashMap<u32, Vec<u8>> {
    let proc = bu_proc::Proc::new(&net.root);
    let mut map: HashMap<u32, Vec<u8>> = HashMap::new();
    let mut ids: Vec<u32> = proc
        .entries("")
        .unwrap_or_default()
        .iter()
        .filter_map(|n| n.to_str()?.parse().ok())
        .collect();
    // The newest process comes first, and so does its last file.
    ids.sort_unstable_by(|a, b| b.cmp(a));
    for pid in ids {
        // A process may end, or belong to another user.
        let Ok(files) = proc.fd(pid) else { continue };
        // Threads share their descriptors, unless one took its own.
        let mut each = vec![(String::new(), files)];
        if threads {
            let mut ids: Vec<u32> = proc.tasks(pid).unwrap_or_else(|_| vec![pid]);
            ids.sort_unstable_by(|a, b| b.cmp(a));
            let open = |id: u32| -> Option<_> {
                let at = format!("{pid}/task/{id}/fd");
                let list = proc.entries(&at).ok()?;
                let list = list.iter().filter_map(|n| {
                    let n: u32 = n.to_str()?.parse().ok()?;
                    Some((n, proc.read_link(format!("{at}/{n}")).ok()?))
                });
                Some((format!("tid={id},"), list.collect()))
            };
            each = ids.into_iter().filter_map(open).collect()
        }
        let mut name = None;
        let files = each
            .iter()
            .flat_map(|(thread, files)| files.iter().rev().map(move |(fd, l)| (thread, fd, l)));
        for (thread, fd, link) in files {
            let target = link.as_os_str().as_bytes();
            let inode = target
                .strip_prefix(b"socket:[")
                .and_then(|t| t.strip_suffix(b"]"));
            let Some(inode) = inode.and_then(|n| bu_netcfg::num(n).ok()) else {
                continue;
            };
            let name = name.get_or_insert_with(|| {
                proc.stat(pid)
                    .map(|s| printable(&s.comm))
                    .unwrap_or_default()
            });
            let list = map.entry(inode).or_default();
            if !list.is_empty() {
                list.push(b',')
            }
            list.extend(b"(\"");
            list.extend(&name[..]);
            list.extend(format!("\",pid={pid},{thread}fd={fd})").into_bytes())
        }
    }
    map
}

const ETHERNET: [(u32, &str); 4] = [(3, "*"), (0x800, "ip"), (0x806, "arp"), (0x86dd, "ipv6")];
pub(crate) fn ethernet_number(name: &[u8]) -> Option<u32> {
    ETHERNET
        .iter()
        .find(|p| p.1.as_bytes() == name)
        .map(|p| p.0)
}
/// The netlink(7) protocols, as ss(8) names them.
const NETLINK: [(u32, &str); 9] = [
    (0, "rtnl"),
    (4, "tcpdiag"),
    (5, "nflog"),
    (6, "xfrm"),
    (9, "audit"),
    (10, "fiblookup"),
    (12, "nft"),
    (15, "uevent"),
    (16, "genl"),
];
pub(crate) fn netlink_number(name: &[u8]) -> Option<u32> {
    NETLINK.iter().find(|p| p.1.as_bytes() == name).map(|p| p.0)
}

/// How rows are written.
struct Show<'a> {
    net: &'a mut Net,
    /// Without --resolve, they have no names.
    hosts: Names,
    interfaces: Vec<(u32, Vec<u8>)>,
    owners: HashMap<u32, Vec<u8>>,
    services: Services,
    protocols: Vec<u8>,
    /// The paths of the control groups seen so far.
    groups: HashMap<u64, String>,
    kinds: u16,
    numeric: bool,
    timer: bool,
    extended: bool,
    memory: bool,
    info: bool,
    bpf: bool,
    tos: bool,
    cgroup: bool,
    options: bool,
    oneline: bool,
}
impl Show<'_> {
    /// Add one socket's row.
    fn row(&mut self, s: &Socket, row: &mut Rows) {
        let state = STATES.get(s.state as usize).unwrap_or(&STATES[0]);
        match s.association {
            // It hangs from the socket in the row above.
            Some(state) => {
                row.end();
                row.put(format!("`- {}", detail::association(state.into())))
            }
            None => {
                row.put(s.name());
                row.put(state)
            }
        }
        for n in [s.received, s.sent] {
            let _ = write!(row.text, "{:<6}", n as i32);
            row.end()
        }
        self.end(s, &s.local, row);
        self.end(s, &s.peer, row);
        if let Some(list) = self.owners.get(&s.inode).filter(|_| s.inode != 0) {
            row.text.extend(b" users:(");
            row.text.extend(list);
            row.text.push(b')')
        }
        row.end();
        let more = self.more(s);
        row.put(more)
    }
    fn interface(&self, index: u32) -> Vec<u8> {
        let found = self.interfaces.iter().find(|i| i.0 == index);
        found.map_or_else(|| format!("if{index}").into(), |i| i.1.clone())
    }
    fn host(&self, ip: IpAddr) -> Option<Vec<u8>> {
        let ip = Some(ip.to_canonical()).filter(|ip| !ip.is_unspecified());
        self.hosts.host(ip?)
    }
    fn address(&self, ip: IpAddr) -> String {
        self.host(ip).map_or_else(
            || bu_inet::presentation(ip).to_string(),
            |n| String::from_utf8_lossy(&n).into(),
        )
    }
    /// Two cells: an address, and a port with the mark that sets it apart.
    fn end(&mut self, s: &Socket, end: &End, row: &mut Rows) {
        match end {
            End::Inet(ip, port) => {
                let name = self.host(*ip);
                // The kernel does not say of a socket that has closed, and a raw one
                // cannot be for IPv6 alone.
                let either = s.only6 == Some(0) || s.gone || s.kind == Kind::Raw;
                let _ = match (ip, name) {
                    (_, Some(name)) => row.text.write_all(&name),
                    // This one takes connections over either IP version.
                    _ if ip.is_ipv6() && ip.is_unspecified() && either => row.text.write_all(b"*"),
                    _ if ip.is_ipv6() => write!(row.text, "[{}]", bu_inet::presentation(*ip)),
                    _ => write!(row.text, "{ip}"),
                };
                if s.interface != 0 && std::ptr::eq(end, &s.local) {
                    row.text.push(b'%');
                    row.text.extend(self.interface(s.interface))
                }
                row.end();
                self.port(s.kind, *port, row)
            }
            End::Unix(name, inode) => {
                let name: &[u8] = if name.is_empty() { b"*" } else { name };
                let shown: Vec<u8> = name
                    .iter()
                    .map(|&b| if b == 0 { b'@' } else { b })
                    .collect();
                row.put(printable(&shown));
                let _ = write!(row.text, " {inode}");
                row.end()
            }
            End::Vsock(context, port) => {
                let any = |n: u32| match n {
                    u32::MAX => "*".into(),
                    n => n.to_string(),
                };
                row.put(any(*context));
                row.put(format!(":{}", any(*port)))
            }
            End::Packet(protocol, index) => {
                let known = ETHERNET.iter().find(|p| p.0 == *protocol);
                match known.filter(|p| !self.numeric || p.0 == 3) {
                    Some(p) => row.put(p.1),
                    None => row.put(format!("[{protocol}]")),
                };
                row.text.push(b':');
                if *index == 0 {
                    row.put("*")
                } else {
                    row.put(self.interface(*index))
                }
            }
            End::Netlink(protocol, port) => {
                let known = NETLINK
                    .iter()
                    .find(|p| p.0 == *protocol)
                    .filter(|_| !self.numeric);
                row.put(known.map_or_else(|| protocol.to_string(), |p| p.1.into()));
                let comm = bu_proc::Proc::new(&self.net.root)
                    .stat(*port)
                    .map(|s| printable(&s.comm));
                row.text.push(b':');
                match comm {
                    _ if self.numeric => row.put(port.to_string()),
                    _ if *port == 0 => row.put("kernel"),
                    Ok(name) => row.put([&name[..], format!("/{port}").as_bytes()].concat()),
                    Err(_) => row.put(port.to_string()),
                }
            }
            End::None => {
                row.end();
                row.put("*")
            }
        }
    }
    fn port(&mut self, kind: Kind, port: u16, row: &mut Rows) {
        row.text.push(b':');
        if port == 0 {
            return row.put("*");
        }
        let name = match kind {
            _ if self.numeric => None,
            Kind::Tcp => self.services.name(port, "/tcp"),
            // These have few services of their own: the names of the last
            // transport that is listed before them do, or any at all.
            Kind::Dccp | Kind::Sctp | Kind::Mptcp => {
                let last = [(Kind::Tcp, "/tcp"), (Kind::Udp, "/udp")];
                let last = last.iter().find(|p| self.kinds & p.0 as u16 != 0);
                self.services.name(port, last.map_or("", |p| p.1))
            }
            Kind::Udp => self.services.name(port, "/udp"),
            // A raw socket's port is its protocol.
            _ => {
                let number = port.to_string();
                let known = lines(&self.protocols).find_map(|line| {
                    let mut f = bu_inet::fields(line);
                    let name = f.next()?;
                    (f.next()? == number.as_bytes()).then_some(name)
                });
                return match known {
                    Some(name) => row.put(name),
                    None => row.put(format!("ipproto-{number}")),
                };
            }
        };
        if let Some(name) = name {
            return row.put(name);
        }
        let _ = write!(row.text, "{port}");
        row.end()
    }
    fn group(&mut self, id: u64) -> String {
        let net = &mut *self.net;
        self.groups
            .entry(id)
            .or_insert_with(|| {
                net.cgroup(id)
                    .unwrap_or_else(|| format!("unreachable:{id:x}"))
            })
            .clone()
    }
    fn more(&mut self, s: &Socket) -> Vec<u8> {
        let memory = s
            .memory
            .as_ref()
            .filter(|_| self.memory)
            .map(|m| detail::memory(m));
        let memory = memory.unwrap_or_default();
        if s.kind as u16 & INET == 0 {
            return self.local_more(s, memory).into();
        }
        let mut text = String::new();
        if self.timer {
            text += &detail::timer(s)
        }
        // The table of raw sockets has no more to say, but sock_diag(7) does.
        let told = s.kind != Kind::Raw || s.cookie.is_some();
        if self.extended && told {
            if s.user != 0 {
                text += &format!(" uid:{}", s.user)
            }
            text += &format!(" ino:{}", s.inode);
            if let Some(c) = s.cookie {
                text += &format!(" sk:{c:x}")
            }
            if s.mark != 0 {
                text += &format!(" fwmark:{:#x}", s.mark)
            }
            if let Some(id) = s.cgroup {
                text += &format!(" cgroup:{}", self.group(id))
            }
            if let Some(n) = s.only6 {
                text += &format!(" v6only:{n}")
            }
            text += s.shutdown.map_or("", detail::arrow)
        }
        if self.tos {
            for (name, n) in [
                ("tos", s.tos.map(u32::from)),
                ("tclass", s.class.map(u32::from)),
                ("class_id", s.class_id),
            ] {
                if let Some(n) = n {
                    text += &format!(" {name}:{}", detail::hexadecimal(n))
                }
            }
        }
        if let Some(id) = s.cgroup.filter(|_| self.cgroup) {
            text += &format!(" cgroup:{}", self.group(id))
        }
        let line = if self.oneline { "" } else { "\n\t" };
        if let Some(o) = s.options.as_ref().filter(|_| self.options) {
            text += if self.oneline { " " } else { line };
            text += &detail::options(o)
        }
        let info = s.info.as_ref().filter(|_| self.info);
        // One without that state, as when it is only bound, has an empty line.
        let connects = s.kind != Kind::Udp && told;
        let line_only = connects && (self.info || self.memory);
        if memory.is_empty() && info.is_none() && !line_only {
            return text.into();
        }
        text += line;
        text += &memory;
        if let Some((local, peer)) = &s.ends {
            for (name, list) in [("locals", local), ("peers", peer)] {
                let list = detail::addresses(list);
                let list: Vec<_> = list.iter().map(|ip| self.address(*ip)).collect();
                if !list.is_empty() {
                    text += &format!(" {name}:{}", list.join(","))
                }
            }
        }
        match info {
            Some(i) if s.kind == Kind::Sctp => text += &detail::sctp(i),
            Some(i) if s.kind == Kind::Mptcp => text += &detail::mptcp(i),
            _ => (),
        }
        let mut out = text.into_bytes();
        if let Some(i) = info.filter(|_| ![Kind::Sctp, Kind::Mptcp].contains(&s.kind)) {
            out.extend(detail::tcp(
                i,
                s.control.as_deref(),
                self.timer,
                self.numeric,
            ))
        }
        out
    }
    /// The details of a Unix or packet socket.
    fn local_more(&self, s: &Socket, mut text: String) -> String {
        if s.kind as u16 & PACKET != 0 {
            let line = if self.oneline { " " } else { "\n\t" };
            let memory = std::mem::take(&mut text);
            if self.extended {
                text += &format!(" ino:{}", s.inode);
                if s.user != 0 {
                    text += &format!(" uid:{}", s.user)
                }
                if let Some(c) = s.cookie {
                    text += &format!(" sk:{c:x}")
                }
                text += &s
                    .packet
                    .as_ref()
                    .map_or_else(String::new, |p| detail::packet(p, line))
            }
            let filter = s.packet.as_ref().and_then(|p| p.filter.as_ref());
            if let Some(f) = filter.filter(|_| self.bpf) {
                text += &detail::filter(f, line)
            }
            return text + &memory;
        }
        if !self.extended || matches!(s.kind, Kind::Netlink) || s.kind as u16 & VSOCK != 0 {
            return text;
        }
        text += s.shutdown.map_or("", detail::arrow);
        if let Some((inode, device)) = s.file {
            text += &format!(" ino:{inode} dev:{}/{}", device >> 20, device & 0xfffff)
        }
        if let Some(list) = &s.waiting {
            text += " peers:";
            for inode in list {
                text += &format!(" {inode}")
            }
        }
        text
    }
}

/// The -s table, from the sockstat, sockstat6, and snmp files of
/// proc_pid_net(5).
fn summary(net: &Net, w: &mut dyn Write) -> Result<()> {
    let read = |name: &str| optional(net.root.join("proc/net").join(name)).unwrap_or_default();
    let (v4, v6, snmp) = (read("sockstat"), read("sockstat6"), read("snmp"));
    let stat = |data: &[u8], row: &str, key: &str| -> Option<u32> {
        let line = lines(data).find(|l| l.starts_with(row.as_bytes()))?;
        let mut words = fields(line).skip_while(|w| *w != key.as_bytes());
        words.next()?;
        bu_netcfg::num(words.next()?).ok()
    };
    // Two rows of snmp start with Tcp:, the names and then the numbers.
    let tcp: Vec<Vec<&[u8]>> = lines(&snmp)
        .filter(|l| l.starts_with(b"Tcp:"))
        .map(|l| fields(l).collect())
        .collect();
    let established = match &tcp[..] {
        [names, numbers, ..] => {
            let at = names.iter().position(|n| *n == b"CurrEstab");
            at.and_then(|i| bu_netcfg::num(numbers.get(i)?).ok())
        }
        _ => None,
    };
    // A kernel without those files still has the sockets themselves.
    let count = |kind: Kind, name: &str, state: Option<u8>| -> u32 {
        let list = sock::count(net, kind, name, state);
        list.unwrap_or(0)
    };
    let row = |label: &str, kind: Kind, name: &str| {
        let four =
            stat(&v4, &format!("{label}:"), "inuse").unwrap_or_else(|| count(kind, name, None));
        let six = stat(&v6, &format!("{label}6:"), "inuse")
            .unwrap_or_else(|| count(kind, &format!("{name}6"), None));
        (four, six)
    };
    let raw = row("RAW", Kind::Raw, "raw");
    let udp = row("UDP", Kind::Udp, "udp");
    let tcp = row("TCP", Kind::Tcp, "tcp");
    let inet = (raw.0 + udp.0 + tcp.0, raw.1 + udp.1 + tcp.1);
    let fragments = (
        stat(&v4, "FRAG:", "inuse").unwrap_or(0),
        stat(&v6, "FRAG6:", "inuse").unwrap_or(0),
    );
    let state = |n: u8| count(Kind::Tcp, "tcp", Some(n)) + count(Kind::Tcp, "tcp6", Some(n));
    let established = established.unwrap_or_else(|| state(1));
    let waiting = stat(&v4, "TCP:", "tw").unwrap_or_else(|| state(6));
    let orphans = stat(&v4, "TCP:", "orphan").unwrap_or(0);
    let allocated = stat(&v4, "TCP:", "alloc").unwrap_or(tcp.0 + tcp.1) + waiting;
    let closed = allocated.saturating_sub(tcp.0 + tcp.1);
    let total = stat(&v4, "sockets:", "used").unwrap_or(inet.0 + inet.1);
    writeln!(
        w,
        "Total: {total}\nTCP:   {allocated} (estab {established}, closed {closed}, orphaned {orphans}, timewait {waiting})\n\nTransport Total     IP        IPv6"
    )?;
    for (label, (four, six)) in [
        ("RAW", raw),
        ("UDP", udp),
        ("TCP", tcp),
        ("INET", inet),
        ("FRAG", fragments),
    ] {
        writeln!(w, "{label}\t  {:<10}{four:<10}{six:<9}", four + six)?
    }
    writeln!(w)
}
