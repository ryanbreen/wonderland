//! `route add` and `route del`: every word is read before the kernel is asked.
use super::mistake;
use bu_netcfg::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const HOST: u16 = 0x4;
const REINSTATE: u16 = 0x8;
const DYNAMIC: u16 = 0x10;
const MODIFIED: u16 = 0x20;
const MSS: u16 = 0x40;
const WINDOW: u16 = 0x80;
const IRTT: u16 = 0x100;
const REJECT: u16 = 0x200;

pub fn change(n: &mut Net, add: bool, inet6: bool, words: Args) -> Result<()> {
    let result = if inet6 {
        change6(n, add, words)?
    } else {
        change4(n, add, words)?
    };
    result.map_err(|e| said(if add { "SIOCADDRT" } else { "SIOCDELRT" }, e))
}
/// The kernel's refusal, in the reference's words.
fn said(what: &str, e: std::io::Error) -> std::io::Error {
    match e.raw_os_error() {
        Some(errno) => refuse(format!("{what}: {}\n", kernel::strerror(errno)), 7),
        None => e,
    }
}
fn unknown(word: &[u8], why: &str) -> std::io::Error {
    refuse([word, b": ", why.as_bytes(), b"\n"].concat(), 6)
}

/// The words of a change, each with its value.
struct Words<'a>(std::slice::Iter<'a, &'a [u8]>);
impl<'a> Words<'a> {
    fn value(&mut self, word: &[u8]) -> Result<&'a [u8]> {
        let value = self.0.next().copied();
        value.ok_or_else(|| mistake(&format!("`{}' needs a value", word.escape_ascii())))
    }
    fn number(&mut self, word: &[u8], most: u32) -> Result<u32> {
        let value = self.value(word)?;
        let digits = value.first().is_some_and(u8::is_ascii_digit);
        let number = num(value).ok().filter(|&v| digits && v <= most);
        number.ok_or_else(|| {
            let (word, value) = (word.escape_ascii(), value.escape_ascii());
            mistake(&format!("invalid {word} `{value}'"))
        })
    }
    /// The device: the value of dev, or the last word when it is no other.
    fn device(&mut self, word: &'a [u8]) -> Result<&'a [u8]> {
        match word {
            b"dev" | b"device" => self.value(word),
            _ if self.0.as_slice().is_empty() => Ok(word),
            _ => Err(mistake(&format!(
                "`{}' is not a word of a route",
                word.escape_ascii()
            ))),
        }
    }
}
/// Set a value that may be given once.
fn once<T>(slot: &mut Option<T>, word: &[u8], value: T) -> Result<()> {
    match slot.replace(value) {
        None => Ok(()),
        Some(_) => Err(mistake(&format!(
            "`{}' is given twice",
            word.escape_ascii()
        ))),
    }
}

fn host4(n: &Net, word: &[u8]) -> Option<Ipv4Addr> {
    bu_inet::inet_aton(word).or_else(|| {
        // No name is made of digits and dots alone, or has a slash.
        let number = word.iter().all(|b| b.is_ascii_digit() || *b == b'.');
        let found = if number || word.contains(&b'/') {
            vec![]
        } else {
            n.host_addresses(word)
        };
        found.into_iter().find_map(|ip| match ip {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        })
    })
}
/// The result inside is the kernel's.
fn change4(n: &mut Net, add: bool, words: Args) -> Result<Result<()>> {
    let (kind, words) = match words {
        [kind @ (b"-net" | b"-host"), rest @ ..] => (*kind, rest),
        _ => (&b""[..], words),
    };
    let (&target, rest) = words
        .split_first()
        .ok_or_else(|| mistake("a destination is needed"))?;
    let mut parts = target.splitn(2, |&b| b == b'/');
    let address = parts.next().unwrap_or_default();
    let mut mask = match parts.next() {
        None => None,
        Some(length) => {
            let length = num(length).ok().filter(|l| *l <= 32);
            let all = length.and_then(|l| Cidr::new(Ipv4Addr::BROADCAST.into(), l));
            match all.map(|c| c.netmask()) {
                Some(IpAddr::V4(mask)) => Some(mask),
                _ => return Err(mistake("the length of a prefix is a number up to 32")),
            }
        }
    };
    let network = || Names::load(n, |_| None).map(|names| names.address(address));
    let (to, net) = match bu_inet::inet_aton(address) {
        _ if address == b"default" => (Ipv4Addr::UNSPECIFIED, kind != b"-host"),
        Some(ip) => (ip, kind == b"-net"),
        None if kind == b"-host" => (
            host4(n, address).ok_or_else(|| unknown(address, "Unknown host"))?,
            false,
        ),
        None => match network()? {
            Some(ip) => (ip, true),
            None => {
                let why = "Host name lookup failure";
                (
                    host4(n, address).ok_or_else(|| unknown(address, why))?,
                    kind == b"-net",
                )
            }
        },
    };
    let mut given = mask.is_some();
    // The length 32 says no more than a host. A network keeps it: without its
    // mask, 0.0.0.0/32 is the default route.
    mask = mask.filter(|m| net || *m != Ipv4Addr::BROADCAST);
    let (mut gateway, mut metric, mut dev) = (None, None, None);
    let (mut mss, mut window, mut irtt) = (None, None, None);
    let mut flags = 0;
    let mut rest = Words(rest.iter());
    while let Some(&word) = rest.0.next() {
        match word {
            b"gw" | b"gateway" => {
                let value = rest.value(word)?;
                if bu_inet::inet_aton(value).is_none()
                    && Names::load(n, |_| None)?.address(value).is_some()
                {
                    let value = value.escape_ascii();
                    return Err(mistake(&format!(
                        "{value}: cannot use a NETWORK as gateway!"
                    )));
                }
                let ip = host4(n, value).ok_or_else(|| unknown(value, "Unknown host"))?;
                once(&mut gateway, word, ip)?
            }
            b"netmask" if given => return Err(mistake("the netmask is given twice")),
            b"netmask" => {
                let value = rest.value(word)?;
                let ip = bu_inet::inet_aton(value).ok_or_else(|| unknown(value, "Unknown host"))?;
                mask = Some(ip);
                given = true
            }
            // The kernel's own field holds one more than this.
            b"metric" => once(&mut metric, word, rest.number(word, i16::MAX as u32 - 1)?)?,
            b"mss" | b"mtu" => match rest.number(word, 65536)? {
                64.. if mss.is_some() => return Err(mistake("the mss is given twice")),
                value @ 64.. => mss = Some(value),
                _ => return Err(mistake("Invalid MSS/MTU.")),
            },
            b"window" => match rest.number(word, i32::MAX as u32)? {
                value @ 128.. => once(&mut window, word, value)?,
                _ => return Err(mistake("Invalid window.")),
            },
            b"irtt" => once(&mut irtt, word, rest.number(word, u16::MAX.into())?)?,
            b"reject" => flags |= REJECT,
            b"mod" => flags |= MODIFIED,
            b"dyn" => flags |= DYNAMIC,
            b"reinstate" => flags |= REINSTATE,
            _ => once(&mut dev, b"dev", rest.device(word)?)?,
        }
    }
    if let Some(mask) = mask.filter(|_| !net) {
        let rest = !u32::from(mask);
        let text = format!("netmask {rest:08x} doesn't make sense with host route");
        return Err(mistake(&text));
    }
    let mask = mask.unwrap_or(Ipv4Addr::UNSPECIFIED);
    if !mask.is_unspecified() {
        if bu_inet::Cidr::from_netmask(to, mask).is_none() {
            return Err(mistake(&format!("bogus netmask {mask}")));
        }
        if u32::from(to) & !u32::from(mask) != 0 {
            return Err(mistake("netmask doesn't match route address"));
        }
    }
    if !net {
        flags |= HOST
    }
    for (value, bit) in [(mss, MSS), (window, WINDOW), (irtt, IRTT)] {
        if value.is_some() {
            flags |= bit
        }
    }
    let mut entry = route_entry(to, mask, gateway, flags, metric)?;
    entry[96..104].copy_from_slice(&u64::from(mss.unwrap_or(0)).to_ne_bytes());
    entry[104..112].copy_from_slice(&u64::from(window.unwrap_or(0)).to_ne_bytes());
    entry[112..114].copy_from_slice(&(irtt.unwrap_or(0) as u16).to_ne_bytes());
    let dev = dev
        .map(|d| name(d).map_err(|_| said("SIOCADDRT", no_device())))
        .transpose()?;
    Ok(n.route_entry(add, entry, dev))
}
fn no_device() -> std::io::Error {
    std::io::Error::from_raw_os_error(19)
}

fn host6(n: &Net, word: &[u8]) -> Result<Ipv6Addr> {
    let v6 = |ip: IpAddr| match ip {
        IpAddr::V6(ip) => Some(ip),
        IpAddr::V4(_) => None,
    };
    let number = word.contains(&b':') || word.starts_with(b"-");
    let found = match bu_inet::parse_ip(word) {
        Some(ip) => vec![ip],
        None if number => vec![],
        None => n.host_addresses(word),
    };
    found
        .into_iter()
        .find_map(v6)
        .ok_or_else(|| unknown(word, "Unknown host"))
}
fn change6(n: &mut Net, add: bool, words: Args) -> Result<Result<()>> {
    let (&target, rest) = words
        .split_first()
        .ok_or_else(|| mistake("a destination is needed"))?;
    let mut parts = target.splitn(2, |&b| b == b'/');
    let address = parts.next().unwrap_or_default();
    let (to, length) = match parts.next() {
        None if address == b"default" => (Ipv6Addr::UNSPECIFIED, 0),
        None => (host6(n, address)?, 128),
        Some(length) => {
            let length = num(length).ok().filter(|l| *l <= 128);
            let why = "the length of a prefix is a number up to 128";
            (host6(n, address)?, length.ok_or_else(|| mistake(why))?)
        }
    };
    let (mut gateway, mut metric, mut dev) = (None, None, None);
    let mut rest = Words(rest.iter());
    while let Some(&word) = rest.0.next() {
        match word {
            b"gw" | b"gateway" => once(&mut gateway, word, host6(n, rest.value(word)?)?)?,
            b"metric" => once(&mut metric, word, rest.number(word, i32::MAX as u32)?)?,
            _ => once(&mut dev, b"dev", rest.device(word)?)?,
        }
    }
    let index = match dev {
        None => 0,
        Some(dev) => {
            let index = name(dev).map_err(|_| no_device()).and_then(|d| n.index(d));
            index.map_err(|e| said("SIOCGIFINDEX", e))?
        }
    };
    let route = Route6 {
        to,
        length,
        gateway,
        metric: metric.unwrap_or(1),
        index,
    };
    Ok(n.route6(add, &route))
}
