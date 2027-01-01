//! Sound and pictures in real time: RTP, and RTCP for its reports (RFC 3550).
use super::*;

const SECOND: f64 = 65536.;

impl Show {
    pub(super) fn rtp(&mut self, p: Part<'_>) -> Done {
        self.proto = "rtp";
        self.o.s("udp/rtp");
        if p.len < 12 {
            say!(self, ", length {} < 12", p.len);
            return Ok(());
        }
        p.need(12)?;
        let first = p.u32(0)?;
        let (version, extended) = (first >> 30, first & 0x1000_0000 != 0);
        // The first version had eight bytes less in front.
        let old = version == 1;
        if old {
            self.o.s("v1");
        }
        say!(self, " {} c{} ", p.len - if old { 8 } else { 12 }, first >> 16 & 127);
        self.o.s(if first & 0x80_0000 != 0 { "*" } else { "" });
        self.o.s(if extended { "+" } else { "" });
        say!(self, " {} {}", first & 0xffff, p.u32(4)?);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        say!(self, " {}", p.u32(8)?);
        if extended {
            let at = 12 + 4 * (first >> 24 & 15) as usize;
            let size = 4 + 4 * p.size(at + 2)?;
            if at + size > p.len {
                self.o.s(" !ext");
            }
        }
        Ok(())
    }

    pub(super) fn rtcp(&mut self, mut p: Part<'_>) -> Done {
        self.proto = "rtcp";
        while p.len > 0 {
            p = self.rtcp_report(p)?;
        }
        Ok(())
    }
    /// One of the parts that come in a packet together. What follows it comes back.
    fn rtcp_report<'a>(&mut self, p: Part<'a>) -> Done<Part<'a>> {
        p.need(4)?;
        if p.len < 4 {
            return Err(Cut);
        }
        let (first, kind) = (p.u8(0)?, p.u8(1)?);
        let size = 4 * (p.size(2)? + 1);
        let count = usize::from(first & 31);
        let name = match kind {
            200 => " sr",
            201 => " rr",
            202 => " sdes",
            203 => " bye",
            _ => {
                say!(self, " type-0x{kind:x} {size}");
                return Ok(p.skip(size));
            }
        };
        self.o.s(name);
        let fixed = match kind {
            200 => 28,
            201 => 8,
            _ => 0,
        };
        let short = size > p.len || fixed > 0 && size != fixed + 24 * count;
        if kind > 201 {
            say!(self, " {size}");
        } else if short {
            say!(self, " [{size}]");
        }
        if self.opt.verbose > 0 {
            say!(self, " {}", p.u32(4)?);
        }
        if kind > 201 {
            return Ok(p.skip(size));
        }
        let mut at = 8;
        if kind == 200 {
            let (seconds, part) = (p.u32(8)?, p.u32(12)?);
            say!(self, " @{seconds}.{:02}", u64::from(part) * 100 >> 32);
            say!(self, " {} {}p {}b", p.u32(16)?, p.u32(20)?, p.u32(24)?);
            at = 28;
        }
        if count > 1 {
            say!(self, " c{count}");
        }
        for _ in 0..count {
            let b = p.skip(at);
            b.need(24)?;
            if self.opt.verbose > 0 {
                say!(self, " {}", b.u32(0)?);
            }
            say!(self, " {}l {}s {}j", b.u32(4)? & 0xff_ffff, b.u32(8)?, b.u32(12)?);
            let [sent, since] = [b.u32(16)?, b.u32(20)?].map(|time| f64::from(time) / SECOND);
            say!(self, " @{sent:.2}+{since:.2}");
            at += 24;
        }
        if short {
            return Err(Cut);
        }
        Ok(p.skip(size))
    }
}
