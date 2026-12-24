#![forbid(unsafe_code)]
use bu_netcfg::kernel::strerror;
use bu_netcfg::*;
use std::{
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};
const HELP: &str = "Usage: ifconfig [-a] [-s] [-v] [IFACE]
       ifconfig IFACE [inet|inet6] [ADDRESS[/LENGTH]] [WORD]...
List the interfaces that are up, or the one named. Include the ones that are
down with -a, and give each a line with -s. The words change an interface, in
their order:
  up, down                        start or stop it
  ADDRESS[/LENGTH]                give it an IPv4 address, and start it
  netmask MASK                    set the mask of the address
  [-]broadcast [ADDRESS]          set the broadcast address, or the flag
  [-]pointopoint [ADDRESS]        set the address at the other end, or the flag
  dstaddr ADDRESS                 set the address at the other end
  add ADDRESS, del ADDRESS        add or delete an IPv6 address, or an alias
  hw ether ADDRESS                set the hardware address
  mtu N, txqueuelen N             set the packet size, or the queue length
  [-]arp, [-]promisc, [-]allmulti, [-]multicast, [-]dynamic, [-]trailers
                                  set or clear a flag
  name NAME                       rename it; the words after it change NAME
  --help                          show this text
  --version                       show the version";
/// What follows a word that cannot be used.
const SEE: &[u8] = b"ifconfig: `--help' gives usage information.\n";

const UP: u16 = 0x1;
const BROADCAST: u16 = 0x2;
const POINTOPOINT: u16 = 0x10;
const NOTRAILERS: u16 = 0x20;
const NOARP: u16 = 0x80;
const PROMISC: u16 = 0x100;
const ALLMULTI: u16 = 0x200;
const MULTICAST: u16 = 0x1000;
const DYNAMIC: u16 = 0x8000;

pub fn main(args: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    entry("ifconfig", env!("CARGO_PKG_VERSION"), HELP, args, run)
}
fn run(n: &mut Net, mut a: Args, w: &mut dyn Write) -> Result<()> {
    let (mut all, mut short) = (false, false);
    while let Some((&word, rest)) = a.split_first().filter(|(w, _)| w.starts_with(b"-")) {
        match word {
            b"-a" => all = true,
            b"-s" => short = true,
            // It has no more to say.
            b"-v" => (),
            b"-h" | b"-?" => return writeln!(w, "{HELP}"),
            b"-V" => {
                let line = bu_diag::version_line("ifconfig", env!("CARGO_PKG_VERSION"));
                return writeln!(w, "{line}");
            }
            _ => {
                return Err(refuse(
                    [b"ifconfig: option `", word, b"' not recognised.\n", SEE].concat(),
                    1,
                ))
            }
        }
        a = rest;
    }
    let dev = a.first().copied();
    if a.len() > 1 {
        // Every word is read first, so that a wrong one changes nothing.
        let dev = a[0];
        return apply(n, dev, words(n, &a[1..])?);
    }
    if let Some(dev) = dev.filter(|dev| name(dev).is_err()) {
        return Err(missing(dev));
    }
    let list = Listing {
        only: dev,
        all,
        table: short.then_some(
            "Iface      MTU    RX-OK RX-ERR RX-DRP RX-OVR    TX-OK TX-ERR TX-DRP TX-OVR Flg",
        ),
    };
    if !list.print(n, w)? {
        w.flush()?;
        return Err(missing(dev.unwrap_or_default()));
    }
    Ok(())
}
fn missing(dev: &[u8]) -> io::Error {
    refuse(
        [
            dev,
            b": error fetching interface information: Device not found\n",
        ]
        .concat(),
        1,
    )
}

/// One change, in the words' order.
enum Change<'a> {
    Address(Ipv4Addr),
    Netmask(Ipv4Addr),
    Broadcast(Ipv4Addr),
    Destination(Ipv4Addr),
    /// Bits to set or to clear, and the name of the mode that the kernel may
    /// keep in spite of that.
    Set(u16),
    Clear(u16, Option<&'static str>),
    Mtu(u32),
    Queue(u32),
    Hardware([u8; 6]),
    Name(&'a [u8]),
    /// Whether to add or delete the address, with the length of an IPv6 prefix.
    Alias(bool, Ipv4Addr),
    Address6(bool, Ipv6Addr, u8),
}
use Change::*;

fn words<'a>(n: &Net, a: Args<'a>) -> Result<Vec<Change<'a>>> {
    let mut list = vec![];
    let mut mask = None;
    let first = a.first().copied().unwrap_or_default();
    let inet6 = first == b"inet6";
    if let b"unix" | b"ax25" | b"netrom" | b"rose" | b"ipx" | b"ddp" | b"ec" | b"x25" = first {
        let text = b"ifconfig: the address family `";
        return Err(refuse([text, first, b"' is not supported\n"].concat(), 1));
    }
    let skip = usize::from(inet6 || first == b"inet");
    let mut a = a[skip..].iter().copied();
    while let Some(word) = a.next() {
        let mut value = || a.next().ok_or_else(|| usage(word));
        let change = match word {
            b"up" => Set(UP),
            b"down" => Clear(UP, None),
            b"arp" => Clear(NOARP, None),
            b"-arp" => Set(NOARP),
            b"trailers" => Clear(NOTRAILERS, None),
            b"-trailers" => Set(NOTRAILERS),
            b"promisc" => Set(PROMISC),
            b"-promisc" => Clear(PROMISC, Some("promisc")),
            b"allmulti" => Set(ALLMULTI),
            b"-allmulti" => Clear(ALLMULTI, Some("ALLMULTI")),
            b"multicast" => Set(MULTICAST),
            b"-multicast" => Clear(MULTICAST, Some("MULTICAST")),
            b"dynamic" => Set(DYNAMIC),
            b"-dynamic" => Clear(DYNAMIC, None),
            b"broadcast" => {
                if let Some(ip) = a.next() {
                    list.push(Broadcast(host(n, ip, false)?))
                }
                Set(BROADCAST)
            }
            b"-broadcast" => Clear(BROADCAST, Some("BROADCAST")),
            b"pointopoint" => {
                if let Some(ip) = a.next() {
                    list.push(Destination(host(n, ip, false)?))
                }
                Set(POINTOPOINT)
            }
            b"-pointopoint" => Clear(POINTOPOINT, Some("POINTOPOINT")),
            b"dstaddr" => Destination(host(n, value()?, false)?),
            b"netmask" => Netmask(contiguous(host(n, value()?, false)?)?),
            b"mtu" => Mtu(number(value()?)?),
            b"txqueuelen" => Queue(number(value()?)?),
            b"name" => {
                let new = value()?;
                Name(name(new).map_err(|_| bad(b"interface name", new))?)
            }
            b"hw" => match value()? {
                b"ether" => {
                    let address = value()?;
                    Hardware(ether(address).ok_or_else(|| {
                        refuse([address, b": invalid ether address.\n"].concat(), 1)
                    })?)
                }
                class => return Err(bad(b"hardware class", class)),
            },
            b"add" | b"del" => {
                let address = value()?;
                match ipv6(address) {
                    Some((ip, length)) => Address6(word == b"add", ip, length),
                    None => Alias(word == b"add", host(n, address, false)?),
                }
            }
            b"tunnel" | b"irq" | b"io_addr" | b"mem_start" | b"media" | b"outfill"
            | b"keepalive" | b"metric" => {
                return Err(refuse(
                    [b"ifconfig: `", word, b"' is not supported\n"].concat(),
                    1,
                ))
            }
            _ if inet6 => {
                return Err(refuse(
                    "Don't know how to set addresses for family 10.\n",
                    1,
                ))
            }
            _ => {
                let mut parts = word.splitn(2, |&b| b == b'/');
                let ip = parts.next().unwrap_or_default();
                if let Some(length) = parts.next() {
                    let length = num(length).ok().filter(|&l| l <= 32);
                    let all = length.and_then(|l| bu_inet::Cidr::new(ip_any(), l));
                    match all.map(|c| c.netmask()) {
                        Some(IpAddr::V4(m)) => mask = Some(m),
                        _ => return Err(bad(b"address", word)),
                    }
                }
                Address(if ip == b"default" {
                    Ipv4Addr::UNSPECIFIED
                } else {
                    host(n, ip, true)?
                })
            }
        };
        list.push(change);
    }
    // As the reference does, once the other words are done.
    list.extend(mask.map(Netmask));
    Ok(list)
}
fn ip_any() -> IpAddr {
    Ipv4Addr::UNSPECIFIED.into()
}
fn usage(word: &[u8]) -> io::Error {
    refuse(
        [b"ifconfig: `", word, b"' needs a value\n", SEE].concat(),
        3,
    )
}
fn bad(what: &[u8], word: &[u8]) -> io::Error {
    refuse(
        [b"ifconfig: invalid ", what, b" `", word, b"'\n"].concat(),
        1,
    )
}
fn number(word: &[u8]) -> Result<u32> {
    let digits = std::str::from_utf8(word).unwrap_or_default();
    let (digits, radix) = match digits.strip_prefix("0x") {
        Some(rest) => (rest, 16),
        None => (digits, 10),
    };
    // The kernel takes a signed number.
    let value = u32::from_str_radix(digits, radix).ok();
    value
        .filter(|&v| v <= i32::MAX as u32 && !digits.starts_with('+'))
        .ok_or_else(|| bad(b"number", word))
}
fn contiguous(mask: Ipv4Addr) -> Result<Ipv4Addr> {
    // The kernel says this of any other, and by then the address is set.
    if bu_inet::Cidr::from_netmask(mask, mask).is_none() {
        return Err(refuse("SIOCSIFNETMASK: Invalid argument\n", 1));
    }
    Ok(mask)
}
fn ether(word: &[u8]) -> Option<[u8; 6]> {
    let mut mac = [0; 6];
    let mut parts = word.split(|&b| b == b':');
    for byte in &mut mac {
        let digits = parts.next().filter(|p| matches!(p.len(), 1 | 2))?;
        *byte = digits
            .iter()
            .try_fold(0, |v, &d| Some(v * 16 + (d as char).to_digit(16)? as u8))?;
    }
    parts.next().is_none().then_some(mac)
}
/// An IPv6 address, alone or with the length of its prefix.
fn ipv6(word: &[u8]) -> Option<(Ipv6Addr, u8)> {
    let mut parts = word.splitn(2, |&b| b == b'/');
    let IpAddr::V6(ip) = bu_inet::parse_ip(parts.next()?)? else {
        return None;
    };
    let length = parts.next().map_or(Some(128), |l| num(l).ok())?;
    (length <= 128).then_some((ip, length))
}
/// The IPv4 address of a number or a name.
fn host(n: &Net, word: &[u8], see: bool) -> Result<Ipv4Addr> {
    let v4 = |ip: IpAddr| match ip {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    };
    // No name is made of these alone, and none begins with a dash.
    let digits = |b: &u8| b.is_ascii_digit() || *b == b'.';
    let named = !word.starts_with(b"-") && !word.contains(&b'/') && !word.iter().all(digits);
    bu_inet::inet_aton(word)
        .or_else(|| {
            let list = if named {
                n.host_addresses(word)
            } else {
                vec![]
            };
            list.into_iter().find_map(v4)
        })
        .ok_or_else(|| {
            refuse(
                [word, b": Unknown host\n", if see { SEE } else { b"" }].concat(),
                1,
            )
        })
}

/// The changes to one interface, made in turn.
struct Apply<'a> {
    n: &'a mut Net,
    dev: &'a [u8],
    status: u8,
}
/// Make the changes. The kernel's refusal of one is said, and the rest follow.
fn apply<'a>(n: &mut Net, dev: &'a [u8], list: Vec<Change<'a>>) -> Result<()> {
    let dev = name(dev).map_err(|_| missing(dev))?;
    let mut to = Apply { n, dev, status: 0 };
    for change in list {
        to.make(change)?
    }
    match to.status {
        0 => Ok(()),
        status => Err(refuse("", status)),
    }
}
impl<'a> Apply<'a> {
    /// Say what the kernel refused, and remember the status of the last one,
    /// as the reference does. The result is whether nothing was refused.
    fn say(&mut self, what: &str, status: u8, result: Result<()>) -> Result<bool> {
        let Err(e) = result else { return Ok(true) };
        let errno = e.raw_os_error().ok_or(e)?;
        self.status = status;
        let text = format!("{what}: {}\n", strerror(errno));
        io::stderr().write_all(text.as_bytes())?;
        Ok(false)
    }
    /// Read the flags, and write them back changed.
    fn turn(&mut self, set: u16, clear: u16) -> Result<()> {
        let dev = String::from_utf8_lossy(self.dev);
        let mut old = 0;
        let read = self.n.flags(self.dev).map(|f| old = f);
        let what = format!("{dev}: ERROR while getting interface flags");
        if self.say(&what, 255, read)? {
            let result = self.n.set_flags(self.dev, old & !clear | set);
            self.say("SIOCSIFFLAGS", 255, result)?;
        }
        Ok(())
    }
    fn make(&mut self, change: Change<'a>) -> Result<()> {
        let (n, dev) = (&mut *self.n, self.dev);
        let (what, result) = match change {
            Address(ip) => {
                let result = n.set_address(dev, ip, None);
                self.say("SIOCSIFADDR", 1, result)?;
                // An address starts the link, but the kernel deletes an alias
                // that loses its address.
                if dev.ends_with(b"-") || dev.contains(&b':') && ip.is_unspecified() {
                    return Ok(());
                }
                return self.turn(UP, 0);
            }
            Set(bits) => return self.turn(bits, 0),
            Clear(bits, mode) => {
                self.turn(0, bits)?;
                let Some(mode) = mode else { return Ok(()) };
                if self.n.flags(dev).is_ok_and(|f| f & bits != 0) {
                    let more = match mode {
                        "promisc" => "... maybe other application is running?",
                        _ => ".",
                    };
                    let dev = String::from_utf8_lossy(dev);
                    let text = format!("Warning: Interface {dev} still in {mode} mode{more}\n");
                    io::stderr().write_all(text.as_bytes())?
                }
                return Ok(());
            }
            Alias(true, ip) => return self.add(ip),
            Alias(false, ip) => return self.delete(ip),
            Netmask(ip) => ("SIOCSIFNETMASK", n.set_mask(dev, ip)),
            Broadcast(ip) => ("SIOCSIFBRDADDR", n.set_broadcast(dev, ip)),
            Destination(ip) => ("SIOCSIFDSTADDR", n.set_destination(dev, ip)),
            Mtu(v) => ("SIOCSIFMTU", n.mtu(dev, v)),
            Queue(v) => ("SIOCSIFTXQLEN", n.set_queue(dev, v)),
            Hardware(mac) => ("SIOCSIFHWADDR", n.set_hardware(dev, mac)),
            Name(new) => {
                let result = n.rename(dev, new);
                // No interface has the old name now, or another one does.
                if self.say("SIOCSIFNAME", 1, result)? {
                    self.dev = new
                }
                return Ok(());
            }
            Address6(true, ip, length) => ("SIOCSIFADDR", n.address6(dev, true, ip, length)),
            Address6(false, ip, length) => ("SIOCDIFADDR", n.address6(dev, false, ip, length)),
        };
        self.say(what, 1, result).map(drop)
    }
    /// The labels of the device's aliases, and the one that has this address.
    fn aliases(&self, ip: Ipv4Addr) -> Result<(Vec<Vec<u8>>, Option<usize>)> {
        let mut labels = self.n.addressed()?;
        labels.retain(|l| {
            l.strip_prefix(self.dev)
                .is_some_and(|l| l.starts_with(b":"))
        });
        let mut holder = None;
        for (i, label) in labels.iter().enumerate() {
            let address = self.n.link(label)?.address;
            if address.is_some_and(|c| c.address() == IpAddr::V4(ip)) {
                holder = holder.or(Some(i))
            }
        }
        Ok((labels, holder))
    }
    fn fail(&self, text: &str) -> io::Error {
        let text = [b"ifconfig: ", self.dev, b" ", text.as_bytes(), b"\n"].concat();
        refuse(text, 1)
    }
    /// Delete the alias that has an address, by stopping it.
    fn delete(&mut self, ip: Ipv4Addr) -> Result<()> {
        let (labels, Some(at)) = self.aliases(ip)? else {
            return Err(self.fail(&format!("has no alias with the address {ip}")));
        };
        let result = self.n.up(&labels[at], false);
        self.say("SIOCSIFFLAGS", 255, result).map(drop)
    }
    /// Give the device one more address, under its first free label and with
    /// the mask that its own address has.
    fn add(&mut self, ip: Ipv4Addr) -> Result<()> {
        let base = match self.n.link(self.dev) {
            Err(e) if e.raw_os_error() == Some(19) => return Err(missing(self.dev)),
            link => link?,
        };
        let Some((IpAddr::V4(own), IpAddr::V4(mask))) =
            base.address.map(|c| (c.address(), c.netmask()))
        else {
            return Err(self.fail("has no IPv4 address, and an alias needs one beside it"));
        };
        let (labels, holder) = self.aliases(ip)?;
        if holder.is_some() || own == ip {
            return Ok(());
        }
        let mut number = 0;
        let label = loop {
            let label = [self.dev, format!(":{number}").as_bytes()].concat();
            if !labels.contains(&label) {
                break label;
            }
            number += 1
        };
        if name(&label).is_err() {
            return Err(self.fail("has a name too long for an alias"));
        }
        let result = self.n.set_address(&label, ip, None);
        self.say("SIOCSIFADDR", 1, result)?;
        let result = self.n.set_mask(&label, mask);
        self.say("SIOCSIFNETMASK", 1, result)?;
        if let (true, Some(ip)) = (base.flags & u32::from(BROADCAST) != 0, base.broadcast) {
            let result = self.n.set_broadcast(&label, ip);
            self.say("SIOCSIFBRDADDR", 1, result)?;
        }
        let result = self.n.up(&label, true);
        self.say("SIOCSIFFLAGS", 255, result).map(drop)
    }
}
