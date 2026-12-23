//! httpd.conf: who may ask for what, and how some files are served.
use bu_diag::file_error;
use bu_service::server;
use std::{
    fs,
    io::{self, Write},
    net::{IpAddr, SocketAddr},
    os::unix::ffi::OsStrExt,
    path::Path,
};

/// The codes an `E` line can give a page of its own.
const PAGES: &[u16] = &[400, 401, 403, 404, 501, 502];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Addresses {
    All,
    Net(IpAddr, u32),
}

impl Addresses {
    /// `*`, an address, one with `/BITS` or `/MASK`, or the first numbers of
    /// an IPv4 address, such as `10.` or `192.0.2`.
    fn parse(text: &str) -> Option<Self> {
        if text == "*" {
            return Some(Self::All);
        }
        if let Some((address, bits)) = text.split_once('/') {
            let address: IpAddr = address.parse().ok()?;
            let most = if address.is_ipv4() { 32 } else { 128 };
            let bits = match bits.parse::<std::net::Ipv4Addr>() {
                Ok(mask) if address.is_ipv4() => {
                    let mask = u32::from(mask);
                    (mask.leading_ones() == mask.count_ones()).then(|| mask.count_ones())?
                }
                _ => bits.parse().ok()?,
            };
            return (bits <= most).then_some(Self::Net(address, bits));
        }
        if let Ok(address) = text.parse::<IpAddr>() {
            let bits = if address.is_ipv4() { 32 } else { 128 };
            return Some(Self::Net(address, bits));
        }
        let numbers = text.strip_suffix('.').unwrap_or(text).split('.');
        let numbers: Vec<u8> = numbers.map(|n| n.parse().ok()).collect::<Option<_>>()?;
        let mut address = [0; 4];
        address.get_mut(..numbers.len())?.copy_from_slice(&numbers);
        Some(Self::Net(address.into(), numbers.len() as u32 * 8))
    }

    /// A client whose address nobody knows is only among all of them.
    fn has(&self, peer: Option<IpAddr>) -> bool {
        let (net, bits) = match self {
            Self::All => return true,
            Self::Net(net, bits) => (*net, *bits),
        };
        match (net, peer.map(|peer| peer.to_canonical())) {
            (IpAddr::V4(net), Some(IpAddr::V4(peer))) => {
                let differ = u32::from(net) ^ u32::from(peer);
                differ.checked_shr(32 - bits).unwrap_or(0) == 0
            }
            (IpAddr::V6(net), Some(IpAddr::V6(peer))) => {
                let differ = u128::from(net) ^ u128::from(peer);
                differ.checked_shr(128 - bits).unwrap_or(0) == 0
            }
            _ => false,
        }
    }
}

/// `/PATH:USER:PASSWORD`. The path is kept as its parts.
#[derive(Clone, Debug)]
pub struct Login {
    pub path: Vec<Vec<u8>>,
    pub user: Vec<u8>,
    pub password: Vec<u8>,
}

/// `P:/PATH:HOST:PORT/NEW`.
#[derive(Clone, Debug)]
pub struct Proxy {
    pub path: Vec<Vec<u8>>,
    pub host: Vec<u8>,
    pub port: u16,
    pub new: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub access: Vec<(bool, Addresses)>,
    pub logins: Vec<Login>,
    /// Extensions without their dot, with their type or their program.
    pub types: Vec<(Vec<u8>, Vec<u8>)>,
    pub programs: Vec<(Vec<u8>, Vec<u8>)>,
    pub proxies: Vec<Proxy>,
    pub pages: Vec<(u16, Vec<u8>)>,
    pub index: Option<Vec<u8>>,
    pub home: Option<Vec<u8>>,
}

pub fn parts(path: &[u8]) -> Vec<Vec<u8>> {
    let parts = path.split(|&b| b == b'/').filter(|part| !part.is_empty());
    parts.map(<[u8]>::to_vec).collect()
}

fn proxy(rest: &[u8]) -> Option<Proxy> {
    let (path, target) = rest.split_at(rest.iter().position(|&b| b == b':')?);
    let target = &target[1..];
    let target = target.strip_prefix(b"http://").unwrap_or(target);
    let slash = target
        .iter()
        .position(|&b| b == b'/')
        .unwrap_or(target.len());
    let (host, new) = target.split_at(slash);
    let (host, port) = match host.iter().rposition(|&b| b == b':') {
        Some(at) => (
            &host[..at],
            std::str::from_utf8(&host[at + 1..]).ok()?.parse().ok()?,
        ),
        None => (host, 80),
    };
    (path.starts_with(b"/") && !host.is_empty()).then(|| Proxy {
        path: parts(path),
        host: host.to_vec(),
        port,
        new: new.to_vec(),
    })
}

impl Config {
    /// Whether every list of addresses lets this client in. The first line
    /// that has the address decides, and no line is a yes.
    pub fn allows(&self, peer: Option<IpAddr>) -> bool {
        let line = self.access.iter().find(|(_, who)| who.has(peer));
        line.is_none_or(|(allow, _)| *allow)
    }

    /// The line's meaning, or None for one that has none. The paths of a
    /// directory's own file start at that directory, `base`.
    fn line(&mut self, line: &[u8], base: &[Vec<u8>], top: bool) -> Option<()> {
        let after = |n: usize| line.get(n..).filter(|rest| !rest.is_empty());
        match *line {
            [b'/', ..] => {
                let mut fields = line.splitn(3, |&b| b == b':');
                let path = parts(fields.next()?);
                self.logins.push(Login {
                    path: [base, &path].concat(),
                    user: fields.next()?.to_vec(),
                    password: fields.next()?.to_vec(),
                });
            }
            [b'.', ..] => {
                let at = line.iter().position(|&b| b == b':')?;
                let kind = after(at + 1)?;
                self.types.push((line[1..at].to_vec(), kind.to_vec()));
            }
            [b'A' | b'a' | b'D' | b'd', b':', ..] => {
                let who = std::str::from_utf8(&line[2..])
                    .ok()
                    .and_then(Addresses::parse);
                let allow = line[0].eq_ignore_ascii_case(&b'A');
                // Let nobody in by mistake: a line that can't be read denies all.
                let (allow, addresses) = match &who {
                    Some(who) => (allow, who.clone()),
                    None => (false, Addresses::All),
                };
                match who {
                    Some(_) => self.access.push((allow, addresses)),
                    None => self.access.insert(0, (allow, addresses)),
                }
                who?;
            }
            _ if !top => return None,
            [b'*', b'.', ..] => {
                let at = line.iter().position(|&b| b == b':')?;
                let program = after(at + 1)?;
                self.programs.push((line[2..at].to_vec(), program.to_vec()));
            }
            [b'I' | b'i', b':', ..] => self.index = Some(after(2)?.to_vec()),
            [b'H' | b'h', b':', ..] => self.home = Some(after(2)?.to_vec()),
            [b'P' | b'p', b':', ..] => self.proxies.push(proxy(&line[2..])?),
            [b'E' | b'e', a, b, c, b':', ..] if [a, b, c].iter().all(u8::is_ascii_digit) => {
                let code = [a, b, c]
                    .iter()
                    .fold(0, |n, b| n * 10 + u16::from(b - b'0'));
                let page = after(5)?.to_vec();
                if PAGES.contains(&code) {
                    self.pages.push((code, page));
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// Read a file's lines. A line that means nothing is reported and left out.
    fn read(path: &Path, base: &[Vec<u8>], top: bool) -> io::Result<Self> {
        let mut config = Self::default();
        for line in fs::read(path)?.split(|&b| b == b'\n') {
            let end = line.iter().position(|&b| b == b'#').unwrap_or(line.len());
            let line = line[..end].trim_ascii();
            if !line.is_empty() && config.line(line, base, top).is_none() {
                let shown = String::from_utf8_lossy(line);
                say(&format!("config error '{shown}' in '{}'", path.display()));
            }
        }
        Ok(config)
    }

    pub fn main(path: &Path) -> io::Result<Self> {
        Self::read(path, &[], true)
    }

    /// A directory's own file, if it has one.
    pub fn directory(path: &Path, base: &[Vec<u8>]) -> io::Result<Option<Self>> {
        match Self::read(path, base, false) {
            Ok(config) => Ok(Some(config)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(None)
            }
            Err(e) => {
                say(&format!("{}: {}", path.display(), file_error(&e)));
                Err(e)
            }
        }
    }
}

impl Proxy {
    pub fn address(&self) -> Result<SocketAddr, String> {
        server::address(std::ffi::OsStr::from_bytes(&self.host), self.port)
    }
}

pub fn say(text: &str) {
    let _ = io::stderr().write_all(format!("httpd: {text}\n").as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(lines: &[&str]) -> (Config, Vec<bool>) {
        let mut config = Config::default();
        let mut line = |line: &&str| config.line(line.as_bytes(), &[], true).is_some();
        let known = lines.iter().map(&mut line).collect();
        (config, known)
    }

    #[test]
    fn addresses() {
        let v6 = "::1";
        for (rule, peer, expected) in [
            ("127.", "127.0.0.1", true),
            ("127.1.", "127.2.0.1", false),
            ("127.0.2", "127.0.2.77", true),
            ("127.0.2.0/25", "127.0.2.127", true),
            ("127.0.2.0/25", "127.0.2.128", false),
            ("127.0.2.0/255.255.255.0", "127.0.2.128", true),
            ("0.0.0.0/0", "127.0.2.1", true),
            ("127.0.2.1", "::ffff:127.0.2.1", true),
            ("::/127", v6, true),
            ("::/128", v6, false),
            ("0.0.0.0/0", v6, false),
            ("*", v6, true),
        ] {
            let found = Addresses::parse(rule).unwrap().has(peer.parse().ok());
            assert_eq!(found, expected, "{rule} {peer}");
        }
        for bad in [
            "",
            "300.1",
            "127.0.0.1.5",
            "127.0.2.0/33",
            "127.0.2.0/255.0.255.0",
            "x",
        ] {
            assert_eq!(Addresses::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_first_line_decides_and_a_broken_one_denies() {
        let peer = "127.0.2.1".parse().ok();
        assert!(config(&["A:127.0.2.", "D:*"]).0.allows(peer));
        assert!(!config(&["A:127.0.3.", "D:*"]).0.allows(peer));
        assert!(!config(&["A:127.0.2.", "D:*"]).0.allows(None));
        assert!(config(&["A:127.0.3."]).0.allows(peer));
        let (broken, known) = config(&["A:*", "D:127.0.2.x"]);
        assert_eq!((broken.allows(peer), known), (false, vec![true, false]));
    }

    #[test]
    fn proxies() {
        let (config, known) =
            config(&["P:/a/b:127.0.0.1:81/new", "P:/x:http://h", "P:x:h", "P:/x"]);
        assert_eq!(known, [true, true, false, false]);
        let [first, second] = &config.proxies[..] else {
            panic!()
        };
        assert_eq!(
            (first.path.len(), first.port, &first.new[..]),
            (2, 81, &b"/new"[..])
        );
        assert_eq!(
            (&second.host[..], second.port, &second.new[..]),
            (&b"h"[..], 80, &b""[..])
        );
    }
}
