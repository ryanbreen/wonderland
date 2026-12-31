//! ip mptcp: ip-mptcp(8), the addresses that connections of Multipath TCP (RFC
//! 8684) may use besides their first. The numbers are those of the kernel's
//! published mptcp_pm.h, as a program that includes it prints them.
use crate::args::*;
use crate::kinds::Data;
use crate::link::Link;
use crate::monitor::Watch;
use crate::Ip;
use bu_netcfg::kernel::{Attrs, Message, Netlink, Request, DUMP};
use bu_netcfg::{invalid, refuse, Result};

const HELP: &str = "Usage: ip mptcp endpoint [show [id NUMBER]]
       ip mptcp endpoint add ADDRESS [id NUMBER] [dev NAME] [port PORT]
          [signal] [subflow] [backup] [fullmesh]
       ip mptcp endpoint change {id NUMBER | ADDRESS [port PORT]} CHANGE...
       ip mptcp endpoint delete id NUMBER [ADDRESS]
       ip mptcp endpoint flush
       ip mptcp limits [show]
       ip mptcp limits set [subflows NUMBER] [add_addr_accepted NUMBER]
       ip mptcp monitor

  CHANGE  backup | nobackup | fullmesh | nofullmesh
";
const FAMILY: &[u8] = b"mptcp_pm";
const EVENTS: &[u8] = b"mptcp_pm_events";
const ADD: u8 = 1;
const DELETE: u8 = 2;
const GET: u8 = 3;
const FLUSH: u8 = 4;
const SET_LIMITS: u8 = 5;
const GET_LIMITS: u8 = 6;
const SET_FLAGS: u8 = 7;
/// The attribute that holds an endpoint, and those inside it.
const ENDPOINT: u16 = 1;
const ID: u16 = 2;
const PORT: u16 = 5;
const FLAGS: u16 = 6;
const DEVICE: u16 = 7;
/// The two limits.
const ACCEPTED: u16 = 2;
const SUBFLOWS: u16 = 3;

const SIGNAL: u32 = 1;
const BACKUP: u32 = 4;
const FULLMESH: u32 = 8;
const BITS: [(u32, &str); 5] = [
    (SIGNAL, "signal"),
    (2, "subflow"),
    (BACKUP, "backup"),
    (FULLMESH, "fullmesh"),
    (16, "implicit"),
];

/// What a command line says of an endpoint.
#[derive(Default)]
struct Endpoint {
    id: Option<u8>,
    address: Option<Prefix>,
    port: u16,
    device: Option<u32>,
    flags: u32,
    /// Whether a flag is taken away. A change says so also when no flag is left.
    cleared: bool,
}
impl Endpoint {
    fn read(ip: &mut Ip, words: &mut Words) -> Result<Self> {
        let mut e = Self::default();
        while let Some(key) = words.next() {
            if let Some((bit, _)) = BITS.iter().find(|b| b.1.as_bytes() == key) {
                e.flags |= bit;
                continue;
            }
            match key {
                b"nobackup" | b"nofullmesh" => {
                    e.flags &= !if key == b"nobackup" { BACKUP } else { FULLMESH };
                    e.cleared = true
                }
                b"id" => {
                    let word = words.value()?;
                    let n = number(word).and_then(|n| u8::try_from(n).ok());
                    e.id = Some(n.ok_or_else(|| wrong(word, "invalid ID\n"))?)
                }
                b"port" => {
                    let word = words.value()?;
                    let n = number(word).and_then(|n| u16::try_from(n).ok());
                    e.port = n.ok_or_else(|| wrong(word, "expected port"))?
                }
                b"dev" => {
                    let word = words.value()?;
                    let missing = || wrong(word, "device does not exist\n");
                    e.device = Some(Link::parse(&ip.find(word)?.ok_or_else(missing)?)?.index)
                }
                _ => {
                    let word = if key == b"address" {
                        words.value()?
                    } else {
                        key
                    };
                    let address = Prefix::address(word, 0)?;
                    if e.address.is_some() {
                        return Err(garbage("ADDRESS", word));
                    }
                    e.address = Some(address)
                }
            }
        }
        Ok(e)
    }
    fn attributes(&self, command: u8) -> Data {
        let mut data: Data = vec![];
        data.extend(self.id.map(|n| (ID, vec![n])));
        if self.flags != 0 || self.cleared && command == SET_FLAGS {
            data.push((FLAGS, self.flags.to_ne_bytes().into()))
        }
        data.extend(self.device.map(|n| (DEVICE, n.to_ne_bytes().to_vec())));
        if self.port != 0 {
            data.push((PORT, self.port.to_ne_bytes().into()))
        }
        if let Some(a) = &self.address {
            data.push((1, u16::from(a.family).to_ne_bytes().into()));
            data.push((if a.family == INET { 3 } else { 4 }, a.bytes.clone()))
        }
        data
    }
}

impl Ip<'_> {
    pub fn mptcp(&mut self, mut words: Words) -> Result<()> {
        let usage = || refuse(HELP, 255);
        let object = words.next().ok_or_else(usage)?;
        let command = words.next();
        let command = command.unwrap_or(b"show");
        match whole(object, &["help", "endpoint", "limits", "monitor"]) {
            b"help" => Err(usage()),
            b"endpoint" => match whole(command, &["add", "delete", "change", "show", "flush"]) {
                b"show" => self.endpoints(&mut words),
                b"flush" if words.peek().is_none() => self.mptcp_change(FLUSH, vec![]),
                b"flush" => Err(usage()),
                b"add" => {
                    let e = Endpoint::read(self, &mut words)?;
                    if e.address.is_none() {
                        return Err(required("ADDRESS"));
                    }
                    if e.id == Some(0) {
                        return Err(wrong(b"ID", "cannot be 0\n"));
                    }
                    if e.port != 0 && e.flags & SIGNAL == 0 {
                        return Err(wrong(b"port", "flags must have signal when using port"));
                    }
                    if e.flags & SIGNAL != 0 && e.flags & FULLMESH != 0 {
                        let why = "flags mustn't have both signal and fullmesh";
                        return Err(wrong(b"signal", why));
                    }
                    self.endpoint_change(ADD, &e)
                }
                b"delete" => {
                    let e = Endpoint::read(self, &mut words)?;
                    match (e.id, e.address.is_some()) {
                        (None, _) => Err(required("ID")),
                        (Some(0), false) => {
                            let why = "address is needed for deleting id 0 address\n";
                            Err(wrong(b"ID", why))
                        }
                        (Some(1..), true) => {
                            Err(wrong(b"ADDRESS", "invalid for non-zero id address\n"))
                        }
                        _ => self.endpoint_change(DELETE, &e),
                    }
                }
                b"change" => {
                    let e = Endpoint::read(self, &mut words)?;
                    let other = |b: &&(u32, &str)| e.flags & b.0 & !(BACKUP | FULLMESH) != 0;
                    if let Some((_, name)) = BITS.iter().find(other) {
                        let why = "invalid flags, backup and fullmesh only";
                        return Err(wrong(name.as_bytes(), why));
                    }
                    if e.id.is_some() && e.port != 0 {
                        return Err(wrong(b"port", "port can't be used with id"));
                    }
                    if e.id.is_none() && e.address.is_none() {
                        return Err(required("ID"));
                    }
                    self.endpoint_change(SET_FLAGS, &e)
                }
                _ => Err(unknown(command, "mptcp")),
            },
            b"limits" => match whole(command, &["set", "show"]) {
                b"set" => {
                    let mut data: Data = vec![];
                    while let Some(key) = words.next() {
                        let (attr, name) = match key {
                            b"subflows" | b"subflow" => (SUBFLOWS, "subflows"),
                            b"add_addr_accepted" => (ACCEPTED, "add_addr_accepted"),
                            _ => return Err(wrong(key, "unknown limit")),
                        };
                        let n = words.number(&format!("invalid {name}\n"))?;
                        data.push((attr, n.to_ne_bytes().into()))
                    }
                    self.mptcp_change(SET_LIMITS, data)
                }
                b"show" => self.mptcp_limits(),
                _ => Err(unknown(command, "mptcp")),
            },
            b"monitor" => self.mptcp_monitor(),
            _ => Err(unknown(object, "mptcp")),
        }
    }
    fn mptcp_family(&mut self) -> Result<u16> {
        self.generic(FAMILY, "Multipath TCP")
    }
    fn mptcp_change(&mut self, command: u8, data: Data) -> Result<()> {
        let mut r = Request::new(self.mptcp_family()?, 0, &[command, 1, 0, 0]);
        for (attr, value) in data {
            r.attr(attr, &value);
        }
        self.net.ask(Netlink::Generic, r)?.check().map(drop)
    }
    fn endpoint_request(&mut self, command: u8, e: &Endpoint) -> Result<Request> {
        let mut r = Request::new(self.mptcp_family()?, 0, &[command, 1, 0, 0]);
        r.nest(ENDPOINT, true, |r| {
            for (attr, value) in e.attributes(command) {
                r.attr(attr, &value);
            }
        });
        Ok(r)
    }
    fn endpoint_change(&mut self, command: u8, e: &Endpoint) -> Result<()> {
        let r = self.endpoint_request(command, e)?;
        self.net.ask(Netlink::Generic, r)?.check().map(drop)
    }

    fn endpoints(&mut self, words: &mut Words) -> Result<()> {
        let e = Endpoint::read(self, words)?;
        let r = match e.id {
            Some(_) => {
                let only = Endpoint {
                    id: e.id,
                    ..Endpoint::default()
                };
                self.endpoint_request(GET, &only)?
            }
            None => Request::new(self.mptcp_family()?, DUMP, &[GET, 1, 0, 0]),
        };
        for m in self.net.ask(Netlink::Generic, r)?.check()? {
            self.endpoint_row(&m)?
        }
        self.out.close(self.w)
    }
    fn endpoint_row(&mut self, m: &Message) -> Result<()> {
        let a = Attrs::parse(m.body.get(4..).ok_or_else(invalid)?)?.nest(ENDPOINT)?;
        let mut row = self.out.row();
        if let Some(address) = a.get(3).or_else(|| a.get(4)) {
            let text = self.address_text(address);
            row.put("address", &text[..]);
            row.paint(Self::paint(address), &text);
            row.text(" ")
        }
        if let Some(n) = a.u16(PORT) {
            row.number("port", "port", n.into())
        }
        if let Some(n) = a.u8(ID) {
            row.number("id", "id", n.into())
        }
        let flags = a.u32(FLAGS).unwrap_or(0);
        for (_, name) in BITS.iter().filter(|b| flags & b.0 != 0) {
            row.put(name, true);
            row.text(format!("{name} "))
        }
        let known = BITS.iter().fold(0, |all, b| all | b.0);
        if flags & !known != 0 {
            let text = format!("{:x}", flags & !known);
            row.word("rawflags", "rawflags", text.as_bytes())
        }
        if let Some(n) = a.u32(DEVICE).filter(|&n| n != 0) {
            let name = self.link_name(n)?;
            row.word("dev", "dev", &name)
        }
        self.out.emit(self.w, row)
    }
    fn mptcp_limits(&mut self) -> Result<()> {
        let r = Request::new(self.mptcp_family()?, 0, &[GET_LIMITS, 1, 0, 0]);
        for m in self.net.ask(Netlink::Generic, r)?.check()? {
            let a = Attrs::parse(m.body.get(4..).ok_or_else(invalid)?)?;
            let mut row = self.out.row();
            for (attr, name) in [(ACCEPTED, "add_addr_accepted"), (SUBFLOWS, "subflows")] {
                if let Some(n) = a.u32(attr) {
                    row.number(name, name, n)
                }
            }
            self.out.emit(self.w, row)?
        }
        self.out.close(self.w)
    }

    /// Print each connection and subflow as it comes and goes.
    fn mptcp_monitor(&mut self) -> Result<()> {
        self.out.json = false;
        self.mptcp_family()?;
        let group = self.net.group(FAMILY, EVENTS)?;
        let group = group.ok_or_else(|| say(&[b"ip: this kernel tells no events of MPTCP"], 1))?;
        let watch = Watch::plain(false, self.opt.time.map(|_| self.zone()));
        let mut events = self.net.listen(Netlink::Generic, &[group])?;
        self.w.flush()?;
        loop {
            let list = match events.next() {
                Ok(Some(list)) => list,
                Ok(None) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::OutOfMemory => {
                    bu_sys::eprintln!("ip: some messages were lost: they came too fast");
                    continue;
                }
                Err(e) => return Err(e),
            };
            for m in &list {
                let line = [self.lead(&watch, "")?, self.mptcp_event(m)?].concat();
                self.w.write_all(&line)?
            }
            self.w.flush()?
        }
    }
    /// The line of one event: its name, and what it says of the connection.
    fn mptcp_event(&self, m: &Message) -> Result<Vec<u8>> {
        let a = Attrs::parse(m.body.get(4..).ok_or_else(invalid)?)?;
        let name = match m.body[0] {
            1 => "CREATED",
            2 => "ESTABLISHED",
            3 => "CLOSED",
            6 => "ANNOUNCED",
            7 => "REMOVED",
            10 => "SF_ESTABLISHED",
            11 => "SF_CLOSED",
            13 => "SF_PRIO",
            15 => "LISTENER_CREATED",
            16 => "LISTENER_CLOSED",
            other => return Ok(format!("[UNKNOWN {other}]\n").into_bytes()),
        };
        let mut line = format!("[{name:>16}]");
        if let Some(token) = a.u32(1) {
            line.push_str(&format!(" token={token:08x}"))
        }
        let mut field = |key: &str, n: Option<u32>| {
            if let Some(n) = n {
                line.push_str(&format!(" {key}={n}"))
            }
        };
        field("remid", a.u8(4).map(u32::from));
        field("locid", a.u8(3).map(u32::from));
        for (attr, key) in [(5, "saddr4"), (6, "saddr6"), (7, "daddr4"), (8, "daddr6")] {
            if let Some(end) = a.get(attr).and_then(address) {
                line.push_str(&format!(" {key}={}", bu_inet::presentation(end)))
            }
        }
        let port = |attr| a.get(attr).map(crate::kinds::port_number);
        let mut field = |key: &str, n: Option<u32>| {
            if let Some(n) = n {
                line.push_str(&format!(" {key}={n}"))
            }
        };
        field("sport", port(9));
        field("dport", port(10));
        field("backup", a.u8(11).map(u32::from));
        field("error", a.u8(12).map(u32::from));
        field("timeout", a.u32(14));
        field("ifindex", a.u32(15));
        field("reset_reason", a.u32(16));
        if let Some(n) = a.u32(17) {
            line.push_str(&format!(" reset_flags={n:#x}"))
        }
        line.push('\n');
        Ok(line.into())
    }
}
