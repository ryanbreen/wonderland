//! IPX (RFC 1553, section 3), with the announcements of services and of routes (RFC 1582, section 6).
use super::*;

const SOCKETS: &[(u32, &str)] = &[
    (0x451, "ncp"),
    (0x455, "netbios"),
    (0x456, "diags"),
    (0x553, "nwlink-dgm"),
];

impl Show {
    /// A packet, with what the frame around it is called: Novell used four kinds of them.
    pub(super) fn ipx(&mut self, p: Part<'_>, frame: &str) -> Done {
        self.proto = "ipx";
        if self.opt.ether {
            self.o.s(frame);
        } else {
            if frame.starts_with('(') {
                self.o.s(frame);
            }
            self.o.s("IPX ");
        }
        if p.len < 30 {
            return Err(Cut);
        }
        let size = usize::from(p.u16(2)?);
        self.ipx_address(p, 18)?;
        self.o.s(" > ");
        self.ipx_address(p, 6)?;
        self.o.c(b':');
        if size < 30 {
            say!(self, " [length {size} < 30]");
            return self.invalid();
        }
        if size > p.len {
            say!(self, " [length {size} > {}]", p.len);
            self.invalid_in(p)?;
        }
        let body = p.limit(size).skip(30);
        match p.u16(16)? {
            0x452 => self.ipx_services(body),
            0x453 => self.ipx_routes(body),
            0x85be => {
                self.o.c(b' ');
                self.eigrp(body)
            }
            socket => {
                match name_of(SOCKETS, socket.into()) {
                    Some(name) => say!(self, " ipx-{name}"),
                    None => say!(self, " ipx-#{socket:x}"),
                }
                say!(self, " {}", body.len);
                Ok(())
            }
        }
    }
    fn ipx_node(&mut self, p: Part<'_>, at: usize) -> Done {
        let (net, node) = (p.u32(at)?, p.get(at + 4, 6)?);
        say!(self, "{net:08x}.");
        self.mac(node);
        Ok(())
    }
    fn ipx_address(&mut self, p: Part<'_>, at: usize) -> Done {
        let socket = p.u16(at + 10)?;
        self.ipx_node(p, at)?;
        say!(self, ".{socket:04x}");
        Ok(())
    }

    /// Who is asked for services of a kind, and who offers them.
    fn ipx_services(&mut self, p: Part<'_>) -> Done {
        let operation = p.u16(0)?;
        self.o.s(" ipx-sap-");
        match operation {
            1 | 3 => {
                self.o.s(if operation == 1 { "req" } else { "nearest-req" });
                say!(self, " {:04x}", p.u16(2)?);
                return Ok(());
            }
            2 => self.o.s("resp"),
            4 => self.o.s("nearest-resp"),
            _ => {
                say!(self, "?{operation:x}");
                return Ok(());
            }
        }
        let mut at = 2;
        while at < p.len {
            let kind = p.u16(at)?;
            let name = p.get(at + 2, 48)?;
            let end = name.iter().position(|c| *c == 0).unwrap_or(48);
            say!(self, " {kind:04x} '");
            self.o.text(&name[..end]);
            self.o.s("' addr ");
            self.ipx_node(p, at + 50)?;
            // Its socket, and how far away it is.
            at += 64;
        }
        Ok(())
    }
    /// Networks, with the routers on the way and the time that it takes.
    fn ipx_routes(&mut self, p: Part<'_>) -> Done {
        let operation = p.u16(0)?;
        self.o.s(" ipx-rip-");
        match operation {
            1 => self.o.s("req"),
            2 => self.o.s("resp"),
            _ => {
                say!(self, "?{operation:x}");
                return Ok(());
            }
        }
        for at in (2..p.len).step_by(8) {
            let (net, hops, ticks) = (p.u32(at)?, p.u16(at + 4)?, p.u16(at + 6)?);
            say!(self, " {net:08x}/{hops}.{ticks}");
        }
        Ok(())
    }
}
