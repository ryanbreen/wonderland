//! AppleTalk, by Inside AppleTalk (second edition): datagrams (DDP) on Ethernet, on LocalTalk, and in UDP, the
//! resolution of their addresses, and the messages of the name binding (NBP) and transaction (ATP) protocols.
use super::*;

/// The sockets whose use is fixed. Name binding's is called after the names information socket.
const SOCKETS: &[(u32, &str)] = &[(1, "rtmp"), (2, "nis"), (4, "echo"), (6, "zip")];

/// Whether a port is one of a socket's: those that anyone may take, and both ranges that the fixed ones have had.
pub(super) fn port_of_socket(port: u16) -> bool {
    matches!(port, 200..=327 | 768..=895 | 16512..=16639)
}

/// A network, a node, and a socket.
type Address = (u16, u8, u8);

impl Show {
    /// A datagram on Ethernet.
    pub(super) fn ethertalk(&mut self, p: Part<'_>) -> Done {
        self.proto = "atalk";
        if self.opt.verbose > 0 {
            self.o.s("et1 ");
        }
        if !self.opt.ether {
            self.o.s("AT ");
        }
        self.ddp(p, ":  ")
    }
    /// A datagram in UDP, with the header of LocalTalk in front. `false` if it is no long one.
    pub(super) fn kip(&mut self, p: Part<'_>) -> Done<bool> {
        if p.d.get(2) != Some(&2) {
            return Ok(false);
        }
        self.proto = "atalk";
        if self.opt.verbose > 0 {
            self.o.s("kip ");
        }
        self.ddp(p.skip(3), ": ").map(|()| true)
    }
    /// A frame of LocalTalk: who gets it, who sends it, and what it is.
    pub(super) fn localtalk(&mut self, p: Part<'_>) -> Done<usize> {
        self.proto = "llap";
        if p.len < 3 {
            self.missing("llap", p.len);
            return Ok(p.d.len());
        }
        let (to, from, kind) = (p.u8(0)?, p.u8(1)?, p.u8(2)?);
        let body = p.skip(3);
        match kind {
            1 if body.len < 5 => self.missing("sddp", body.len),
            1 => {
                let size = usize::from(body.u16(0)? & 0x3ff);
                let (to, from) = ((0, to, body.u8(2)?), (0, from, body.u8(3)?));
                self.datagram(body, 5, size, (from, to), body.u8(4)?, ": ")?;
            }
            2 => self.ddp(body, ": ")?,
            _ => say!(self, "{from} > {to} at-lap#{kind} {}", body.len),
        }
        Ok(3)
    }
    fn missing(&mut self, what: &str, len: usize) {
        say!(self, " [|{what} {len}]");
    }

    /// A datagram with the long header, which names both networks.
    fn ddp(&mut self, p: Part<'_>, end: &str) -> Done {
        if p.len < 13 {
            self.missing("ddp", p.len);
            return Ok(());
        }
        let size = usize::from(p.u16(0)? & 0x3ff);
        let to = (p.u16(4)?, p.u8(8)?, p.u8(10)?);
        let from = (p.u16(6)?, p.u8(9)?, p.u8(11)?);
        self.datagram(p, 13, size, (from, to), p.u8(12)?, end)
    }
    /// What a datagram of `size` bytes has behind the `header` first ones.
    fn datagram(
        &mut self,
        p: Part<'_>,
        header: usize,
        size: usize,
        (from, to): (Address, Address),
        kind: u8,
        end: &str,
    ) -> Done {
        self.appletalk_address(from);
        self.o.s(" > ");
        self.appletalk_address(to);
        self.o.s(end);
        // Ethernet may have filled the frame up behind it.
        let body = if size < header || size > p.len {
            say!(self, "[length {size}] (invalid)");
            self.o.c(b' ');
            p.skip(header)
        } else {
            p.limit(size).skip(header)
        };
        match kind {
            1 => say!(self, "at-rtmp {}", body.len),
            2 => return self.nbp(body, from),
            3 => return self.atp(body),
            4 => say!(self, "at-echo {}", body.len),
            5 => say!(self, "at-rtmpReq {}", body.len),
            22 => say!(self, "at-IP {}", body.len),
            23 => say!(self, "at-ARP {}", body.len),
            75 => say!(self, "at-KLAP {}", body.len),
            88 => return self.eigrp(body),
            _ => say!(self, "at-#{kind} {}", body.len),
        }
        Ok(())
    }

    /// A network, and a node of it unless it is all of them.
    fn appletalk_node(&mut self, net: u16, node: u8) {
        say!(self, "{net}");
        if node != 255 {
            say!(self, ".{node}");
        }
    }
    fn appletalk_address(&mut self, (net, node, socket): Address) {
        self.appletalk_node(net, node);
        self.o.c(b'.');
        self.appletalk_socket(socket);
    }
    fn appletalk_socket(&mut self, socket: u8) {
        match name_of(SOCKETS, socket.into()).filter(|_| self.opt.numeric == 0) {
            Some(name) => self.o.s(name),
            None => self.o.dec(socket),
        }
    }

    /// Names and where they are.
    fn nbp(&mut self, p: Part<'_>, from: Address) -> Done {
        if p.len < 7 {
            say!(self, "truncated-nbp {}", p.len);
            return Ok(());
        }
        let (first, id) = (p.u8(0)?, p.u8(1)?);
        let count = first & 15;
        let mut at = 2;
        match first >> 4 {
            kind @ (1 | 2) => {
                self.o.s(if kind == 1 { "nbp-brRq" } else { "nbp-lkup" });
                say!(self, " {id}:");
                let (address, number) = self.nbp_name(p, &mut at)?;
                if count != 1 {
                    say!(self, " [ntup={count}]");
                }
                if number != 0 {
                    say!(self, " [enum={number}]");
                }
                // Whom to answer is who asks, unless a router passed the question on.
                if address != from {
                    self.o.s(" [addr=");
                    self.appletalk_address(address);
                    self.o.c(b']');
                }
            }
            3 => {
                say!(self, "nbp-reply {id}:");
                for _ in 0..count {
                    let (address, number) = self.nbp_name(p, &mut at)?;
                    if number != 1 {
                        say!(self, "({number})");
                    }
                    if address.2 != from.2 {
                        self.o.c(b' ');
                        self.appletalk_socket(address.2);
                    }
                    if (address.0, address.1) != (from.0, from.1) {
                        self.o.s(" [addr=");
                        self.appletalk_node(address.0, address.1);
                        self.o.c(b']');
                    }
                }
            }
            _ => say!(self, "nbp-0x{first:x}  {id} ({})", p.len - 2),
        }
        Ok(())
    }
    /// An object, its type, and its zone. Its address and its number among the names there are the answer.
    fn nbp_name(&mut self, p: Part<'_>, at: &mut usize) -> Done<(Address, u8)> {
        let address = (p.u16(*at)?, p.u8(*at + 2)?, p.u8(*at + 3)?);
        let number = p.u8(*at + 4)?;
        *at += 5;
        self.o.c(b' ');
        for before in *b"\":@" {
            let size = usize::from(p.u8(*at)?);
            let name = p.get(*at + 1, size)?;
            *at += 1 + size;
            self.o.c(before);
            self.o.text(name);
            if size > 32 {
                say!(self, "[len={size}] (invalid)");
            }
        }
        self.o.c(b'"');
        Ok((address, number))
    }

    /// A question that has up to eight packets as its answer.
    fn atp(&mut self, p: Part<'_>) -> Done {
        if p.len < 8 {
            self.o.s("[|atalk]");
            return Ok(());
        }
        let (first, which) = (p.u8(0)?, p.u8(1)?);
        let (id, user) = (p.u16(2)?, p.u32(4)?);
        let size = p.len - 8;
        let (once, end, status) = (
            (first & 0x20 != 0, "XO"),
            (first & 0x10 != 0, "EOM"),
            (first & 8 != 0, "STS"),
        );
        match first >> 6 {
            1 => {
                self.o.s(if once.0 { "atp-req  " } else { "atp-req* " });
                self.atp_wanted(id, which, size);
                self.atp_flags(" [", &[end, status]);
            }
            2 => {
                self.o.s(if end.0 { "atp-resp*" } else { "atp-resp " });
                say!(self, "{id}:{which} ({size})");
                self.atp_flags(" [", &[once, status]);
            }
            3 => {
                self.o.s("atp-rel  ");
                self.atp_wanted(id, which, size);
                self.atp_flags("[", &[once, end, status]);
            }
            _ => say!(self, "atp-0x{first:x}  {id} ({size})"),
        }
        if user != 0 {
            say!(self, " 0x{user:x}");
        }
        Ok(())
    }
    /// The packets of the answer that are asked for, a bit for each, and the size of data that should not be there.
    fn atp_wanted(&mut self, id: u16, which: u8, size: usize) {
        say!(self, "{id}<");
        if which & which.wrapping_add(1) == 0 {
            // All up to the last one.
            self.o.c(b'0');
            if which > 1 {
                say!(self, "-{}", which.count_ones() - 1);
            }
        } else {
            let mut before = "";
            for bit in 0..8 {
                if which & 1 << bit != 0 {
                    say!(self, "{before}{bit}");
                    before = ",";
                }
            }
        }
        self.o.c(b'>');
        if size > 0 {
            say!(self, " [len={size}]");
        }
    }
    fn atp_flags(&mut self, before: &str, flags: &[(bool, &str)]) {
        let set: Vec<&str> = flags.iter().filter(|f| f.0).map(|f| f.1).collect();
        if !set.is_empty() {
            say!(self, "{before}{}]", set.join(","));
        }
    }

    /// The resolution of AppleTalk's addresses.
    pub(super) fn aarp(&mut self, p: Part<'_>) -> Done {
        self.proto = "aarp";
        self.o.s("aarp ");
        if p.len < 28 {
            return Err(Cut);
        }
        let (hardware, protocol) = (p.u16(0)?, p.u16(2)?);
        let (sizes, kind) = ((p.u8(4)?, p.u8(5)?), p.u16(6)?);
        // Each address has a byte for nothing in front.
        let from = (p.u16(15)?, p.u8(17)?);
        let to = (p.u16(25)?, p.u8(27)?);
        match ((hardware, protocol, sizes), kind) {
            ((1, 0x809b, (6, 4)), 1 | 3) => {
                self.o.s(if kind == 1 { "who-has " } else { "probe " });
                self.appletalk_node(to.0, to.1);
                self.o.s(" tell ");
                self.appletalk_node(from.0, from.1);
            }
            ((1, 0x809b, (6, 4)), 2) => {
                self.o.s("reply ");
                self.appletalk_node(from.0, from.1);
                self.o.s(" is-at ");
                self.mac(p.get(8, 6)?);
            }
            _ => say!(
                self,
                "len {} op {kind} htype {hardware} ptype 0x{protocol:x} halen {} palen {}",
                p.len,
                sizes.0,
                sizes.1
            ),
        }
        Ok(())
    }
}
