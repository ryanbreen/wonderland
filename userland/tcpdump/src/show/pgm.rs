//! PGM, a multicast that is reliable (RFC 3208).
use super::{ip::Hosts, *};

/// The options that have one form each: their number, the length that they have, their name in a message, and the text
/// before their numbers.
const PLAIN: [(u8, usize, &str, &[&str]); 13] = [
    (0x01, 16, "OPT_FRAGMENT", &[" FRAG seq ", " off ", " len "]),
    (0x03, 8, "OPT_JOIN", &[" JOIN "]),
    (0x04, 12, "OPT_NAK_BO_IVL", &[" BACKOFF ivl ", " ivlseq "]),
    (0x05, 12, "OPT_NAK_BO_RNG", &[" BACKOFF max ", " min "]),
    (0x08, 8, "OPT_PARITY_PRM", &[" PARITY MAXTGS "]),
    (0x09, 8, "OPT_PARITY_GRP", &[" PARITY GROUP "]),
    (0x0a, 8, "OPT_CURR_TGSIZE", &[" PARITY ATGS "]),
    (0x0b, 4, "OPT_NBR_UNREACH", &[" NBR_UNREACH"]),
    (0x0d, 4, "OPT_SYN", &[" SYN"]),
    (0x0e, 4, "OPT_FIN", &[" FIN"]),
    (0x0f, 4, "OPT_RST", &[" RST"]),
    (0x11, 4, "OPT_CRQST", &[" CRQST"]),
    (0x00, 4, "OPT_LENGTH", &[" OPTS LEN (extra?) "]),
];

impl Show {
    pub(super) fn pgm(&mut self, p: Part<'_>, h: &Hosts) -> Done {
        self.proto = "pgm";
        let (Ok(from), Ok(to)) = (p.u16(0), p.u16(2)) else {
            self.hosts_alone(h);
            return Err(Cut);
        };
        // They follow the addresses of the packet, which are there already.
        self.ports(h, false, from, to);
        p.need(16)?;
        say!(self, "PGM, length {}", p.u16(14)?);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        self.o.s(" 0x");
        for &byte in p.get(8, 6)? {
            self.o.hex2(byte);
        }
        let kind = p.u8(4)?;
        let b = p.skip(16);
        let used = match kind {
            // What says which numbers there are, and through whom.
            0 => {
                let hop = b.pgm_address(12)?;
                say!(self, " SPM seq {} trail {} lead {} nla ", b.u32(0)?, b.u32(4)?, b.u32(8)?);
                self.pgm_address(hop);
                12 + hop.size()
            }
            1 => {
                let hop = b.pgm_address(8)?;
                let after = b.skip(8 + hop.size());
                after.need(12)?;
                say!(self, " POLL seq {} round {} nla ", b.u32(0)?, b.u16(4)?);
                self.pgm_address(hop);
                let (interval, random) = (after.u32(0)?, after.u32(4)?);
                say!(self, " ivl {interval} rnd 0x{random:08x} mask 0x{:08x}", after.u32(8)?);
                20 + hop.size()
            }
            2 => {
                b.need(8)?;
                say!(self, " POLR seq {} round {}", b.u32(0)?, b.u16(4)?);
                8
            }
            4 | 5 => {
                let (number, trail) = (b.u32(0)?, b.u32(4)?);
                let name = if kind == 4 { "ODATA" } else { "RDATA" };
                say!(self, " {name} trail {trail} seq {number}");
                8
            }
            8..=10 => {
                let source = b.pgm_address(4)?;
                let group = b.pgm_address(4 + source.size())?;
                say!(self, " {} (", ["NAK", "NNAK", "NCF"][usize::from(kind - 8)]);
                self.pgm_address(source);
                self.o.s(" -> ");
                self.pgm_address(group);
                say!(self, "), seq {}", b.u32(0)?);
                4 + source.size() + group.size()
            }
            11 => {
                b.need(8)?;
                say!(self, " ACK seq {}", b.u32(0)?);
                8
            }
            12 => {
                self.o.s(" SPMR");
                0
            }
            _ => {
                say!(self, " UNKNOWN type 0x{kind:02x}");
                0
            }
        };
        if p.u8(5)? & 1 != 0 && !self.pgm_options(b.skip(used))? {
            return Ok(());
        }
        say!(self, " [{}]", p.len);
        Ok(())
    }

    /// `false`: the options contradict themselves, and nothing is known of what follows them.
    fn pgm_options(&mut self, p: Part<'_>) -> Done<bool> {
        p.need(4)?;
        // The first one has the length of them all.
        let (first, size, total) = (p.u8(0)? & 0x7f, p.u8(1)?, p.size(2)?);
        if first != 0 {
            say!(self, "[First option bad, should be PGM_OPT_LENGTH, is {first}]");
            return Ok(false);
        }
        if size != 4 {
            say!(self, "[Bad OPT_LENGTH option, length {size} != 4]");
            return Ok(false);
        }
        if total < 4 {
            say!(self, "[Bad total option length {total} < 4]");
            return Ok(false);
        }
        say!(self, " OPTS LEN {total}");
        let mut rest = p.slice(4, total - 4);
        while rest.len > 0 {
            if rest.len < 4 {
                self.o.s("[Total option length leaves no room for final option]");
                return Ok(false);
            }
            let (kind, size) = (rest.u8(0)?, usize::from(rest.u8(1)?));
            if size < 4 {
                say!(self, "[Bad option, length {size} < 4]");
                return Ok(true);
            }
            if size > rest.len {
                self.o.s("[Total option length leaves no room for final option]");
                return Ok(false);
            }
            if !self.pgm_option(kind, rest.limit(size))? {
                return Ok(false);
            }
            // The first bit marks the last option.
            if kind & 0x80 != 0 {
                break;
            }
            rest = rest.skip(size);
        }
        Ok(true)
    }

    /// `false`: its length cannot be.
    fn pgm_option(&mut self, kind: u8, p: Part<'_>) -> Done<bool> {
        let number = kind & 0x7f;
        if let Some((_, size, name, texts)) = PLAIN.iter().find(|plain| plain.0 == number) {
            if p.len != *size {
                say!(self, "[Bad {name} option, length {} != {size}]", p.len);
                return Ok(false);
            }
            p.need(*size)?;
            for (i, text) in texts.iter().enumerate() {
                self.o.s(text);
                if number == 0 {
                    say!(self, "{}", p.u16(2)?);
                } else if *size > 4 {
                    say!(self, "{}", p.u32(4 + 4 * i)?);
                }
            }
            return Ok(true);
        }
        match number {
            2 => {
                self.o.s(" NAK LIST");
                let mut rest = p.skip(4);
                while rest.len > 0 {
                    if rest.len < 4 {
                        self.o.s("[Option length not a multiple of 4]");
                        return Ok(false);
                    }
                    say!(self, " {}", rest.u32(0)?);
                    rest = rest.skip(4);
                }
            }
            7 | 0x12 | 0x13 => {
                let (name, text, at) = match number {
                    7 => ("OPT_REDIRECT", " REDIRECT ", 4),
                    0x12 => ("OPT_PGMCC_DATA", " PGMCC DATA ", 8),
                    _ => ("OPT_PGMCC_FEEDBACK", " PGMCC FEEDBACK ", 8),
                };
                if p.len < at + 4 {
                    say!(self, "[Bad {name} option, length {} < {}]", p.len, at + 4);
                    return Ok(false);
                }
                let size = match p.u16(at)? {
                    1 => 8,
                    2 => 20,
                    _ => return Err(Cut),
                };
                if p.len != at + size {
                    say!(self, "[Bad {name} option, length {} != {} + address size]", p.len, at + 4);
                    return Ok(false);
                }
                let address = p.pgm_address(at)?;
                self.o.s(text);
                if at == 8 {
                    say!(self, "{} ", p.u32(4)?);
                }
                self.pgm_address(address);
            }
            0x0c => say!(self, " PATH_NLA [{}]", p.len),
            0x10 => self.o.s(" CR"),
            _ => say!(self, " OPT_{kind:02X} [{}] ", p.len),
        }
        Ok(true)
    }

    fn pgm_address(&mut self, address: Address) {
        match address {
            Address::Four(ip) => self.ip4(ip),
            Address::Six(ip) => self.ip6(ip),
        }
    }
}

/// An address with the number of its family and two bytes that are reserved before it.
#[derive(Clone, Copy)]
enum Address {
    Four([u8; 4]),
    Six([u8; 16]),
}

impl Address {
    fn size(self) -> usize {
        match self {
            Address::Four(_) => 8,
            Address::Six(_) => 20,
        }
    }
}

impl Part<'_> {
    fn pgm_address(self, at: usize) -> Done<Address> {
        match self.u16(at)? {
            1 => self.array(at + 4).map(Address::Four),
            2 => self.array(at + 4).map(Address::Six),
            _ => Err(Cut),
        }
    }
}
