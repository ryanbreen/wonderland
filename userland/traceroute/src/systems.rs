//! Which autonomous systems announce an address, from a registry of routes (RFC 2622) that is
//! asked as whois asks (RFC 3912).
use bu_inet::{Cidr, Family};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, TcpStream},
    time::Duration,
};

const REGISTRY: (&[u8], u16) = (b"whois.radb.net", 43);
const WAIT: Duration = Duration::from_secs(5);
/// The most that is read of an answer.
const LIMIT: u64 = 1 << 16;

fn ask(ip: IpAddr) -> io::Result<Vec<u8>> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for address in bu_inet::endpoints_of(REGISTRY.0, REGISTRY.1, Family::Any)? {
        let mut stream = match TcpStream::connect_timeout(&address, WAIT) {
            Ok(stream) => stream,
            Err(error) => {
                last = error;
                continue;
            }
        };
        stream.set_read_timeout(Some(WAIT))?;
        stream.write_all(format!("{ip}\r\n").as_bytes())?;
        let mut answer = Vec::new();
        stream.take(LIMIT).read_to_end(&mut answer)?;
        return Ok(answer);
    }
    Err(last)
}

/// The origins of the smallest network of the answer that has the address, with a slash between
/// them, or a star if there is none.
pub fn origins(answer: &[u8], ip: IpAddr) -> String {
    let mut best: Option<(u8, Vec<String>)> = None;
    let mut route = None;
    for line in String::from_utf8_lossy(answer).lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name {
            "route" | "route6" => {
                let network = Cidr::parse(value.as_bytes());
                route = network.filter(|network| has(network, ip)).map(|network| network.prefix_len());
            }
            "origin" => {
                let Some(length) = route else { continue };
                // The registry's text goes to a terminal, so only what a number can have stays.
                let origin: String = value.chars().take_while(char::is_ascii_alphanumeric).collect();
                match &mut best {
                    Some((longest, _)) if *longest > length => {}
                    Some((longest, origins)) if *longest == length => {
                        if !origins.contains(&origin) {
                            origins.push(origin);
                        }
                    }
                    _ => best = Some((length, vec![origin])),
                }
            }
            _ => {}
        }
    }
    best.map_or("*".into(), |(_, origins)| origins.join("/"))
}

fn has(network: &Cidr, ip: IpAddr) -> bool {
    Cidr::new(ip, network.prefix_len())
        .is_some_and(|own| own.network() == network.network() && ip.is_ipv4() == network.address().is_ipv4())
}

/// The same for an address, and two exclamation marks if nobody answers.
pub fn of(ip: IpAddr) -> String {
    ask(ip).map_or("!!".into(), |answer| origins(&answer, ip))
}
