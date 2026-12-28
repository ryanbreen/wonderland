//! Domain names: questions to name servers and the replies to them, for the
//! commands that look names up. `Client` serves those that want an answer and
//! no more.
#![forbid(unsafe_code)]
pub mod ask;
pub mod host;
pub mod names;
pub mod nslookup;
pub mod talk;
pub mod text;
pub mod wire;

pub use bu_inet::Resolver;
use std::{
    io,
    net::{IpAddr, SocketAddr},
    time::Duration,
};
type Result<T> = io::Result<T>;
pub fn now() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
}
fn malformed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid DNS message")
}
pub fn reverse(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(a) => {
            let [a, b, c, d] = a.octets();
            format!("{d}.{c}.{b}.{a}.in-addr.arpa.")
        }
        IpAddr::V6(a) => format!("{:032x}", a.to_bits())
            .chars()
            .rev()
            .flat_map(|c| [c, '.'])
            .chain("ip6.arpa.".chars())
            .collect(),
    }
    .into_bytes()
}
fn bare(n: &[u8]) -> &[u8] {
    n.strip_suffix(b".").unwrap_or(n)
}
/// A question. Its name comes as labels.
fn question(id: u16, name: &[u8], ty: u16, class: u16, rd: bool) -> Vec<u8> {
    let mut q = id.to_be_bytes().to_vec();
    q.extend([rd.into(), 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    q.extend(name);
    q.extend(ty.to_be_bytes());
    q.extend(class.to_be_bytes());
    q
}
/// The SOA record that a client has, of which only the serial number counts
/// (RFC 1995). Its name is the question's.
pub fn held(class: u16, serial: u32) -> Vec<u8> {
    let mut r = vec![0xc0, 12];
    r.extend(wire::SOA.to_be_bytes());
    r.extend(class.to_be_bytes());
    r.extend([0, 0, 0, 0, 0, 22, 0, 0]);
    r.extend(serial.to_be_bytes());
    r.extend([0; 16]);
    r
}
pub fn query(id: u16, name: &[u8], ty: u16, rd: bool, edns: bool) -> Result<Vec<u8>> {
    let name = wire::name(name, &[0]).map_err(|_| malformed())?;
    let mut q = question(id, &name, ty, 1, rd);
    if edns {
        q[11] = 1;
        q.extend([0, 0, 41, 4, 208, 0, 0, 0, 0, 0, 0])
    }
    Ok(q)
}
/// A record with its name and its data as text.
#[derive(Debug)]
pub struct Record {
    pub name: Vec<u8>,
    pub ty: u16,
    pub ttl: u32,
    pub data: Vec<u8>,
    pub section: u8,
}
#[derive(Debug)]
pub struct Message {
    pub flags: u16,
    pub records: Vec<Record>,
}
/// The reply to a question, when that is what the bytes are.
pub fn decode(b: &[u8], id: u16, name: &[u8], ty: u16) -> Result<Message> {
    let m = wire::Message::read(b);
    let name = wire::name(name, &[0]).map_err(|_| malformed())?;
    let answers =
        |q: &wire::Question| q.name.eq_ignore_ascii_case(&name) && (q.ty, q.class) == (ty, 1);
    let reply = m.id == id && m.flags & 0xf800 == 0x8000;
    let mut all = m.sections.iter().flatten();
    if !reply
        || m.broken.is_some()
        || !matches!(&m.questions[..], [q] if answers(q))
        || all.any(|r| r.class != 1)
    {
        return Err(malformed());
    }
    let style = text::Style::default();
    let layout = text::Layout {
        style: &style,
        split: Some(0),
        short: true,
    };
    let sections = m.sections.iter().zip(0..);
    let records = sections.flat_map(|(records, section)| records.iter().map(move |r| (r, section)));
    let records = records.map(|(r, section)| Record {
        name: wire::name_text(&r.name).into_bytes(),
        ty: r.ty,
        ttl: r.ttl,
        data: text::rdata(r, &layout).into_bytes(),
        section,
    });
    Ok(Message {
        flags: m.flags,
        records: records.collect(),
    })
}
pub struct Client {
    pub server: SocketAddr,
    pub timeout: Duration,
    pub tcp: bool,
    pub edns: bool,
    /// Have the server say with the AD flag whether it checked the signatures (RFC 6840
    /// section 5.7).
    pub signed: bool,
}
impl Client {
    /// Ask the servers in turn, each of them `attempts` times.
    pub fn ask_servers(
        &mut self,
        attempts: u32,
        servers: &[SocketAddr],
        name: &[u8],
        ty: u16,
        rd: bool,
    ) -> Result<Message> {
        let mut last = io::Error::other("no delegation");
        for _ in 0..attempts {
            for &server in servers {
                self.server = server;
                match self.ask(name, ty, rd) {
                    Ok(m) => return Ok(m),
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => return Err(e),
                    Err(e) => last = e,
                }
            }
        }
        if servers.is_empty() {
            return Err(last);
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, last))
    }
    pub fn ask(&self, name: &[u8], ty: u16, rd: bool) -> Result<Message> {
        use std::hash::{BuildHasher, RandomState};
        let id = RandomState::new().hash_one((name, ty)) as u16;
        let mut q = query(id, name, ty, rd, self.edns)?;
        if self.signed {
            q[3] |= 0x20;
        }
        let timeout = Some(self.timeout);
        if !self.tcp {
            let sock = bu_inet::udp_to(self.server, timeout)?;
            sock.send(&q)?;
            let mut buf = vec![0; 65535];
            let n = sock.recv(&mut buf)?;
            if n < 12 || buf[..2] != q[..2] || buf[2] & 0x80 == 0 {
                return Err(malformed());
            }
            if buf[2] & 2 == 0 {
                return decode(&buf[..n], id, name, ty);
            }
        }
        let mut s = talk::Stream(bu_inet::connect(self.server, timeout)?);
        s.send(&q)?;
        decode(&s.message()?, id, name, ty)
    }
}
/// Whether a name has the letters of a host's name, and is no address. Whoever
/// has the address chooses the name, and could make it say `10.0.0.1:22->*`.
fn plain(name: &[u8]) -> bool {
    let fits = |b: &u8| b.is_ascii_alphanumeric() || b"-_.".contains(b);
    name.iter().all(fits) && bu_inet::parse_ip(name).is_none()
}
/// The name of an address, if it has one that is known and printable.
pub fn name_of(ip: IpAddr, timeout: Duration) -> Option<Vec<u8>> {
    find_name(ip, timeout).ok().flatten()
}
/// The name of an address: /etc/hosts's, or the one its PTR record gives. Each
/// name server gets one question until one can tell. It is an error if none
/// can. A name that is not printable is none, and neither is one from a name
/// server that could pass for something else, see `plain`.
pub fn find_name(ip: IpAddr, timeout: Duration) -> Result<Option<Vec<u8>>> {
    let name = match bu_inet::hosts_name(ip) {
        Some(name) => Some(name),
        None => {
            let question = reverse(ip);
            let mut servers = Resolver::load(53).servers.into_iter();
            let answer = servers.find_map(|server| {
                let client = Client {
                    server,
                    timeout,
                    tcp: false,
                    edns: false,
                    signed: false,
                };
                // No error (0), or no such name (3).
                let reply = client.ask(&question, 12, true).ok();
                reply.filter(|reply| matches!(reply.flags & 15, 0 | 3))
            });
            let answer = answer.ok_or_else(|| io::Error::other("no name server can tell"))?;
            let mut records = answer.records.into_iter();
            records
                .find(|record| record.section == 0 && record.ty == 12)
                .map(|record| bare(&record.data).to_vec())
                .filter(|name| plain(name))
        }
    };
    Ok(name.filter(|name| !name.is_empty() && name.iter().all(u8::is_ascii_graphic)))
}
