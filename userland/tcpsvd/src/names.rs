//! Host names for -h: /etc/hosts, then the name servers.
use bu_sys::os_string;
use std::{ffi::OsString, net::IpAddr, time::Duration};

const PTR: u16 = 12;

/// A name that goes into the environment, and maybe from there into a shell,
/// may only have the characters of a host name.
fn plausible(name: &[u8]) -> bool {
    !name.is_empty()
        && name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

/// The first name that a hosts file gives an address.
fn listed(hosts: &[u8], ip: IpAddr) -> Option<Vec<u8>> {
    hosts.split(|&b| b == b'\n').find_map(|line| {
        let mut fields = bu_inet::fields(line);
        let found = fields.next().and_then(bu_inet::parse_ip)?;
        (found == ip).then(|| fields.next())?.map(<[u8]>::to_vec)
    })
}

pub fn host(ip: IpAddr) -> Option<OsString> {
    let hosts = bu_inet::config("/etc/hosts").unwrap_or_default();
    let name = listed(&hosts, ip).or_else(|| {
        let resolver = bu_dns::Resolver::load(53);
        let query = bu_dns::reverse(ip);
        resolver.servers.iter().find_map(|&server| {
            let client = bu_dns::Client {
                server,
                timeout: Duration::from_secs(3),
                tcp: false,
                edns: false,
            };
            let answer = client.ask(&query, PTR, true).ok()?;
            let record = answer.records.into_iter().find(|r| r.ty == PTR)?;
            Some(
                record
                    .data
                    .strip_suffix(b".")
                    .unwrap_or(&record.data)
                    .to_vec(),
            )
        })
    });
    name.filter(|name| plausible(name)).map(os_string)
}

#[test]
fn the_hosts_file_comes_first() {
    let hosts = b"# 127.0.0.1 no\n127.0.0.1 localhost me\n::1 six\n";
    let name = |ip: &str| listed(hosts, ip.parse().unwrap());
    assert_eq!(name("127.0.0.1").unwrap(), b"localhost");
    assert_eq!(name("::1").unwrap(), b"six");
    assert_eq!(name("127.0.0.2"), None);
    assert!(plausible(b"a-b.example") && !plausible(b"$(id)") && !plausible(b""));
}
