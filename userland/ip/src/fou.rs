//! ip fou: ip-fou(8), the UDP ports at which this host takes other protocols in
//! UDP, with a header of Generic UDP Encapsulation or without one. The numbers
//! are those of the kernel's published fou.h, as a program that includes it
//! prints them.
use crate::args::*;
use crate::kinds::Data;
use crate::link::Link;
use crate::route::transport;
use crate::Ip;
use crate::Json;
use bu_netcfg::kernel::{Attrs, Message, Netlink, Request, DUMP};
use bu_netcfg::{invalid, refuse, Result};

const HELP: &str = "Usage: ip fou [show]
       ip fou add port PORT {ipproto PROTOCOL | gue} [local ADDRESS]
          [peer ADDRESS peer_port PORT] [dev NAME]
       ip fou del port PORT [local ADDRESS] [peer ADDRESS peer_port PORT]
          [dev NAME]
";
const FAMILY: &[u8] = b"fou";
const ADD: u8 = 1;
const DELETE: u8 = 2;
const GET: u8 = 3;

const PORT: u16 = 1;
const ADDRESSES: u16 = 2;
const PROTOCOL: u16 = 3;
const TYPE: u16 = 4;
/// This host's address and the peer's: IPv4, and IPv6.
const LOCAL: [u16; 2] = [6, 7];
const PEER: [u16; 2] = [8, 9];
const PEER_PORT: u16 = 10;
const DEVICE: u16 = 11;
/// The two types: with no header, and with GUE's.
const DIRECT: u8 = 1;
const GUE: u8 = 2;

fn port(word: &[u8]) -> Result<Vec<u8>> {
    let n = number(word).and_then(|n| u16::try_from(n).ok());
    let n = n
        .filter(|&n| n != 0)
        .ok_or_else(|| wrong(word, "invalid port"))?;
    Ok(n.to_be_bytes().into())
}
fn protocol(word: &[u8]) -> Option<u8> {
    match word {
        b"ipip" | b"ipencap" => Some(4),
        b"ipv6" => Some(41),
        b"gre" => Some(47),
        b"esp" => Some(50),
        b"ah" => Some(51),
        _ => transport(word).filter(|&n| n != 0),
    }
}

impl Ip<'_> {
    pub fn fou(&mut self, mut words: Words) -> Result<()> {
        let usage = || refuse(HELP, 255);
        let command = words.next().ok_or_else(usage)?;
        match whole(command, &["add", "delete", "help", "show"]) {
            b"add" => self.fou_change(ADD, words),
            b"delete" => self.fou_change(DELETE, words),
            b"show" if words.peek().is_none() => self.fou_show(),
            b"help" | b"show" => Err(usage()),
            _ => Err(unknown(command, "fou")),
        }
    }
    fn fou_change(&mut self, command: u8, mut words: Words) -> Result<()> {
        let family = if self.opt.family == INET6 {
            INET6
        } else {
            INET
        };
        let six = usize::from(family == INET6);
        let (mut at, mut inside, mut gue) = (None, None, false);
        // The address of this host, that of the peer, the peer's port, and
        // the device, in the order of the message.
        let mut rest: [Option<(u16, Vec<u8>)>; 4] = Default::default();
        while let Some(key) = words.next() {
            match key {
                b"port" => at = Some(port(words.value()?)?),
                b"ipproto" => {
                    let word = words.value()?;
                    let n = protocol(word);
                    inside = Some(n.ok_or_else(|| wrong(word, "invalid ipproto"))?)
                }
                b"gue" => gue = true,
                b"local" => {
                    let bytes = Prefix::address(words.value()?, family)?.bytes;
                    rest[0] = Some((LOCAL[six], bytes))
                }
                b"peer" => {
                    let bytes = Prefix::address(words.value()?, family)?.bytes;
                    rest[1] = Some((PEER[six], bytes))
                }
                b"peer_port" => rest[2] = Some((PEER_PORT, port(words.value()?)?)),
                b"dev" => {
                    let found = self.find(words.value()?)?;
                    let found = found.ok_or_else(|| say(&[b"fou: unknown device name"], 1))?;
                    let index = Link::parse(&found)?.index;
                    rest[3] = Some((DEVICE, index.to_ne_bytes().into()))
                }
                _ => {
                    let text: [&[u8]; 4] =
                        [b"fou: unknown command \"", key, b"\"?\n", HELP.as_bytes()];
                    return Err(refuse(text.concat(), 255));
                }
            }
        }
        let refused = |text: &str| Err(say(&[b"fou: ", text.as_bytes()], 1));
        let Some(at) = at else {
            return refused("missing port");
        };
        if gue && inside.is_some() {
            return refused("cannot set ipproto and gue");
        }
        if command == ADD && !gue && inside.is_none() {
            return refused("must set ipproto or gue");
        }
        if rest[1].is_some() != rest[2].is_some() {
            return refused("both peer and peer port must be set");
        }
        let kind = if gue { GUE } else { DIRECT };
        let mut data: Data = vec![(PORT, at), (TYPE, vec![kind]), (ADDRESSES, vec![family])];
        data.extend(inside.map(|n| (PROTOCOL, vec![n])));
        data.extend(rest.into_iter().flatten());
        let id = self.generic(FAMILY, "FOU ports")?;
        let mut r = Request::new(id, 0, &[command, 1, 0, 0]);
        for (attr, value) in data {
            r.attr(attr, &value);
        }
        self.net.ask(Netlink::Generic, r)?.check().map(drop)
    }
    fn fou_show(&mut self) -> Result<()> {
        let id = self.generic(FAMILY, "FOU ports")?;
        let r = Request::new(id, DUMP, &[GET, 1, 0, 0]);
        for m in self.net.ask(Netlink::Generic, r)?.check()? {
            self.fou_row(&m)?
        }
        self.out.close(self.w)
    }
    fn fou_row(&mut self, m: &Message) -> Result<()> {
        let a = Attrs::parse(m.body.get(4..).ok_or_else(invalid)?)?;
        let port = |attr| {
            a.get(attr)
                .map(crate::kinds::port_number)
                .filter(|&n| n != 0)
        };
        let mut row = self.out.row();
        let mut words = vec![];
        if let Some(n) = port(PORT) {
            row.put("port", n);
            words.push(format!("port {n}").into_bytes())
        }
        if a.u8(TYPE) == Some(GUE) {
            row.put("gue", Json::Null);
            words.push(b"gue".into())
        } else if let Some(n) = a.u8(PROTOCOL).filter(|&n| n != 0) {
            row.put("ipproto", u32::from(n));
            words.push(format!("ipproto {n}").into_bytes())
        }
        let six = a.u8(ADDRESSES) == Some(INET6);
        row.put("family", if six { "inet6" } else { "inet" });
        if six {
            words.push(b"-6".into())
        }
        for (list, name) in [(LOCAL, "local"), (PEER, "peer")] {
            // An address of zeros is any one.
            let bytes = a.get(list[usize::from(six)]);
            if let Some(b) = bytes.filter(|b| b.iter().any(|&b| b != 0)) {
                let text = self.address_text(b);
                words.push([name.as_bytes(), b" ", &text].concat());
                row.put(name, text)
            }
        }
        if let Some(n) = port(PEER_PORT) {
            row.put("peer_port", n);
            words.push(format!("peer_port {n}").into_bytes())
        }
        if let Some(n) = a.u32(DEVICE).filter(|&n| n != 0) {
            let name = self.link_name(n)?;
            words.push([b"dev ", &name[..]].concat());
            row.put("dev", name)
        }
        row.text(words.join(&b' '));
        self.out.emit(self.w, row)
    }
}
