//! ip l2tp: ip-l2tp(8), tunnels of L2TPv3 (RFC 3931) that no daemon manages, and
//! the Ethernet links in them. The numbers are those of the kernel's published
//! l2tp.h, as a program that includes it prints them.
use crate::args::*;
use crate::kinds::Data;
use crate::Ip;
use crate::Json;
use bu_netcfg::kernel::{Attrs, Message, Netlink, Request, DUMP};
use bu_netcfg::{invalid, refuse, Result};

const HELP: &str = "Usage: ip l2tp show tunnel [tunnel_id ID]
       ip l2tp show session [tunnel_id ID] [session_id ID]
       ip l2tp add tunnel tunnel_id ID peer_tunnel_id ID local ADDRESS
          remote ADDRESS [encap {udp | ip}] [udp_sport PORT udp_dport PORT]
          [udp_csum {on | off}] [udp6_csum_tx {on | off}]
          [udp6_csum_rx {on | off}]
       ip l2tp add session tunnel_id ID session_id ID peer_session_id ID
          [name NAME] [cookie HEX] [peer_cookie HEX]
          [l2spec_type {default | none}] [seq {none | send | recv | both}]
       ip l2tp del tunnel tunnel_id ID
       ip l2tp del session tunnel_id ID session_id ID
";
const FAMILY: &[u8] = b"l2tp";
/// The commands that are for tunnels. Those for sessions have 4 more.
const CREATE: u8 = 1;
const DELETE: u8 = 2;
const GET: u8 = 4;
const SESSIONS: u8 = 4;

const WIRE: u16 = 1;
const ENCAP: u16 = 2;
const HEADER: u16 = 5;
const HEADER_LENGTH: u16 = 6;
const VERSION: u16 = 7;
const NAME: u16 = 8;
const TUNNEL: u16 = 9;
const PEER_TUNNEL: u16 = 10;
const SESSION: u16 = 11;
const PEER_SESSION: u16 = 12;
const CHECKSUM: u16 = 13;
const COOKIE: u16 = 15;
const PEER_COOKIE: u16 = 16;
const RECEIVE_ORDER: u16 = 18;
const SEND_ORDER: u16 = 19;
const WAIT: u16 = 22;
/// This host's address and the other's: IPv4, and IPv6.
const LOCAL: [u16; 2] = [24, 31];
const REMOTE: [u16; 2] = [25, 32];
const PORTS: [u16; 2] = [26, 27];
/// Flags that turn a checksum over IPv6 off.
const PLAIN: [u16; 2] = [33, 34];
/// A session that carries Ethernet frames.
const ETHERNET: u16 = 5;

/// What a command line says of a tunnel or a session.
#[derive(Default)]
struct Settings<'a> {
    tunnel: u32,
    peer_tunnel: u32,
    session: u32,
    peer_session: u32,
    local: Option<Prefix>,
    remote: Option<Prefix>,
    /// Whether packets go in IP without UDP.
    bare: bool,
    ports: [u16; 2],
    checksum: bool,
    plain: [bool; 2],
    name: Option<&'a [u8]>,
    cookie: Vec<u8>,
    peer_cookie: Vec<u8>,
    headless: bool,
    /// Whether packets are numbered, on the way in and out.
    order: [bool; 2],
}
fn cookie(word: &[u8]) -> Result<Vec<u8>> {
    if !matches!(word.len(), 8 | 16) {
        return Err(wrong(word, "cookie must be either 8 or 16 hex digits\n"));
    }
    let bytes = word.chunks(2).map(|p| digits(p, 16).map(|n| n as u8));
    let bytes: Option<Vec<u8>> = bytes.collect();
    bytes.ok_or_else(|| wrong(word, "cookie must be a hex string\n"))
}
impl<'a> Settings<'a> {
    fn read(words: &mut Words<'a>) -> Result<Self> {
        let mut s = Self::default();
        while let Some(key) = words.next() {
            let word = match key {
                b"help" => return Err(refuse(HELP, 255)),
                _ => words.next(),
            };
            let value = || word.ok_or_else(incomplete);
            let id = || {
                let word = value()?;
                number(word).ok_or_else(|| wrong(word, "invalid ID\n"))
            };
            let on = |name: &str| match value()? {
                b"on" => Ok(true),
                b"off" => Ok(false),
                word => Err(wrong(word, &format!("invalid option for {name}\n"))),
            };
            match key {
                b"tunnel_id" => s.tunnel = id()?,
                b"peer_tunnel_id" => s.peer_tunnel = id()?,
                b"session_id" => s.session = id()?,
                b"peer_session_id" => s.peer_session = id()?,
                b"local" | b"remote" => {
                    let end = match value()? {
                        b"any" | b"all" | b"default" => None,
                        word => Some(Prefix::address(word, 0)?),
                    };
                    *if key == b"local" {
                        &mut s.local
                    } else {
                        &mut s.remote
                    } = end
                }
                b"encap" => {
                    let word = value()?;
                    s.bare = match &word.to_ascii_lowercase()[..] {
                        b"ip" => true,
                        b"udp" => false,
                        _ => {
                            let text = b"Unknown tunnel encapsulation \"";
                            return Err(say(&[text, word, b"\""], 255));
                        }
                    }
                }
                b"udp_sport" | b"udp_dport" => {
                    let word = value()?;
                    let n = number(word).and_then(|n| u16::try_from(n).ok());
                    let n = n.ok_or_else(|| wrong(word, "invalid port\n"))?;
                    s.ports[usize::from(key == b"udp_dport")] = n
                }
                b"udp_csum" => s.checksum = on("udp_csum")?,
                b"udp6_csum_tx" => s.plain[0] = !on("udp6_csum_tx")?,
                b"udp6_csum_rx" => s.plain[1] = !on("udp6_csum_rx")?,
                b"name" => s.name = Some(interface(value()?, "\"name\"", LONGEST)?),
                b"cookie" => s.cookie = cookie(value()?)?,
                b"peer_cookie" => s.peer_cookie = cookie(value()?)?,
                b"l2spec_type" => {
                    s.headless = match value()? {
                        b"default" => false,
                        b"none" => true,
                        word => {
                            let text = b"Unknown layer2specific header type \"";
                            return Err(say(&[text, word, b"\""], 255));
                        }
                    }
                }
                b"seq" => {
                    s.order = match value()? {
                        b"none" => [false; 2],
                        b"recv" => [true, false],
                        b"send" => [false, true],
                        b"both" => [true; 2],
                        word => return Err(say(&[b"Unknown seq value \"", word, b"\""], 255)),
                    }
                }
                // The kernel has no such setting any more.
                b"offset" | b"peer_offset" => {
                    value()?;
                    let name = String::from_utf8_lossy(key);
                    bu_sys::eprintln!("Ignoring option \"{name}\"")
                }
                _ => {
                    let text: [&[u8]; 4] = [b"Unknown command: ", key, b"\n", HELP.as_bytes()];
                    return Err(refuse(text.concat(), 255));
                }
            }
        }
        Ok(s)
    }
    /// The number of the tunnel, which every change needs.
    fn tunnel(&self) -> Result<(u16, Vec<u8>)> {
        needed(self.tunnel, "tunnel_id")?;
        Ok((TUNNEL, self.tunnel.to_ne_bytes().into()))
    }
    fn new_tunnel(&self) -> Result<Data> {
        let mut data = vec![self.tunnel()?];
        needed(self.peer_tunnel, "peer_tunnel_id")?;
        let local = self.local.as_ref().ok_or_else(|| required("local"))?;
        let remote = self.remote.as_ref().ok_or_else(|| required("remote"))?;
        if local.family != remote.family {
            let text = b"ip: local and remote need addresses of one family";
            return Err(say(&[text], 1));
        }
        data.push((PEER_TUNNEL, self.peer_tunnel.to_ne_bytes().into()));
        data.push((VERSION, vec![3]));
        data.push((ENCAP, u16::from(self.bare).to_ne_bytes().into()));
        let six = usize::from(local.family == INET6);
        data.push((LOCAL[six], local.bytes.clone()));
        data.push((REMOTE[six], remote.bytes.clone()));
        if self.bare {
            return Ok(data);
        }
        for ((attr, port), name) in PORTS
            .into_iter()
            .zip(self.ports)
            .zip(["udp_sport", "udp_dport"])
        {
            needed(port.into(), name)?;
            data.push((attr, port.to_ne_bytes().into()))
        }
        if self.checksum {
            data.push((CHECKSUM, vec![1]))
        }
        for (attr, _) in PLAIN.into_iter().zip(self.plain).filter(|p| p.1) {
            data.push((attr, vec![]))
        }
        Ok(data)
    }
    fn new_session(&self) -> Result<Data> {
        let mut data = vec![self.tunnel()?];
        needed(self.peer_session, "peer_session_id")?;
        needed(self.session, "session_id")?;
        let (kind, length) = if self.headless { (0, 0) } else { (1, 4) };
        data.extend([
            (PEER_TUNNEL, self.peer_tunnel.to_ne_bytes().to_vec()),
            (SESSION, self.session.to_ne_bytes().to_vec()),
            (PEER_SESSION, self.peer_session.to_ne_bytes().to_vec()),
            (WIRE, ETHERNET.to_ne_bytes().to_vec()),
            (HEADER, vec![kind]),
            (HEADER_LENGTH, vec![length]),
        ]);
        let order = [RECEIVE_ORDER, SEND_ORDER].into_iter().zip(self.order);
        data.extend(order.filter(|o| o.1).map(|o| (o.0, vec![1])));
        for (attr, cookie) in [(COOKIE, &self.cookie), (PEER_COOKIE, &self.peer_cookie)] {
            if !cookie.is_empty() {
                data.push((attr, cookie.clone()))
            }
        }
        data.extend(self.name.map(|name| (NAME, [name, b"\0"].concat())));
        Ok(data)
    }
}
/// A number that must be there. 0 stands for none.
fn needed(n: u32, name: &str) -> Result<()> {
    if n == 0 {
        return Err(required(name));
    }
    Ok(())
}
fn hexadecimal(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Ip<'_> {
    pub fn l2tp(&mut self, mut words: Words) -> Result<()> {
        let usage = || refuse(HELP, 255);
        let command = words.next().ok_or_else(usage)?;
        let step = match whole(command, &["add", "delete", "show", "list", "help"]) {
            b"add" => CREATE,
            b"delete" => DELETE,
            b"show" | b"list" | b"lst" => GET,
            b"help" => return Err(usage()),
            _ => return Err(unknown(command, "l2tp")),
        };
        let sessions = match words.next() {
            Some(b"tunnel") => false,
            Some(b"session") => true,
            Some(word) => {
                let text: [&[u8]; 4] = [b"Unknown command: ", word, b"\n", HELP.as_bytes()];
                return Err(refuse(text.concat(), 255));
            }
            None => return Err(usage()),
        };
        let s = Settings::read(&mut words)?;
        let mut data = match (step, sessions) {
            (CREATE, false) => s.new_tunnel()?,
            (CREATE, true) => s.new_session()?,
            (GET, false) if s.tunnel != 0 => vec![s.tunnel()?],
            (GET, true) if s.tunnel != 0 && s.session != 0 => vec![s.tunnel()?],
            (GET, _) => vec![],
            _ => vec![s.tunnel()?],
        };
        if sessions && step != CREATE && (step == DELETE || !data.is_empty()) {
            needed(s.session, "session_id")?;
            data.push((SESSION, s.session.to_ne_bytes().into()))
        }
        let family = self.generic(FAMILY, "L2TP")?;
        let command = step + if sessions { SESSIONS } else { 0 };
        let flags = if step == GET { DUMP } else { 0 };
        let mut r = Request::new(family, flags, &[command, 1, 0, 0]);
        for (attr, value) in &data {
            r.attr(*attr, value);
        }
        let answer = self.net.ask(Netlink::Generic, r)?.check()?;
        if step != GET {
            return Ok(());
        }
        for m in answer {
            let a = Attrs::parse(m.body.get(4..).ok_or_else(invalid)?)?;
            // The kernel lists them all, whatever it is asked for.
            let other = |wanted: u32, attr| wanted != 0 && a.u32(attr) != Some(wanted);
            if other(s.tunnel, TUNNEL) || sessions && other(s.session, SESSION) {
                continue;
            }
            if sessions {
                self.l2tp_session(&m)?
            } else {
                self.l2tp_tunnel(&m)?
            }
        }
        self.out.close(self.w)
    }
    fn l2tp_tunnel(&mut self, m: &Message) -> Result<()> {
        let a = Attrs::parse(&m.body[4..])?;
        let id = |attr| a.u32(attr).unwrap_or(0);
        let bare = a.u16(ENCAP) == Some(1);
        let encap = if bare { "IP" } else { "UDP" };
        let mut row = self.out.row();
        row.put("tunnel_id", id(TUNNEL));
        row.put("encap", encap);
        row.text(format!("Tunnel {}, encap {encap}\n", id(TUNNEL)));
        let end = |list: [u16; 2]| {
            let bytes = list.into_iter().find_map(|attr| a.get(attr));
            bytes.map(|b| self.address_text(b)).unwrap_or_default()
        };
        let (local, remote) = (end(LOCAL), end(REMOTE));
        row.text([b"  From ", &local[..], b" to ", &remote, b"\n"].concat());
        row.put("local", local);
        row.put("peer", remote);
        row.put("peer_tunnel", id(PEER_TUNNEL));
        row.text(format!("  Peer tunnel {}", id(PEER_TUNNEL)));
        if !bare {
            let [from, to] = PORTS.map(|attr| u32::from(a.u16(attr).unwrap_or(0)));
            row.put("local_port", from);
            row.put("peer_port", to);
            row.text(format!(
                "\n  UDP source / dest ports: {from}/{to}\n  UDP checksum: "
            ));
            if a.get(LOCAL[1]).is_some() {
                let [send, receive] = PLAIN.map(|attr| a.get(attr).is_none());
                row.put("checksum_tx", send);
                row.put("checksum_rx", receive);
                row.text(match (send, receive) {
                    (true, true) => "enabled",
                    (false, false) => "disabled",
                    (true, false) => "tx",
                    (false, true) => "rx",
                })
            } else {
                let on = a.u8(CHECKSUM).is_some_and(|n| n != 0);
                row.put("checksum", on);
                row.text(if on { "enabled" } else { "disabled" })
            }
        }
        self.out.emit(self.w, row)
    }
    fn l2tp_session(&mut self, m: &Message) -> Result<()> {
        let a = Attrs::parse(&m.body[4..])?;
        let mut row = self.out.row();
        let id = |attr| a.u32(attr).unwrap_or(0);
        let (session, tunnel) = (id(SESSION), id(TUNNEL));
        let (peer, peer_tunnel) = (id(PEER_SESSION), id(PEER_TUNNEL));
        row.put("session_id", session);
        row.put("tunnel_id", tunnel);
        row.put("peer_session_id", peer);
        row.put("peer_tunnel_id", peer_tunnel);
        row.text(format!("Session {session} in tunnel {tunnel}\n"));
        row.text(format!("  Peer session {peer}, tunnel {peer_tunnel}\n"));
        if let Some(name) = a.text(NAME) {
            row.put("interface", name);
            row.text([b"  interface name: ", name, b"\n"].concat())
        }
        row.text("  offset 0, peer offset 0\n");
        for (attr, key, name) in [
            (COOKIE, "cookie", "cookie"),
            (PEER_COOKIE, "peer_cookie", "peer cookie"),
        ] {
            if let Some(b) = a.get(attr).filter(|b| !b.is_empty()) {
                let text = hexadecimal(b);
                row.text(format!("  {name} {text}"));
                row.put(key, text)
            }
        }
        let wait = a
            .get(WAIT)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u64::from_ne_bytes);
        if wait != 0 {
            row.text(format!("  reorder timeout: {wait}"));
            row.put("reorder_timeout", wait)
        }
        let on = |attr| a.u8(attr).is_some_and(|n| n != 0);
        let order = [
            (SEND_ORDER, "send", "send_seq"),
            (RECEIVE_ORDER, "recv", "recv_seq"),
        ];
        if order.iter().any(|o| on(o.0)) {
            row.text("\n  sequence numbering:");
            for (_, name, key) in order.into_iter().filter(|o| on(o.0)) {
                row.text(format!(" {name}"));
                row.put(key, Json::Null)
            }
        }
        self.out.emit(self.w, row)
    }
}

/// The two ports are in this host's order here, unlike those of other
/// tunnels.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tunnel_needs_both_ends() {
        let read = |text: &str| {
            let list: Vec<&[u8]> = text.split(' ').map(str::as_bytes).collect();
            Settings::read(&mut Words(&list))?.new_tunnel()
        };
        let both = "tunnel_id 1 peer_tunnel_id 2 local 127.0.0.1";
        assert_eq!(
            read(&format!("{both} remote 127.0.0.2 encap ip"))
                .unwrap()
                .len(),
            6
        );
        for bad in [
            both.to_owned(),
            format!("{both} remote 127.0.0.2"),
            format!("{both} remote ::1 encap ip"),
            format!("{both} remote 127.0.0.2 udp_sport 5 udp_dport 0"),
        ] {
            assert!(read(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_cookie_has_four_or_eight_bytes() {
        assert_eq!(cookie(b"01020304").unwrap(), [1, 2, 3, 4]);
        assert!(cookie(b"0102").is_err() && cookie(b"0102030z").is_err());
    }
}
