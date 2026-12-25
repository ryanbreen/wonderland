//! File and DNS lookups from getent(1). Keys and names are byte strings.
#![forbid(unsafe_code)]
use bu_opt::{Arg::*, Spec};
use std::{
    ffi::OsString,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const DATABASES: &[&str] = &[
    "passwd",
    "group",
    "shadow",
    "gshadow",
    "hosts",
    "services",
    "protocols",
    "networks",
    "ethers",
];
const HINT: &str = "Try \x60getent --help' or \x60getent --usage' for more information.";
fn number(s: &[u8]) -> Option<u32> {
    if !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}
fn mac(s: &[u8]) -> Option<[u8; 6]> {
    let mut addr = [0; 6];
    let mut parts = s.split(|b| *b == b':');
    for byte in &mut addr {
        let part = parts.next()?;
        if part.len() > 2 || !part.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        *byte = u8::from_str_radix(std::str::from_utf8(part).ok()?, 16).ok()?;
    }
    parts.next().is_none().then_some(addr)
}
fn network(s: &[u8]) -> Option<Ipv4Addr> {
    let mut bytes = [0; 4];
    for (i, p) in s.split(|b| *b == b'.').enumerate() {
        *bytes.get_mut(i)? = number(p)?.try_into().ok()?;
    }
    Some(bytes.into())
}

fn print_record(
    db: &str,
    line: &[u8],
    key: Option<&[u8]>,
    out: &mut impl Write,
) -> io::Result<bool> {
    if line.is_empty() || line.starts_with(b"#") {
        return Ok(false);
    }
    let count = match db {
        "passwd" => 7,
        "group" | "gshadow" => 4,
        "shadow" => 9,
        _ => 0,
    };
    if count > 0 {
        let parts: Vec<_> = line.split(|b| *b == b':').collect();
        if parts.len() != count || parts[0].is_empty() {
            return Ok(false);
        }
        let ids = matches!(db, "passwd" | "group");
        if ids && (number(parts[2]).is_none() || db == "passwd" && number(parts[3]).is_none()) {
            return Ok(false);
        }
        if let Some(k) = key {
            let found = match (ids, number(k)) {
                (true, Some(n)) => number(parts[2]) == Some(n),
                _ => k == parts[0],
            };
            if !found {
                return Ok(false);
            }
        }
        out.write_all(line)?;
    } else {
        let fields: Vec<_> = bu_inet::fields(line).collect();
        let [a, b, aliases @ ..] = fields.as_slice() else {
            return Ok(false);
        };
        let (a, b) = (*a, *b);
        let mut first = a.to_vec();
        let mut second = b.to_vec();
        let matches_name = |k: &[u8]| a == k || aliases.contains(&k);
        let found = match db {
            "ethers" => {
                let Some(addr) = mac(a) else { return Ok(false) };
                first = addr.map(|v| format!("{v:x}")).join(":").into_bytes();
                key.is_some_and(|k| mac(k).map_or_else(|| k.eq_ignore_ascii_case(b), |v| v == addr))
            }
            "services" => {
                let mut parts = b.splitn(2, |b| *b == b'/');
                let Some(port) = parts.next().and_then(number).filter(|p| *p <= 65535) else {
                    return Ok(false);
                };
                let Some(proto) = parts.next() else {
                    return Ok(false);
                };
                key.is_none_or(|k| {
                    let mut parts = k.splitn(2, |b| *b == b'/');
                    let name = parts.next().unwrap();
                    parts.next().is_none_or(|p| p == proto)
                        && number(name).map_or_else(|| matches_name(name), |n| n == port)
                })
            }
            "protocols" => number(b).is_some_and(|n| {
                key.is_none_or(|k| number(k).map_or_else(|| matches_name(k), |v| v == n))
            }),
            "networks" => {
                let Some(net) = network(b) else {
                    return Ok(false);
                };
                second = net.to_string().into_bytes();
                key.is_none_or(|k| network(k).map_or_else(|| matches_name(k), |v| v == net))
            }
            _ => false,
        };
        if !found {
            return Ok(false);
        }
        let width: usize = match db {
            "ethers" => 0,
            _ => 22,
        };
        out.write_all(&first)?;
        out.write_all(&[b' '; 22][..width.saturating_sub(first.len()).max(1)])?;
        out.write_all(&second)?;
        for alias in aliases {
            out.write_all(b" ")?;
            out.write_all(alias)?;
        }
    }
    out.write_all(b"\n")?;
    Ok(true)
}
/// One line of the hosts file: an address, a name, and its aliases.
struct Host<'a> {
    ip: IpAddr,
    names: Vec<&'a [u8]>,
}
impl<'a> Host<'a> {
    fn read(line: &'a [u8]) -> Option<Self> {
        let mut fields = bu_inet::fields(line);
        let ip = bu_inet::parse_ip(fields.next()?)?;
        let names: Vec<_> = fields.collect();
        (!names.is_empty()).then_some(Self { ip, names })
    }
    /// The IPv4 address that the line gives. The original takes ::1 for
    /// 127.0.0.1 where only an IPv4 address will do.
    fn v4(&self) -> Option<Ipv4Addr> {
        match self.ip {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(Ipv6Addr::LOCALHOST) => Some(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) => ip.to_ipv4_mapped(),
        }
    }
    fn is(&self, key: IpAddr) -> bool {
        match (key, self.ip) {
            (IpAddr::V4(key), _) => self.v4() == Some(key),
            (IpAddr::V6(key), IpAddr::V4(ip)) => key == ip.to_ipv6_mapped(),
            (key, ip) => key == ip,
        }
    }
}

fn print_host(ip: IpAddr, names: &[&[u8]], out: &mut impl Write) -> io::Result<()> {
    write!(out, "{:<15}", ip.to_string())?;
    for name in names {
        out.write_all(b" ")?;
        out.write_all(name)?;
    }
    out.write_all(b"\n")
}

/// Every host that has an IPv4 address. The original lists no other.
fn all_hosts(data: &[u8], out: &mut impl Write) -> io::Result<()> {
    for host in data.split(|b| *b == b'\n').filter_map(Host::read) {
        if let Some(ip) = host.v4() {
            print_host(ip.into(), &host.names, out)?;
        }
    }
    Ok(())
}

/// An IPv4 address with fewer than four parts, or with leading zeros, which is
/// a name for itself. A whole address has its name looked up.
fn numbers(key: &[u8]) -> Option<Ipv4Addr> {
    let written = key.iter().all(|b| b.is_ascii_digit() || *b == b'.');
    if !written || bu_inet::parse_ip(key).is_some() {
        return None;
    }
    bu_inet::inet_aton(key)
}

fn file_host(data: &[u8], key: &[u8], out: &mut impl Write) -> io::Result<bool> {
    let mut hosts = data.split(|b| *b == b'\n').filter_map(Host::read);
    if let Some(ip) = bu_inet::parse_ip(key) {
        let Some(host) = hosts.find(|h| h.is(ip)) else {
            return Ok(false);
        };
        print_host(ip, &host.names, out)?;
        return Ok(true);
    }
    // A name answers with its IPv6 addresses, or else with its IPv4 ones.
    let (mut found, v4): (Vec<_>, Vec<_>) = hosts
        .filter(|h| h.names.iter().any(|name| name.eq_ignore_ascii_case(key)))
        .partition(|h| h.ip.is_ipv6());
    if found.is_empty() {
        found = v4;
    }
    let Some((first, rest)) = found.split_first() else {
        return Ok(false);
    };
    // Each address gets the names of all the lines: the first line's, and
    // then the aliases of each later one with its own name behind them.
    let mut names = first.names.clone();
    for host in rest {
        names.extend(&host.names[1..]);
        if host.names[0] != names[0] {
            names.push(host.names[0]);
        }
    }
    for host in &found {
        print_host(host.ip, &names, out)?;
    }
    Ok(true)
}

fn lookup(db: &str, data: &[u8], keys: &[&[u8]], out: &mut impl Write) -> io::Result<u8> {
    lookup_with_dns(db, data, keys, out, &bu_dns::Resolver::default())
}
fn dns_host(
    key: &[u8],
    resolver: &bu_dns::Resolver,
    out: &mut impl Write,
) -> io::Result<bool> {
    let servers = &resolver.servers;
    let Some(&server) = servers.first() else {
        return Ok(false);
    };
    let mut client = bu_dns::Client {
        server,
        timeout: std::time::Duration::from_secs(resolver.timeout.unwrap_or(5).clamp(1, 30)),
        tcp: false,
        edns: false,
    };
    let attempts = resolver.attempts.unwrap_or(2).min(5);
    let ip = bu_inet::parse_ip(key);
    let name = ip.map(bu_dns::reverse).unwrap_or_else(|| key.to_vec());
    let types: &[u16] = if ip.is_some() { &[12] } else { &[28, 1] };
    for &ty in types {
        let Ok(reply) = client.ask_servers(attempts, servers, &name, ty, true) else {
            continue;
        };
        if reply.flags & 15 != 0 {
            continue;
        }
        let mut found = false;
        let mut owner = name.strip_suffix(b".").unwrap_or(&name);
        for record in reply.records.iter().filter(|r| r.section == 0) {
            if !record
                .name
                .strip_suffix(b".")
                .unwrap_or(&record.name)
                .eq_ignore_ascii_case(owner)
            {
                continue;
            }
            let value = record.data.strip_suffix(b".").unwrap_or(&record.data);
            if record.ty == 5 {
                owner = value;
            } else if record.ty == ty {
                let (address, host) = match ip {
                    Some(ip) => (Some(ip), value),
                    None => (bu_inet::parse_ip(value), owner),
                };
                if let Some(address) = address {
                    print_host(address, &[host], out)?;
                    found = true;
                }
            }
        }
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

fn lookup_with_dns(
    db: &str,
    data: &[u8],
    keys: &[&[u8]],
    out: &mut impl Write,
    resolver: &bu_dns::Resolver,
) -> io::Result<u8> {
    let lines = data.split(|b| *b == 10);
    if keys.is_empty() {
        if db == "hosts" {
            all_hosts(data, out)?;
            return Ok(0);
        }
        for line in lines {
            print_record(db, line, None, out)?;
        }
        return Ok(0);
    }
    let mut status = 0;
    for &key in keys {
        let mut found = false;
        if db == "hosts" {
            found = match numbers(key) {
                Some(ip) => print_host(ip.into(), &[key], out).map(|()| true)?,
                None => file_host(data, key, out)? || dns_host(key, resolver, out)?,
            };
        } else {
            for line in lines.clone() {
                if print_record(db, line, Some(key), out)? {
                    found = true;
                    break;
                }
            }
        }
        if !found {
            status = 2
        }
    }
    Ok(status)
}
/// The accounts or the groups of macOS, which keeps few of them in the file, as
/// the file would have them: the one that a key asks for, or all. An account can
/// have more names there than the one it is listed with.
fn directory(db: &str, key: Option<&[u8]>) -> Vec<u8> {
    use bu_sys::accounts::{self, Group, User};
    let user = |user: User| {
        let ids = format!(":*:{}:{}:", user.uid, user.gid);
        [&user.name, ids.as_bytes(), &user.gecos, b":", &user.home, b":", &user.shell, b"\n"].concat()
    };
    let group = |group: Group| {
        let id = format!(":*:{}:", group.gid);
        [&group.name[..], id.as_bytes(), &group.members.join(&b','), b"\n"].concat()
    };
    let one = |key: &[u8]| match (db, number(key)) {
        ("passwd", None) => accounts::user(key).map(user),
        ("passwd", Some(id)) => accounts::user_by_id(id).map(user),
        (_, None) => accounts::group(key).map(group),
        (_, Some(id)) => accounts::group_by_id(id).map(group),
    };
    match (key, db) {
        (Some(key), _) => one(key).unwrap_or_default(),
        (None, "passwd") => accounts::users().into_iter().map(user).collect::<Vec<_>>().concat(),
        (None, _) => accounts::groups().into_iter().map(group).collect::<Vec<_>>().concat(),
    }
}
/// The answer of the directory service for each key.
fn ask_directory(db: &str, keys: &[&[u8]], out: &mut impl Write) -> io::Result<u8> {
    let mut status = 0;
    for &key in keys {
        let found = directory(db, Some(key));
        if !print_record(db, found.strip_suffix(b"\n").unwrap_or(&found), None, out)? {
            status = 2;
        }
    }
    Ok(status)
}

fn run(args: &[OsString], etc: &std::path::Path, out: &mut impl Write) -> io::Result<u8> {
    let opts = bu_opt::getopt_native(
        &[
            Spec::new("service", Some('s'), Required),
            Spec::new("no-idn", Some('i'), Flag),
            Spec::new("help", Some('?'), Flag),
            Spec::new("usage", None, Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        args,
    );
    let opts = match opts {
        Ok(o) => o,
        Err(msg) => {
            bu_sys::messages().write_all(b"getent: ")?;
            bu_sys::messages().write_all(msg.as_bytes())?;
            bu_sys::eprintln!("\n{HINT}");
            return Ok(1);
        }
    };
    let mut service = None;
    for o in opts.options {
        match o.name {
            "version" => {
                bu_sys::println!(
                    "{}",
                    bu_diag::version_line("getent", env!("CARGO_PKG_VERSION"))
                );
                return Ok(0);
            }
            "help" | "usage" => {
                bu_sys::println!("Usage: getent [-i] [-s [DATABASE:]SERVICE] DATABASE [KEY ...]\nPrint records in file or key order. Names are read literally.\nDatabases: {}",DATABASES.join(" "));
                return Ok(0);
            }
            "service" => {
                let value = o.value.unwrap().as_bytes();
                let mut p = value.splitn(2, |b| *b == b':');
                let name = p.next().unwrap();
                match p.next() {
                    None => service = Some(name),
                    Some(s) if opts.operands.first().is_some_and(|d| d.as_bytes() == name) => {
                        service = Some(s)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let Some((db, keys)) = opts.operands.split_first() else {
        bu_sys::eprintln!("getent: wrong number of arguments\n{HINT}");
        return Ok(1);
    };
    let Some(db) = db.to_str().filter(|s| DATABASES.contains(s)) else {
        bu_sys::messages().write_all(b"Unknown database: ")?;
        bu_sys::messages().write_all(db.as_bytes())?;
        bu_sys::eprintln!();
        bu_sys::println!("{HINT}");
        return Ok(1);
    };
    if db == "ethers" && keys.is_empty() {
        bu_sys::eprintln!("Enumeration not supported on ethers");
        return Ok(3);
    }
    let keys: Vec<_> = keys.iter().map(|s| s.as_bytes()).collect();
    let listed = service.is_none() && cfg!(target_os = "macos") && matches!(db, "passwd" | "group");
    if listed && !keys.is_empty() {
        return ask_directory(db, &keys, out);
    }
    let data = match service {
        None if listed => directory(db, None),
        None | Some(b"files") => std::fs::read(etc.join(db)).unwrap_or_default(),
        Some(_) => Vec::new(),
    };
    if db == "hosts" && !keys.is_empty() && service.is_none_or(|s| s == b"dns") {
        let resolver = bu_dns::Resolver::load(53);
        lookup_with_dns(db, &data, &keys, out, &resolver)
    } else {
        lookup(db, &data, &keys, out)
    }
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    ExitCode::from(
        run(
            &argv.skip(1).collect::<Vec<_>>(),
            std::path::Path::new("/etc"),
            &mut bu_sys::stdout(),
        )
        .unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The directory service of macOS knows root by a second name as well.
    #[cfg(target_os = "macos")]
    #[test]
    fn another_name_of_an_account() {
        let mut out = Vec::new();
        let status = ask_directory("passwd", &[b"BUILTIN\\Local System", b"no such user"], &mut out);
        assert_eq!(status.unwrap(), 2);
        assert!(out.starts_with(b"root:*:0:0:") && out.ends_with(b"\n"), "{}", out.escape_ascii());
    }
    #[test]
    fn hosts_misses_use_address_and_pointer_queries() {
        use std::net::{Ipv4Addr, UdpSocket};
        let ip = Ipv4Addr::LOCALHOST;
        let socket = UdpSocket::bind((ip, 0)).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let server = socket.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            for ty in [28, 1, 12] {
                let mut packet = [0; 512];
                let (len, addr) = socket.recv_from(&mut packet).unwrap();
                assert_eq!(packet[len - 3], ty);
                let mut response = packet[..len].to_vec();
                response[2] = 0x81;
                if ty != 28 {
                    response[7] = 1;
                    response.extend([192, 12, 0, ty, 0, 1, 0, 0, 0, 1, 0, 4]);
                    response.extend(if ty == 1 {
                        ip.octets()
                    } else {
                        [2, b'n', b's', 0]
                    });
                }
                socket.send_to(&response, addr).unwrap();
            }
        });
        let mut out = Vec::new();
        let addr = ip.to_string();
        let resolver = bu_dns::Resolver { servers: vec![server], ..Default::default() };
        assert_eq!(
            lookup_with_dns("hosts", b"", &[b"ns", addr.as_bytes()], &mut out, &resolver).unwrap(),
            0
        );
        peer.join().unwrap();
        assert_eq!(out, format!("{addr:<16}ns\n").repeat(2).as_bytes());
    }
    #[test]
    fn database_specific_keys_and_aliases() {
        for (db, row, key, expected) in [
            ("group", "staff:x:25:a,b", "25", "staff:x:25:a,b\n"),
            ("shadow", "u:!:1:0:3:2:::", "u", "u:!:1:0:3:2:::\n"),
            ("gshadow", "g:!:a:b", "g", "g:!:a:b\n"),
            (
                "services",
                "demo 5/udp alias # unused",
                "alias/udp",
                "demo                  5/udp alias\n",
            ),
            (
                "protocols",
                "tcp 6 TCP",
                "6",
                "tcp                   6 TCP\n",
            ),
            ("ethers", "00:01:02:03:04:05 n", "n", "0:1:2:3:4:5 n\n"),
        ] {
            let mut out = Vec::new();
            assert_eq!(
                lookup(db, row.as_bytes(), &[key.as_bytes()], &mut out).unwrap(),
                0
            );
            assert_eq!(out, expected.as_bytes());
        }
        let address = std::net::Ipv4Addr::LOCALHOST;
        let mut out = Vec::new();
        let row = format!("{address} n alias");
        assert_eq!(
            lookup("hosts", row.as_bytes(), &[b"ALIAS"], &mut out).unwrap(),
            0
        );
        assert_eq!(out, format!("{address:<16}n alias\n").as_bytes());
        out.clear();
        let row = format!("net {address} alias");
        assert_eq!(
            lookup(
                "networks",
                row.as_bytes(),
                &[address.to_string().as_bytes()],
                &mut out
            )
            .unwrap(),
            0
        );
        assert_eq!(
            out,
            format!("net                   {address} alias\n").as_bytes()
        );
    }
    #[test]
    fn host_addresses_stop_at_the_first_line_and_names_collect_all() {
        let data = b"127.0.0.1 localhost\n127.0.0.2 a\n127.0.0.1 other\n127.0.0.3 a\n";
        let mut out = Vec::new();
        assert_eq!(lookup("hosts", data, &[b"127.0.0.1"], &mut out).unwrap(), 0);
        assert_eq!(out, b"127.0.0.1       localhost\n");
        out.clear();
        assert_eq!(lookup("hosts", data, &[b"a"], &mut out).unwrap(), 0);
        assert_eq!(out, b"127.0.0.2       a\n127.0.0.3       a\n");
    }
    #[test]
    fn short_addresses_are_their_own_names() {
        let data = b"127.0.0.1 localhost\n";
        for (key, status, expected) in [
            ("127.1", 0, "127.0.0.1       127.1\n"),
            ("0177.0.0.1", 0, "127.0.0.1       0177.0.0.1\n"),
            ("127.0.0.1", 0, "127.0.0.1       localhost\n"),
            ("127.1.", 2, ""),
            ("0x7f.1", 2, ""),
        ] {
            let mut out = Vec::new();
            let found = lookup("hosts", data, &[key.as_bytes()], &mut out).unwrap();
            assert_eq!((found, &out[..]), (status, expected.as_bytes()), "{key}");
        }
    }
    /// The original's answers for these files in the Debian 13 image.
    #[test]
    fn host_names_prefer_ipv6_and_join_the_names_of_their_lines() {
        for (data, key, expected) in [
            (
                "127.0.0.1 localhost\n::1 localhost ip6-localhost\n",
                "localhost",
                "::1             localhost ip6-localhost\n",
            ),
            (
                "127.0.0.1 a b\n::1 a c\n10.0.0.1 a d\nfe80::2 a e\n",
                "a",
                "::1             a c e\nfe80::2         a c e\n",
            ),
            (
                "10.0.0.1 A.b x X\n10.0.0.2 x A.b\n10.0.0.2 z x\n",
                "X",
                "10.0.0.1        A.b x X A.b x x z\n\
                 10.0.0.2        A.b x X A.b x x z\n\
                 10.0.0.2        A.b x X A.b x x z\n",
            ),
            (
                "10.0.0.1 a\n::1 c\n127.0.0.1 d\n",
                "127.0.0.1",
                "127.0.0.1       c\n",
            ),
            (
                "10.0.0.1 a\n::1 c\n127.0.0.1 d\n",
                "::ffff:127.0.0.1",
                "::ffff:127.0.0.1 d\n",
            ),
        ] {
            let mut out = Vec::new();
            let status = lookup("hosts", data.as_bytes(), &[key.as_bytes()], &mut out).unwrap();
            assert_eq!(
                (status, String::from_utf8(out).unwrap()),
                (0, expected.into())
            );
        }
        let mut out = Vec::new();
        let data = b"10.0.0.1 a\nfe80::2 b\n::1 c d\n::ffff:1.2.3.4 e\n";
        lookup("hosts", data, &[], &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "10.0.0.1        a\n127.0.0.1       c d\n1.2.3.4         e\n"
        );
    }
    #[test]
    fn keys_in_order_including_misses_and_raw_bytes() {
        let mut out = Vec::new();
        let data = b"n\xff:x:3:4::/:/\nother:x:2:4::/:/\n";
        assert_eq!(
            lookup("passwd", data, &[b"2", b"absent", b"n\xff"], &mut out).unwrap(),
            2
        );
        assert_eq!(out, b"other:x:2:4::/:/\nn\xff:x:3:4::/:/\n");
    }
}

#[cfg(test)]
#[path = "../suite/records.rs"]
mod records;
