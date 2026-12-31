//! Cisco's Dynamic Trunking Protocol. No description of it is published but of its outer form, so its values show as
//! numbers.
use super::*;

impl Show {
    pub(super) fn dtp(&mut self, p: Part<'_>) -> Done {
        self.proto = "dtp";
        if p.len == 0 {
            self.o.s("[zero packet length]");
            return self.invalid_in(p);
        }
        say!(self, "DTPv{}, length {}", p.u8(0)?, p.len);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let mut rest = p.skip(1);
        while rest.len > 0 {
            if rest.len < 4 {
                say!(self, "[{} bytes remaining]", rest.len);
                return self.invalid_in(p);
            }
            let (kind, size) = (rest.u16(0)?, rest.size(2)?);
            if kind == 0 {
                return Ok(());
            }
            let name = match kind {
                1 => "Domain",
                2 => "Status",
                3 => "DTP type",
                4 => "Neighbor",
                _ => "Unknown",
            };
            say!(self, "\n\t{name} (0x{kind:04x}) TLV, length {size}");
            if size < 4 || size > rest.len {
                say!(self, "[TLV length {size}]");
                return self.invalid_in(p);
            }
            let value = rest.slice(4, size - 4);
            match kind {
                1 => {
                    self.o.s(", ");
                    let text = value.d;
                    self.word(text);
                    if text.len() < value.len && !text.contains(&0) {
                        return Err(Cut);
                    }
                }
                2 | 3 if size == 5 => say!(self, ", 0x{:x}", value.u8(0)?),
                4 if size == 10 => {
                    let address = value.get(0, 6)?;
                    self.o.s(", ");
                    self.mac(address);
                }
                2..=4 => return self.invalid_in(p),
                _ => {}
            }
            rest = rest.skip(size);
        }
        Ok(())
    }
}
