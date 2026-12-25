//! ipcalc-ng's calculator for IPv4 and IPv6 networks.
#![forbid(unsafe_code)]
mod list;
mod report;
mod space;

use bu_inet::{parse_ip, Cidr};
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
    time::Duration,
};

const HELP: &str = "Usage: ipcalc [OPTION]... ADDRESS[/PREFIX] [MASK]
  or:  ipcalc [OPTION]... -r PREFIX
  or:  ipcalc [OPTION]... -d FIRST-LAST
Calculate the fields of an IPv4 or IPv6 network. Without options, show all.

What to do:
  -c, --check               Only tell, with the exit status, if the address is valid.
  -r, --random-private=PREFIX
                            Choose a private network of this size.
  -S, --split=PREFIX        List the networks of this size in the network.
  -d, --deaggregate=FIRST-LAST
                            List the networks that these addresses make up.
  -i, --info                Show the network with a label on each line.
      --all-info            Show the reverse DNS name and the class too.

One field each:
  -a, --address             Print the address.
  -b, --broadcast           Print the IPv4 broadcast address.
  -m, --netmask             Print the mask in address notation.
  -n, --network             Print the network address.
  -p, --prefix              Print the number of mask bits.
      --reverse-dns         Print the reverse DNS name of the network.
      --minaddr             Print the lowest address of a host.
      --maxaddr             Print the highest address of a host.
      --addresses           Print how many hosts the network can have.
      --addrspace           Print what the address is reserved for.
  -h, --hostname            Print the host name of the address.
  -o, --lookup-host=NAME    Print the address of a host.

Other options:
  -4, --ipv4                Take only an IPv4 address.
  -6, --ipv6                Take only an IPv6 address.
      --class-prefix        Without a prefix, use the one of the IPv4 class.
      --no-decorate         Print the values without their names.
  -j, --json                Print all fields as a JSON object.
  -s, --silent              Leave out messages about errors.
  -?, --help                Show this summary.
  -v, --version             Print the release.
";

const OPTIONS: &[Spec] = &[
    Spec::new("check", Some('c'), Arg::Flag),
    Spec::new("random-private", Some('r'), Arg::Required),
    Spec::new("split", Some('S'), Arg::Required),
    Spec::new("deaggregate", Some('d'), Arg::Required),
    Spec::new("info", Some('i'), Arg::Flag),
    Spec::new("all-info", None, Arg::Flag),
    Spec::new("address", Some('a'), Arg::Flag),
    Spec::new("broadcast", Some('b'), Arg::Flag),
    Spec::new("netmask", Some('m'), Arg::Flag),
    Spec::new("network", Some('n'), Arg::Flag),
    Spec::new("prefix", Some('p'), Arg::Flag),
    Spec::new("reverse-dns", None, Arg::Flag),
    Spec::new("minaddr", None, Arg::Flag),
    Spec::new("maxaddr", None, Arg::Flag),
    Spec::new("addresses", None, Arg::Flag),
    Spec::new("addrspace", None, Arg::Flag),
    Spec::new("hostname", Some('h'), Arg::Flag),
    Spec::new("lookup-host", Some('o'), Arg::Required),
    Spec::new("ipv4", Some('4'), Arg::Flag),
    Spec::new("ipv6", Some('6'), Arg::Flag),
    Spec::new("class-prefix", None, Arg::Flag),
    Spec::new("no-decorate", None, Arg::Flag),
    Spec::new("json", Some('j'), Arg::Flag),
    Spec::new("silent", Some('s'), Arg::Flag),
    Spec::new("help", Some('?'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("ipcalc");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let silent = parsed.options.iter().any(|o| o.name == "silent");
    let say = |bytes: &[u8]| {
        // There is nowhere to tell about a message that does not get out.
        let _ = io::stderr().write_all(&[bytes, b"\n"].concat());
        ExitCode::FAILURE
    };
    match run(&parsed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Output(e)) => diag.finish(Err(e), 1),
        Err(_) if silent => ExitCode::FAILURE,
        Err(Failure::Usage(text)) => diag.usage(text, 1),
        Err(Failure::Input(text)) => say(&[b"ipcalc: ", &text[..]].concat()),
        Err(Failure::Bare(text)) => say(text.as_bytes()),
    }
}

enum Failure {
    Output(io::Error),
    /// Words that make no sense together.
    Usage(String),
    /// A value that is not one, with the bytes that were typed.
    Input(Vec<u8>),
    /// The same, for a message without the name of the program.
    Bare(String),
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Output(e)
    }
}
type Result<T> = std::result::Result<T, Failure>;

fn input(text: &str, value: &[u8]) -> Failure {
    Failure::Input([text.as_bytes(), value].concat())
}

/// The kinds of addresses that the user wants.
#[derive(Clone, Copy, PartialEq)]
enum Family {
    Any,
    V4,
    V6,
}

/// The options that each print one field, in the order of their lines.
const FIELDS: &[(&str, &str)] = &[
    ("address", "ADDRESS"),
    ("netmask", "NETMASK"),
    ("prefix", "PREFIX"),
    ("broadcast", "BROADCAST"),
    ("network", "NETWORK"),
    ("reverse-dns", "REVERSEDNS"),
    ("minaddr", "MINADDR"),
    ("maxaddr", "MAXADDR"),
    ("addrspace", "ADDRSPACE"),
    ("addresses", "ADDRESSES"),
    ("hostname", "HOSTNAME"),
];

fn run(p: &Parsed) -> Result<()> {
    let has = |name| p.options.iter().any(|o| o.name == name);
    let value = |name| {
        let mut options = p.options.iter().rev();
        let found = options.find(|o| o.name == name)?.value?;
        Some(found.as_bytes())
    };
    let family = match (has("ipv4"), has("ipv6")) {
        (true, true) => {
            let text = "you cannot specify both IPv4 and IPv6";
            return Err(input(text, b""));
        }
        (true, _) => Family::V4,
        (_, true) => Family::V6,
        _ => Family::Any,
    };
    let lookup = value("lookup-host");
    let fields = || FIELDS.iter().filter(|(name, _)| has(name));
    let shows = has("info") || has("all-info") || lookup.is_some() || fields().next().is_some();
    let jobs = ["check", "random-private", "split", "deaggregate"].map(has);
    let random = value("random-private");
    let jobs = jobs.into_iter().filter(|job| *job).count();
    // Only a random network has fields to show.
    if jobs > 1 || jobs == 1 && shows && (random.is_none() || lookup.is_some()) {
        return Err(input("you cannot mix these options", b""));
    }
    let style = if has("json") {
        list::Style::Json
    } else if has("no-decorate") {
        list::Style::Bare
    } else {
        list::Style::Labels
    };
    if let Some(range) = value("deaggregate") {
        if !p.operands.is_empty() {
            return Err(input("superfluous option given", b""));
        }
        let (first, last) = ends(range, family)?;
        return Ok(bu_diag::stdout(|out| {
            list::deaggregate(out, first, last, style)
        })?);
    }
    let net = if let Some(size) = random {
        if let Some(extra) = p.operands.first() {
            let text = String::from_utf8_lossy(extra.as_bytes());
            let text = format!("provided superfluous parameter '{text}'");
            return Err(input(&text, b""));
        }
        private(size, family)?
    } else {
        network(p, family, lookup, has("class-prefix"))?
    };
    if has("check") {
        return Ok(());
    }
    if let Some(size) = value("split") {
        let bits = prefix(size, net.address())?;
        if bits < net.prefix_len() {
            let old = net.prefix_len();
            return Err(Failure::Bare(format!(
                "Cannot subnet to /{bits} with this base network, use a prefix > /{old}"
            )));
        }
        return Ok(bu_diag::stdout(|out| list::split(out, net, bits, style))?);
    }

    let host = has("hostname")
        .then(|| host_name(net.address()))
        .transpose()?;
    let report = report::Report {
        net,
        host,
        all: has("all-info"),
    };
    let nameless = has("reverse-dns") && report.field("reverse-dns").is_none();
    let labels = has("info") || has("all-info") || !shows;
    if nameless && !labels && style != list::Style::Json {
        let text = "no reverse DNS name for a prefix of this length: ";
        return Err(input(text, net.prefix_len().to_string().as_bytes()));
    }
    bu_diag::stdout(|out| {
        if style == list::Style::Json {
            return report.json(out);
        }
        if labels {
            return report.labels(out);
        }
        let last = lookup.map(|_| &("address", "ADDRESS"));
        for (name, key) in fields().chain(last) {
            let Some(value) = report.field(name) else {
                continue;
            };
            let mark = if value.contains(' ') { "\"" } else { "" };
            if style == list::Style::Labels {
                write!(out, "{key}=")?;
            }
            writeln!(out, "{mark}{value}{mark}")?;
        }
        Ok(())
    })?;
    Ok(())
}

/// The network that the operands name, or the host that `lookup` does.
fn network(p: &Parsed, family: Family, lookup: Option<&[u8]>, by_class: bool) -> Result<Cidr> {
    let mut operands = p.operands.iter().map(|word| word.as_bytes());
    // A host by its name takes the place of the address, so one word is the mask. The
    // original does not use the first of two.
    let word = match lookup {
        Some(_) if p.operands.len() == 1 => None,
        _ => operands.next(),
    };
    let mask = operands.next();
    if let Some(extra) = operands.next() {
        let extra = String::from_utf8_lossy(extra);
        return Err(Failure::Usage(format!("unexpected argument: {extra}")));
    }
    let (ip, bits) = if let Some(name) = lookup {
        let ip = resolve(name, family);
        (ip.ok_or_else(|| input("could not resolve ", name))?, mask)
    } else {
        let expected = || Failure::Usage("ip address expected".into());
        let word = word.ok_or_else(expected)?;
        // A mask of its own leaves the slash in the address, which has none.
        let slash = word.iter().position(|b| *b == b'/');
        match slash.filter(|_| mask.is_none()) {
            Some(at) => (address(&word[..at], family)?, Some(&word[at + 1..])),
            None => (address(word, family)?, mask),
        }
    };
    if let (IpAddr::V6(_), Some(mask)) = (ip, mask) {
        let mask = String::from_utf8_lossy(mask);
        return Err(Failure::Usage(format!("unexpected argument: {mask}")));
    }
    let bits = match (bits, ip) {
        (Some(text), _) => prefix(text, ip)?,
        (None, IpAddr::V4(ip)) if by_class => space::class(ip).1,
        (None, IpAddr::V4(_)) => 32,
        (None, IpAddr::V6(_)) => 128,
    };
    Ok(Cidr::new(ip, bits).expect("a length that fits"))
}

fn address(text: &[u8], family: Family) -> Result<IpAddr> {
    let six = match family {
        Family::Any => text.contains(&b':'),
        family => family == Family::V6,
    };
    let kind = if six { 6 } else { 4 };
    parse_ip(text)
        .filter(|ip| ip.is_ipv6() == six)
        .ok_or_else(|| input(&format!("bad IPv{kind} address: "), text))
}

/// The length of a prefix: its number, or that of an IPv4 mask.
fn prefix(text: &[u8], ip: IpAddr) -> Result<u8> {
    let mask = |ip| match parse_ip(text)? {
        IpAddr::V4(mask) => Cidr::from_netmask(ip, mask),
        IpAddr::V6(_) => None,
    };
    let (kind, found) = match ip {
        IpAddr::V4(ip) => (4, mask(ip).map(Cidr::prefix_len)),
        IpAddr::V6(_) => (6, None),
    };
    found
        .or_else(|| Some(Cidr::new(ip, number(text)?)?.prefix_len()))
        .ok_or_else(|| input(&format!("bad IPv{kind} prefix: "), text))
}
/// A number as in C, in which 020 is 16.
fn number(text: &[u8]) -> Option<u8> {
    let text = std::str::from_utf8(text).ok()?.trim_ascii_start();
    let (negative, digits) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let lower = digits.to_ascii_lowercase();
    let (digits, base) = match (lower.strip_prefix("0x"), lower.strip_prefix("0b")) {
        (Some(rest), _) => (rest, 16),
        (_, Some(rest)) => (rest, 2),
        _ if lower.starts_with('0') => (&lower[..], 8),
        _ => (&lower[..], 10),
    };
    // from_str_radix takes a sign of its own.
    if !digits.starts_with(|c: char| c.is_ascii_hexdigit()) {
        return None;
    }
    let number = u8::from_str_radix(digits, base).ok()?;
    (!negative || number == 0).then_some(number)
}

/// The two addresses of a range.
fn ends(range: &[u8], family: Family) -> Result<(IpAddr, IpAddr)> {
    let words: Vec<_> = range
        .split(|b| *b == b'-')
        .map(<[u8]>::trim_ascii)
        .collect();
    let (first, last) = match words[..] {
        [first, last] if !first.is_empty() && !last.is_empty() => (first, last),
        _ => return Err(input("bad deaggregation string: ", range)),
    };
    // One address of IPv6 makes both of them such ones.
    let family = match family {
        Family::Any if range.contains(&b':') => Family::V6,
        family => family,
    };
    let (first, last) = (address(first, family)?, address(last, family)?);
    if last < first {
        return Err(input("bad range", b""));
    }
    Ok((first, last))
}

/// A random network for private use: from the three blocks of RFC 1918, as
/// far as they can hold it, or with the random prefix of RFC 4193. More than
/// 32 bits are of IPv6.
fn private(size: &[u8], family: Family) -> Result<Cidr> {
    let mut random = [0; 16];
    let mut chosen = [0; 1];
    for bytes in [&mut random[..], &mut chosen] {
        bu_sys::random_bytes(bytes)?;
    }
    let long = family == Family::Any && number(size).is_some_and(|bits| (33..=128).contains(&bits));
    if long || family == Family::V6 {
        random[0] = 0xfd;
        let ip = IpAddr::from(random);
        let bits = prefix(size, ip)?;
        if bits < 7 {
            return Err(input("no private IPv6 network is as large as /", size));
        }
        let net = Cidr::new(ip, bits).expect("a length that fits");
        return Ok(Cidr::new(net.network(), net.prefix_len()).expect("the same length"));
    }
    let bits = prefix(size, Ipv4Addr::UNSPECIFIED.into())?;
    if bits < 8 {
        return Err(input("no private IPv4 network is as large as /", size));
    }
    let blocks = [(8, 10, 0), (12, 172, 16), (16, 192, 168)];
    let holding = 1 + blocks[1..].iter().filter(|(own, ..)| *own <= bits).count();
    let (own, first, second) = blocks[usize::from(chosen[0]) % holding];
    let block = Ipv4Addr::new(first, second, 0, 0).to_bits();
    let rest = u32::from_be_bytes([random[0], random[1], random[2], random[3]]) >> own;
    let ip = Ipv4Addr::from_bits(block | rest);
    let net = Cidr::new(ip.into(), bits).expect("a length that fits");
    Ok(Cidr::new(net.network(), bits).expect("the same length"))
}

/// The first address of a host that is of the right kind.
fn resolve(name: &[u8], family: Family) -> Option<IpAddr> {
    #[cfg(target_os = "breenix")]
    let found = bu_inet::endpoints(name, 0).ok()?.into_iter();
    // The system puts the address first that a connection would use.
    #[cfg(not(target_os = "breenix"))]
    let found = std::net::ToSocketAddrs::to_socket_addrs(&(std::str::from_utf8(name).ok()?, 0));
    #[cfg(not(target_os = "breenix"))]
    let mut found = found.ok()?;
    #[cfg(target_os = "breenix")]
    let mut found = found;
    found
        .find(|found| match family {
            Family::Any => true,
            Family::V4 => found.is_ipv4(),
            Family::V6 => found.is_ipv6(),
        })
        .map(|found| found.ip())
}

/// The name of an address, or the address if it has none. The output is for a
/// shell to read, so what is not a host name does not count as one.
fn host_name(ip: IpAddr) -> Result<String> {
    let text = bu_inet::presentation(ip);
    let name = bu_dns::find_name(ip, Duration::from_secs(5)).map_err(|_| {
        let text = format!("cannot find hostname for {text}: Host name lookup failure");
        input(&text, b"")
    })?;
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"-_.".contains(b);
    let name = name.filter(|name| name.iter().all(plain));
    Ok(name.map_or(text, |name| String::from_utf8_lossy(&name).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_option() {
        assert_eq!(bu_opt::unlisted(OPTIONS, HELP), [""; 0]);
    }

    #[test]
    fn a_random_network_is_private_and_has_no_host_bits() {
        for bits in 8..=32 {
            let Ok(net) = private(bits.to_string().as_bytes(), Family::Any) else {
                panic!("{bits}");
            };
            assert_eq!(net.address(), net.network());
            assert_eq!(space::space(net), "Private Use", "{net:?}");
        }
        for bits in [33, 48, 127, 128] {
            let Ok(net) = private(bits.to_string().as_bytes(), Family::Any) else {
                panic!("{bits}");
            };
            assert_eq!(net.address(), net.network());
            assert_eq!(space::space(net), "Unique Local Unicast", "{net:?}");
        }
        assert!((0..8).all(|bits| private(bits.to_string().as_bytes(), Family::Any).is_err()));
        assert!((0..7).all(|bits| private(bits.to_string().as_bytes(), Family::V6).is_err()));
        assert!(private(b"7", Family::V6).is_ok());
    }
}
