//! NetFlow, versions 1, 5, and 6, as Cisco's "NetFlow Services Solutions Guide" describes their records.
use super::*;

impl Show {
    pub(super) fn netflow(&mut self, p: Part<'_>) -> Done {
        self.proto = "cnfp";
        p.need(4)?;
        let version = p.u16(0)?;
        say!(self, "NetFlow v{version}");
        let (head, size) = match version {
            1 => (16, 52),
            5 => (24, 48),
            6 => (24, 52),
            _ => return Ok(()),
        };
        let count = p.u16(2)?;
        let up = p.u32(4)?;
        say!(self, ", {}.{:03} uptime", up / 1000, up % 1000);
        say!(self, ", {}.{:09}", p.u32(8)?, p.u32(12)?);
        if version > 1 {
            say!(self, ", #{}", p.u32(16)?);
        }
        say!(self, ", {count} recs");
        for i in 0..usize::from(count) {
            self.netflow_record(version, p.slice(head + i * size, size))?;
        }
        Ok(())
    }
    fn netflow_record(&mut self, version: u16, p: Part<'_>) -> Done {
        p.need(p.len.max(1))?;
        let [first, last] = [p.u32(24)?, p.u32(28)?];
        say!(self, "\n  started {}.{:03}", first / 1000, first % 1000);
        say!(self, ", last {}.{:03}\n    ", last / 1000, last % 1000);
        let old = version == 1;
        for (i, arrow) in ["", " > "].into_iter().enumerate() {
            self.o.s(arrow);
            self.ip4(p.array(4 * i)?);
            if !old {
                // How long the part of the network is, and the system that it belongs to.
                say!(self, "/{}:{}", p.u8(44 + i)?, p.u16(40 + 2 * i)?);
            }
            say!(self, ":{}", p.u16(32 + 2 * i)?);
        }
        self.o.s(" >> ");
        self.ip4(p.array(8)?);
        self.o.s("\n    ");
        let (kind, flags, service) = if old { (38, 40, 39) } else { (38, 37, 39) };
        let kind = p.u8(kind)?;
        match name_of(names::PROTOCOL_NAMES, kind.into()) {
            Some(name) if self.opt.numeric == 0 => self.o.s(name),
            _ => self.o.dec(kind),
        }
        self.o.c(b' ');
        // TCP's flags: the end, the start, reset, push, and what is acknowledged or urgent.
        let flags = if kind == 6 { p.u8(flags)? } else { 0 };
        for (bit, letter) in [(1, b'F'), (2, b'S'), (4, b'R'), (8, b'P'), (16, b'A'), (32, b'U')] {
            if flags & bit != 0 {
                self.o.c(letter);
            }
        }
        if flags & 63 != 0 {
            self.o.c(b' ');
        }
        say!(self, "tos {}, {} ({} octets) ", p.u8(service)?, p.u32(16)?, p.u32(20)?);
        if version == 6 {
            say!(self, "({}<>{} encaps)", p.u8(46)?, p.u8(47)?);
        }
        Ok(())
    }
}
