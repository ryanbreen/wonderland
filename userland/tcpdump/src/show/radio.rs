//! AODV, the routes of networks without a base station (RFC 3561).
use super::*;

impl Show {
    pub(super) fn aodv(&mut self, p: Part<'_>) -> Done {
        self.proto = "aodv";
        let kind = p.u8(0)?;
        self.o.s(" aodv");
        match kind {
            1 => {
                p.need(24)?;
                let flags = p.u8(1)?;
                say!(self, " rreq {} ", p.len);
                self.marks(flags, b"JRGDU");
                say!(self, " hops {} id 0x{:08x}\n\tdst ", p.u8(3)?, p.u32(4)?);
                self.ip4(p.array(8)?);
                say!(self, " seq {} src ", p.u32(12)?);
                self.ip4(p.array(16)?);
                say!(self, " seq {}", p.u32(20)?);
                self.aodv_more(p.skip(24))
            }
            2 => {
                p.need(20)?;
                say!(self, " rrep {} ", p.len);
                self.marks(p.u8(1)?, b"RA");
                say!(self, " prefix {} hops {}\n\tdst ", p.u8(2)? & 31, p.u8(3)?);
                self.ip4(p.array(4)?);
                say!(self, " dseq {} src ", p.u32(8)?);
                self.ip4(p.array(12)?);
                say!(self, " {} ms", p.u32(16)?);
                self.aodv_more(p.skip(20))
            }
            3 => {
                p.need(4)?;
                let count = p.u8(3)?;
                self.o.s(" rerr ");
                self.marks(p.u8(1)?, b"D");
                say!(self, " [items {count}] [{}]:", p.len);
                for i in 0..usize::from(count) {
                    let host = p.slice(4 + 8 * i, 8);
                    host.need(8)?;
                    self.o.s(" {");
                    self.ip4(host.array(0)?);
                    say!(self, "}}({})", host.u32(4)?);
                }
                Ok(())
            }
            4 => {
                say!(self, " rrep-ack {}", p.len);
                Ok(())
            }
            _ => {
                say!(self, " type {kind} {}", p.len);
                Ok(())
            }
        }
    }
    /// The letter of each bit that is set, from the highest on.
    fn marks(&mut self, flags: u8, letters: &[u8]) {
        for (i, letter) in letters.iter().enumerate() {
            if flags & 0x80 >> i != 0 {
                self.o.b(&[b'[', *letter, b']']);
            }
        }
    }
    /// What can follow (section 9).
    fn aodv_more(&mut self, p: Part<'_>) -> Done {
        if p.len == 0 {
            return Ok(());
        }
        let (kind, size) = (p.u8(0)?, p.u8(1)?);
        self.o.s("\n\text ");
        if kind == 1 && size == 4 {
            say!(self, "HELLO {} ms", p.u32(2)?);
        } else {
            say!(self, "{kind} {size}");
        }
        Ok(())
    }
}
