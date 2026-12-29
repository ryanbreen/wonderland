//! Which server to ask about an object, and how each one wants the question put.
//! [`tables`](super::tables) has what IANA and the regional registries publish.
use super::tables::{GENERIC, OTHERS, SYSTEMS, V4, V6};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Registry {
    Afrinic,
    Apnic,
    Arin,
    Iana,
    Lacnic,
    Ripe,
}
impl Registry {
    pub fn host(self) -> &'static str {
        match self {
            Self::Afrinic => "whois.afrinic.net",
            Self::Apnic => "whois.apnic.net",
            Self::Arin => "whois.arin.net",
            Self::Iana => IANA,
            Self::Lacnic => "whois.lacnic.net",
            Self::Ripe => "whois.ripe.net",
        }
    }
}
pub const IANA: &str = "whois.iana.org";
/// The registry of .com and .net knows little more than the registrar of a name.
const VERISIGN: &str = "whois.verisign-grs.com";
/// Other domains whose registry names the registrar, which the original asks next, as runs
/// of it under every top-level domain showed. The names from the second line on are those
/// of India in its scripts.
const REGISTRARS: &str = "bz in info lc me mobi pr tv vc \
xn--2scrj9c xn--3hcrj9c xn--45br5cyl xn--45brj9c xn--fpcrj9c3d xn--gecrj9c xn--h2breg3eve \
xn--h2brj9c xn--h2brj9c8c xn--mgbbh1a xn--mgbbh1a71e xn--mgbgu82a xn--rvc1e0am3e \
xn--s9brj9c xn--xkc2dl3a5ee0h";

/// Zones below a top-level domain that have a registry of their own, and its server. The
/// original named the same ones in runs with each name of one or two letters and with the
/// usual words below every top-level domain.
#[rustfmt::skip]
const ZONES: &[(&str, &str)] = &[
    ("whois.centralnic.net", "br.com cn.com de.com eu.com gb.com gr.com hu.com no.com qc.com \
ru.com sa.com se.com uk.com us.com uy.com web.com za.com gb.net in.net se.net uk.net"),
    ("whois.eu.org", "eu.org"),
    ("whois.za.net", "za.net"),
    ("whois.za.org", "za.org"),
    ("whois.uk.co", "uk.co"),
    ("whois.co.ca", "co.ca"),
    ("whois.co.pl", "co.pl"),
    ("whois.edu.cn", "edu.cn"),
    ("whois.nic.priv.at", "priv.at"),
    ("whois.nic.gov", "fed.us"),
    ("whois.nic.ac.uk", "ac.uk"),
    ("whois.gov.uk", "gov.uk"),
    ("whois.nic.gov.scot", "gov.scot"),
    ("whois.nic.gov.wales", "gov.wales"),
    ("whois.biz.ua", "biz.ua"),
    ("whois.co.ua", "co.ua"),
    ("whois.pp.ua", "pp.ua"),
    ("whois.flexireg.net", "com.ru msk.ru nov.ru spb.ru msk.su nov.su spb.su"),
    ("whois.free.net", "ac.ru"),
    ("whois.informika.ru", "edu.ru"),
    ("whois.nic.net.ru", "net.ru org.ru pp.ru"),
    ("whois.ac.za", "ac.za"),
    ("whois.gov.za", "gov.za"),
    ("whois.registry.net.za", "co.za"),
    ("net-whois.registry.net.za", "net.za"),
    ("org-whois.registry.net.za", "org.za"),
    ("web-whois.registry.net.za", "web.za"),
    ("whois.ripe.net", "e164.arpa"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Ask this server.
    Ask(String),
    /// Ask the first server. When it has no address, IANA may name another one for
    /// the top-level domain.
    Usual(String, String),
    /// Ask IANA which server knows the names under this top-level domain.
    Under(String),
    /// Ask about the IPv4 address inside an IPv6 address of this kind instead.
    Inside(&'static str, Ipv4Addr),
    /// An address or a number that no registry has.
    Unassigned,
    Unknown,
}

fn find<T: PartialOrd + Copy>(ranges: &[(T, T, Registry)], value: T) -> Choice {
    let after = ranges.partition_point(|range| range.0 <= value);
    match after.checked_sub(1).map(|at| ranges[at]) {
        Some((_, last, registry)) if value <= last => Choice::Ask(registry.host().into()),
        _ => Choice::Unassigned,
    }
}
fn address(address: IpAddr) -> Choice {
    match address {
        IpAddr::V4(v4) => find(V4, u32::from(v4) >> 8),
        IpAddr::V6(v6) => match v6.segments() {
            // RFC 3056, and RFC 4380 with its address in other bits.
            [0x2002, a, b, ..] => Choice::Inside("6to4", joined(a, b)),
            [0x2001, 0, .., a, b] => Choice::Inside("Teredo", joined(!a, !b)),
            _ => find(V6, (u128::from(v6) >> 64) as u64),
        },
    }
}
fn joined(high: u16, low: u16) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(high) << 16 | u32::from(low))
}
/// An address, or a network with the length of its prefix.
fn network(text: &str) -> Option<(IpAddr, bool)> {
    let (address, length) = match text.split_once('/') {
        Some((address, length)) => (address, Some(length.parse::<u8>().ok()?)),
        None => (text, None),
    };
    let address: IpAddr = address.parse().ok()?;
    let most = if address.is_ipv4() { 32 } else { 128 };
    (length.unwrap_or(0) <= most).then_some((address, length.is_some()))
}
/// The network that a name for looking up names backwards stands for.
fn reverse(name: &str) -> Option<IpAddr> {
    if let Some(labels) = name.strip_suffix(".in-addr.arpa") {
        let mut bytes = [0; 4];
        let mut labels = labels.rsplit('.');
        for (byte, label) in bytes.iter_mut().zip(labels.by_ref()) {
            *byte = label.parse().ok()?;
        }
        return labels.next().is_none().then_some(bytes.into());
    }
    let mut bits = 0u128;
    let mut at = 128u32;
    for label in name.strip_suffix(".ip6.arpa")?.rsplit('.') {
        let digit = u128::from_str_radix(label, 16).ok()?;
        at = at.checked_sub(4).filter(|_| label.len() == 1)?;
        bits |= digit << at;
    }
    Some(Ipv6Addr::from(bits).into())
}
/// The digits of an autonomous system number, also before the rest of the name of
/// a set (RFC 2622, section 5).
fn system(object: &str) -> Option<u32> {
    let rest = object.strip_prefix("as").or(object.strip_prefix("AS "))?;
    let digits = rest.trim_start_matches(' ').split(':').next()?;
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())?
}
fn listed(names: &str, name: &str) -> bool {
    names.split(' ').any(|known| known == name)
}
fn domain(object: &str) -> Choice {
    let (rest, top) = object.rsplit_once('.').unwrap_or(("", object));
    let known = listed(GENERIC, top) || listed(OTHERS, top);
    if !known || (rest.is_empty() && object.contains('.')) {
        return Choice::Unknown;
    }
    // The zone itself is a name of the domain above it.
    if let Some((_, label)) = rest.rsplit_once('.') {
        let zone = format!("{label}.{top}");
        if let Some((server, _)) = ZONES.iter().find(|(_, zones)| listed(zones, &zone)) {
            return Choice::Ask((*server).into());
        }
    }
    match (rest, top) {
        ("", _) | ("in-addr" | "ip6", "arpa") => Choice::Ask(IANA.into()),
        (_, "com" | "net") => Choice::Ask(VERISIGN.into()),
        _ if listed(GENERIC, top) => Choice::Usual(format!("whois.nic.{top}"), top.into()),
        _ => Choice::Under(top.into()),
    }
}
/// The names that registries give people, organizations, networks, and sets.
fn handle(object: &str) -> Option<Registry> {
    const SETS: [&str; 5] = ["as-", "rs-", "rtrs-", "fltr-", "prng-"];
    let ending = object.rsplit_once('-').map(|(_, ending)| ending)?;
    Some(match ending {
        "ripe" | "mnt" => Registry::Ripe,
        "ap" => Registry::Apnic,
        "afrinic" => Registry::Afrinic,
        "lacnic" => Registry::Lacnic,
        "arin" => Registry::Arin,
        _ if SETS.iter().any(|set| object.starts_with(set)) => Registry::Ripe,
        _ => return None,
    })
}
/// The server for an object in small letters. `usual` is the one for names that
/// belong to no registry in particular.
pub fn choose(object: &str, usual: Option<&str>) -> Choice {
    if let Some((found, _)) = network(object) {
        return address(found);
    }
    if let Some(found) = reverse(object) {
        return address(found);
    }
    if let Some(number) = system(object) {
        return find(SYSTEMS, number);
    }
    if object.contains(['@', '/']) {
        return Choice::Unknown;
    }
    let choice = domain(object);
    if choice != Choice::Unknown {
        return choice;
    }
    if let Some(registry) = handle(object).filter(|_| !object.contains('.')) {
        return Choice::Ask(registry.host().into());
    }
    match usual {
        Some(server) => Choice::Ask(server.into()),
        // The handles of ARIN have no ending of their own.
        None if object.contains('-') && !object.contains('.') => {
            Choice::Ask(Registry::Arin.host().into())
        }
        None => Choice::Unknown,
    }
}

/// How a server names another one that knows more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refers {
    No,
    /// In a line for the registrar of a domain.
    Registrar,
    /// In a line for the registry that has the network.
    Registry,
    /// In a line of IANA for the object, which -I needs.
    Iana,
    /// In the same line, if there is one.
    Perhaps,
    /// In a line of IANA for the names under a top-level domain.
    Top,
}
/// Whether to look for another server in the answer to an object. `chosen` is
/// false for a server that the user named.
pub fn refers(server: &str, object: &str, chosen: bool) -> Refers {
    let registrar = || {
        let top = object.rsplit_once('.').map(|(_, top)| top);
        server.ends_with(".verisign-grs.com")
            || top.is_some_and(|top| listed(REGISTRARS, top)) && !takes_flags(server)
    };
    if server == Registry::Arin.host() && !object.contains(' ') {
        Refers::Registry
    } else if server == IANA {
        Refers::Perhaps
    } else if chosen && registrar() {
        Refers::Registrar
    } else {
        Refers::No
    }
}
/// Whether the server runs the software of the RIPE Database, with its options.
pub fn takes_flags(server: &str) -> bool {
    use Registry::*;
    [Ripe, Apnic, Afrinic].iter().any(|r| r.host() == server)
}
/// The question about an object. `flags` are the options for the database of RIPE,
/// and `japanese` leaves out the wish for an answer in English.
pub fn question(
    server: &str,
    object: &str,
    flags: &[String],
    chosen: bool,
    japanese: bool,
) -> String {
    let mut words = Vec::new();
    if takes_flags(server) {
        // RIPE asks programs to say what they are, in two letters and a version.
        words.push(concat!("-V Wl", env!("CARGO_PKG_VERSION")).to_string());
        words.extend_from_slice(flags);
        if server == Registry::Ripe.host() {
            words.push("--charset UTF-8".into());
        }
        words.push(object.into());
        return words.join(" ");
    }
    words.extend_from_slice(flags);
    let spaced = object.contains(' ');
    words.push(match server {
        "whois.arin.net" if !spaced => match (network(object), system(object)) {
            (Some((_, false)), _) => format!("n + {object}"),
            (Some((_, true)), _) => format!("r + = {object}"),
            (_, Some(_)) if !object.contains(':') => format!("a {}", &object[2..]),
            _ if object.contains(':') => format!("n + {object}"),
            _ => object.into(),
        },
        "whois.denic.de" if !spaced && object.ends_with(".de") && flags.is_empty() => {
            format!("-T dn,ace {object}")
        }
        "whois.punktum.dk" | "whois.dk-hostmaster.dk" if !spaced && object.ends_with(".dk") => {
            format!("--charset=utf-8 --show-handles {object}")
        }
        "whois.punktum.dk" | "whois.dk-hostmaster.dk" => format!("--charset=utf-8 {object}"),
        "whois.nic.ad.jp" | "whois.jprs.jp" => {
            let object = match system(object).filter(|_| server == "whois.nic.ad.jp") {
                Some(number) => format!("AS {number}"),
                None => object.into(),
            };
            let end = if japanese || object.ends_with("/e") {
                ""
            } else {
                "/e"
            };
            object + end
        }
        _ if chosen
            && server.ends_with(".verisign-grs.com")
            && !object.contains([' ', '='])
            && object.matches('.').count() == 1 =>
        {
            format!("domain {object}")
        }
        _ => object.into(),
    });
    words.join(" ")
}
