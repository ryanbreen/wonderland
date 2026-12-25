use bu_holds::{
    escaped,
    net::{Names, Protocol, Socket},
};
use std::{
    io::{self, Write},
    net::IpAddr,
};

pub fn namespace(s: &[u8]) -> io::Result<Option<Protocol>> {
    match s {
        b"file" => Ok(None),
        b"tcp" => Ok(Some(Protocol::Tcp)),
        b"udp" => Ok(Some(Protocol::Udp)),
        _ => Err(io::Error::other("invalid namespace name")),
    }
}

// fuser(1): [local port][,[remote host][,[remote port]]].
pub struct Query {
    protocol: Protocol,
    local: Option<u16>,
    hosts: Vec<IpAddr>,
    remote: Option<u16>,
    /// Whether only IPv6 sockets are wanted, or only IPv4 ones.
    six: Option<bool>,
}
impl Query {
    pub fn parse(
        protocol: Protocol,
        s: &[u8],
        names: &Names,
        six: Option<bool>,
        err: &mut dyn Write,
    ) -> io::Result<Option<Self>> {
        let mut fields = s.split(|&b| b == b',');
        let local = fields.next().unwrap_or_default();
        let host = fields.next().unwrap_or_default();
        let remote = fields.next().unwrap_or_default();
        if fields.next().is_some() || s.is_empty() {
            return Err(io::Error::other("invalid socket specification"));
        }
        let local_port = names.port(protocol, local);
        let remote_port = names.port(protocol, remote);
        for (word, port, side) in [
            (local, local_port, "local"),
            (remote, remote_port, "remote"),
        ] {
            if !word.is_empty() && port.is_none() {
                write!(err, "Cannot resolve {side} port ")?;
                err.write_all(&escaped(word))?;
                writeln!(err, ": Servname not supported for ai_socktype")?;
                return Ok(None);
            }
        }
        let hosts = names.addresses(host);
        if !host.is_empty() && hosts.is_empty() {
            write!(err, "Cannot resolve remote host ")?;
            err.write_all(&escaped(host))?;
            writeln!(err, ": Name or service not known")?;
            return Ok(None);
        }
        Ok(Some(Self {
            protocol,
            local: local_port,
            hosts,
            remote: remote_port,
            six,
        }))
    }
    pub fn matches(&self, socket: &Socket) -> bool {
        let Socket::Inet(s) = socket else {
            return false;
        };
        s.protocol == self.protocol
            && self.six.is_none_or(|six| six == s.local.0.is_ipv6())
            && self.local.is_none_or(|port| port == s.local.1)
            && (self.hosts.is_empty()
                || s.peer
                    .is_some_and(|(addr, _)| self.hosts.contains(&addr.to_canonical())))
            && self
                .remote
                .is_none_or(|port| s.peer.is_some_and(|(_, p)| p == port))
    }
}

/// macOS and FreeBSD give a socket with its descriptor, whatever tables were asked for.
#[test]
fn a_family_leaves_out_the_other() {
    let socket = |local: &str| {
        Socket::Inet(bu_holds::net::Inet {
            protocol: Protocol::Tcp,
            local: (local.parse().unwrap(), 8080),
            peer: None,
            state: 10,
            queues: (0, 0),
        })
    };
    for (six, four_found, six_found) in [
        (None, true, true),
        (Some(false), true, false),
        (Some(true), false, true),
    ] {
        let names = Names::default();
        let query = Query::parse(Protocol::Tcp, b"8080", &names, six, &mut vec![]);
        let query = query.unwrap().unwrap();
        assert_eq!(query.matches(&socket("0.0.0.0")), four_found);
        assert_eq!(query.matches(&socket("::")), six_found);
    }
}
