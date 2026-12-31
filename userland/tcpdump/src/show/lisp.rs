//! The control messages of the Locator/ID Separation Protocol (RFC 9301).
use super::*;

const KINDS: [&str; 5] =
    ["LISP-Reserved", "LISP-Map-Request", "LISP-Map-Reply", "LISP-Map-Register", "LISP-Map-Notify"];
const HAS_ID: u32 = 0x0200_0000;
const REGISTER: &[(u32, &str)] = &[
    (0x0800_0000, "P-Proxy-Map-Reply"),
    (0x0400_0000, "S-LISP-SEC-Capable"),
    (HAS_ID, "I-xTR-ID-Present"),
    (0x0100_0000, "R-Build-For-RTR"),
    (0x100, "M-Want-Map-Notify"),
];
const NOTIFY: &[(u32, &str)] = &[(0x0800_0000, "I-xTR-ID-Present"), (0x0400_0000, "R-Build-For-RTR")];
const ACTIONS: [&str; 4] = ["No-Action", "Natively-Forward", "Send-Map-Request", "Drop"];

impl Show {
    pub(super) fn lisp(&mut self, p: Part<'_>) -> Done {
        self.proto = "lisp";
        p.need(16)?;
        let first = p.u32(0)?;
        let kind = first >> 28;
        let name = match kind {
            8 => Some(&"LISP-Encapsulated-Control-Message"),
            _ => KINDS.get(kind as usize),
        };
        match name {
            Some(name) => self.o.s(name),
            None => say!(self, "unknown-type-{kind}"),
        }
        self.o.c(b',');
        let loud = self.opt.verbose > 0;
        if !matches!(kind, 3 | 4) {
            return Ok(());
        }
        if loud {
            self.o.s(" flags ");
            self.flags(first, if kind == 3 { REGISTER } else { NOTIFY });
            self.o.c(b',');
        }
        let records = first & 0xff;
        say!(self, "{}{records} record(s),", if loud { "\n    " } else { " " });
        let (which, secret) = (p.u16(12)?, p.size(14)?);
        if loud {
            let name = ["None", "SHA1", "SHA256"].get(usize::from(which)).unwrap_or(&"unknown-type");
            say!(self, " Authentication {name},");
            self.lisp_bytes("\n    Authentication-Data: ", p.slice(16, secret));
            p.need(16 + secret)?;
        }
        if records == 0 {
            return self.invalid();
        }
        let mut rest = p.skip(16 + secret);
        for _ in 0..records {
            if rest.len == 0 {
                break;
            }
            let Some(next) = self.lisp_record(rest)? else { return Ok(()) };
            rest = next;
        }
        if first & if kind == 3 { HAS_ID } else { 0x0800_0000 } == 0 {
            self.lisp_bytes("\n    Data: ", rest);
            return Ok(());
        }
        if rest.len < 24 {
            return self.invalid();
        }
        self.lisp_bytes("\n    xTR-ID: ", rest.limit(16));
        say!(self, "\n    SITE-ID: {}", rest.u64(16)?);
        Ok(())
    }
    fn lisp_bytes(&mut self, name: &str, p: Part<'_>) {
        self.hex_lines(name, p.d, 0);
    }
    /// One record, and what follows it. `None`: its address is of a kind that has no known length.
    fn lisp_record<'a>(&mut self, p: Part<'a>) -> Done<Option<Part<'a>>> {
        if p.len < 12 {
            return Err(Cut);
        }
        p.need(12)?;
        let loud = self.opt.verbose > 0;
        self.o.c(b'\n');
        let locators = p.u8(4)?;
        if loud {
            let action = p.u16(6)?;
            let name = ACTIONS.get(usize::from(action >> 13)).unwrap_or(&"unknown");
            let own = if action & 0x1000 != 0 { "Authoritative" } else { "Non-Authoritative" };
            say!(self, "      Record TTL {}, {own}, {name}", p.u32(0)?);
            say!(self, ", Map Version: {},", p.u16(8)? & 0xfff);
        }
        let mut rest = p.skip(12);
        match p.u16(10)? {
            1 => {
                let address = rest.array(0)?;
                self.o.s(" EID ");
                self.ip4(address);
                rest = rest.skip(4);
            }
            2 => {
                let address = rest.array(0)?;
                self.o.s(" EID ");
                self.ip6(address);
                rest = rest.skip(16);
            }
            _ => return Ok(None),
        }
        say!(self, "/{}, {locators} locator(s)", p.u8(5)?);
        for _ in 0..locators {
            if rest.len < 8 {
                return Err(Cut);
            }
            let head = rest.limit(8);
            head.need(8)?;
            rest = rest.skip(8);
            self.o.s(if loud { "\n       " } else { "" });
            match head.u16(6)? {
                1 => {
                    let address = rest.array(0)?;
                    self.o.s(" LOC ");
                    self.ip4(address);
                    rest = rest.skip(4);
                }
                2 => {
                    let address = rest.array(0)?;
                    self.o.s(" LOC ");
                    self.ip6(address);
                    rest = rest.skip(16);
                }
                _ => {}
            }
            if loud {
                let [one, share, many, many_share] = head.array(0)?;
                say!(self, "\n          Priority/Weight {one}/{share}, Multicast Priority/Weight {many}/{many_share}");
                self.o.s(", flags ");
                self.flags(head.u16(4)?.into(), &[(4, "Local-Locator"), (2, "RLoc-Probed"), (1, "Reachable")]);
                self.o.c(b',');
            }
        }
        Ok(Some(rest))
    }
}
