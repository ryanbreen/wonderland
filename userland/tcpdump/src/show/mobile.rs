//! Mobile IP: Minimal Encapsulation (RFC 2004), and the mobility header of IPv6 (RFC 6275).
use super::*;

impl Show {
    pub(super) fn mobile(&mut self, p: Part<'_>) -> Done {
        self.proto = "mobile";
        // Whether the address of the sender is there too.
        let source = p.u16(0)? & 0x80 != 0;
        let size = if source { 12 } else { 8 };
        p.need(size)?;
        self.o.s(if source { "mobile: [S] " } else { "mobile: [] " });
        if self.opt.verbose > 0 {
            if source {
                self.ip4(p.array(8)?);
                self.o.c(b' ');
            }
            self.o.s("> ");
            self.ip4(p.array(4)?);
            say!(self, " (oproto={})", p.u8(0)?);
        }
        if sum(&[p.get(0, size)?]) != 0 {
            say!(self, " (bad checksum {})", p.u16(2)?);
        }
        Ok(())
    }

    pub(super) fn mobility(&mut self, p: Part<'_>) -> Done {
        self.proto = "mobility";
        let size = (usize::from(p.u8(1)?) + 1) * 8;
        let kind = p.u8(2)?;
        // The names, and where the options start (sections 6.1.2 to 6.1.9).
        let known = [
            ("BRR", 8),
            ("HoTI", 16),
            ("CoTI", 16),
            ("HoT", 24),
            ("CoT", 24),
            ("BU", 12),
            ("BA", 12),
            ("BE", 24),
        ];
        let Some(&(name, fixed)) = known.get(usize::from(kind)) else {
            say!(self, "mobility: type-#{kind} len={}", p.u8(1)?);
            return Ok(());
        };
        if size < fixed {
            say!(self, "(header length {size} is too small for type {kind})");
            return Err(Cut);
        }
        say!(self, "mobility: {name}");
        let loud = self.opt.verbose > 0;
        match kind {
            1 | 2 if loud => {
                let which = if kind == 1 { "Home" } else { "Care-of" };
                say!(self, " {which} Init Cookie={:08x}:{:08x}", p.u32(8)?, p.u32(12)?);
            }
            3 | 4 => {
                say!(self, " nonce id=0x{:x}", p.u16(6)?);
                if loud {
                    let which = if kind == 3 { "Home" } else { "Care-of" };
                    say!(self, " {which} Init Cookie={:08x}:{:08x}", p.u32(8)?, p.u32(12)?);
                    say!(self, " {which} Keygen Token={:08x}:{:08x}", p.u32(16)?, p.u32(20)?);
                }
            }
            5 => {
                say!(self, " seq#={}", p.u16(6)?);
                let flags = p.u16(8)?;
                if flags & 0xf000 != 0 {
                    self.o.c(b' ');
                }
                for (bit, letter) in [(0x8000, b'A'), (0x4000, b'H'), (0x2000, b'L'), (0x1000, b'K')] {
                    if flags & bit != 0 {
                        self.o.c(letter);
                    }
                }
                say!(self, " lifetime={}", u32::from(p.u16(10)?) << 2);
            }
            6 => {
                say!(self, " status={}", p.u8(6)?);
                if p.u8(7)? & 0x80 != 0 {
                    self.o.s(" K");
                }
                say!(self, " seq#={}", p.u16(8)?);
                say!(self, " lifetime={}", u32::from(p.u16(10)?) << 2);
            }
            7 => {
                say!(self, " status={}", p.u8(6)?);
                let home = p.array(8)?;
                self.o.s(" homeaddr ");
                self.ip6(home);
            }
            _ => {}
        }
        if loud {
            self.mobility_options(p, fixed, size)?;
        }
        Ok(())
    }
    /// The options from `at` on, in a header of `size` bytes (section 6.2).
    fn mobility_options(&mut self, p: Part<'_>, mut at: usize, size: usize) -> Done {
        while at < size {
            let left = size - at;
            let kind = p.u8(at)?;
            if kind == 0 {
                self.o.s("(pad1)");
                at += 1;
                continue;
            }
            if left < 2 {
                return Err(Cut);
            }
            let length = usize::from(p.u8(at + 1)?);
            if 2 + length <= left {
                p.need(at + 2 + length)?;
            }
            let (name, least) = match kind {
                1 => ("padn", 2),
                2 => ("refresh", 4),
                3 => ("altcoa", 18),
                4 => ("ni", 6),
                5 => ("auth", 12),
                _ => ("type", 2),
            };
            if left < least {
                say!(self, "({name}: trunc)");
                return Err(Cut);
            }
            if 2 + length > left {
                return Err(Cut);
            }
            match kind {
                1 => self.o.s("(padn)"),
                2 => say!(self, "(refresh: {})", u32::from(p.u16(at + 2)?) << 2),
                3 => {
                    self.o.s("(alt-CoA: ");
                    self.ip6(p.array(at + 2)?);
                    self.o.c(b')');
                }
                4 => say!(self, "(ni: ho=0x{:04x} co=0x{:04x})", p.u16(at + 2)?, p.u16(at + 4)?),
                5 => self.o.s("(auth)"),
                _ => say!(self, "(type-0x{kind:02x}: len={length})"),
            }
            at += 2 + length;
        }
        Ok(())
    }
}
