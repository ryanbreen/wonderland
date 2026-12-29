//! DNS (RFC 1035 and later), and multicast DNS (RFC 6762), which marks some classes.
use super::*;

const TYPES: &[(u32, &str)] = &[
    (1, "A"),
    (2, "NS"),
    (3, "MD"),
    (4, "MF"),
    (5, "CNAME"),
    (6, "SOA"),
    (7, "MB"),
    (8, "MG"),
    (9, "MR"),
    (10, "NULL"),
    (11, "WKS"),
    (12, "PTR"),
    (13, "HINFO"),
    (14, "MINFO"),
    (15, "MX"),
    (16, "TXT"),
    (17, "RP"),
    (18, "AFSDB"),
    (19, "X25"),
    (20, "ISDN"),
    (21, "RT"),
    (22, "NSAP"),
    (23, "NSAP_PTR"),
    (24, "SIG"),
    (25, "KEY"),
    (26, "PX"),
    (27, "GPOS"),
    (28, "AAAA"),
    (29, "LOC"),
    (30, "NXT"),
    (31, "EID"),
    (32, "NIMLOC"),
    (33, "SRV"),
    (34, "ATMA"),
    (35, "NAPTR"),
    (36, "KX"),
    (37, "CERT"),
    (38, "A6"),
    (39, "DNAME"),
    (40, "SINK"),
    (41, "OPT"),
    (42, "APL"),
    (43, "DS"),
    (44, "SSHFP"),
    (45, "IPSECKEY"),
    (46, "RRSIG"),
    (47, "NSEC"),
    (48, "DNSKEY"),
    (49, "DHCID"),
    (50, "NSEC3"),
    (51, "NSEC3PARAM"),
    (52, "TLSA"),
    (53, "SMIMEA"),
    (55, "HIP"),
    (59, "CDS"),
    (60, "CDNSKEY"),
    (61, "OPENPGPKEY"),
    (64, "SVCB"),
    (65, "HTTPS"),
    (99, "SPF"),
    (100, "UINFO"),
    (101, "UID"),
    (102, "GID"),
    (103, "UNSPEC"),
    (108, "EUI48"),
    (109, "EUI64"),
    (249, "TKEY"),
    (250, "TSIG"),
    (251, "IXFR"),
    (252, "AXFR"),
    (253, "MAILB"),
    (254, "MAILA"),
    (255, "ANY"),
    (256, "URI"),
    (257, "CAA"),
    (32768, "TA"),
    (32769, "DLV"),
];
const CLASSES: &[(u32, &str)] = &[(1, "IN"), (3, "CHAOS"), (4, "HS"), (255, "ANY")];
const CODES: &[(u32, &str)] = &[
    (0, ""),
    (1, " FormErr"),
    (2, " ServFail"),
    (3, " NXDomain"),
    (4, " NotImp"),
    (5, " Refused"),
    (6, " YXDomain"),
    (7, " YXRRSet"),
    (8, " NXRRSet"),
    (9, " NotAuth"),
    (10, " NotZone"),
    (15, " NoChange"),
    (16, " BadVers"),
];
const OPERATIONS: &[(u32, &str)] = &[
    (0, ""),
    (1, " inv_q"),
    (2, " stat"),
    (4, " notify"),
    (5, " update"),
    (15, " zoneRef"),
];
const OPTIONS: &[(u32, &str)] = &[
    (1, "LLQ"),
    (2, "UL"),
    (3, "NSID"),
    (5, "DAU"),
    (6, "DHU"),
    (7, "N3U"),
    (8, "ECS"),
    (9, "EXPIRE"),
    (10, "COOKIE"),
    (11, "KEEPALIVE"),
    (12, "PADDING"),
    (13, "CHAIN"),
    (14, "KEY-TAG"),
    (16, "CLIENT-TAG"),
    (17, "SERVER-TAG"),
];
const ALGORITHMS: &[(u32, &str)] = &[
    (0, "DELETE"),
    (1, "RSAMD5"),
    (2, "DH"),
    (3, "DS"),
    (5, "RSASHA1"),
    (6, "DSA-NSEC3-SHA1"),
    (7, "RSASHA1-NSEC3-SHA1"),
    (8, "RSASHA256"),
    (10, "RSASHA512"),
    (12, "ECC-GOST"),
    (13, "ECDSAP256SHA256"),
    (14, "ECDSAP384SHA384"),
    (15, "ED25519"),
    (16, "ED448"),
    (252, "INDIRECT"),
    (253, "PRIVATEDNS"),
    (254, "PRIVATEOID"),
];
const DIGESTS: &[(u32, &str)] = &[
    (1, "SHA-1"),
    (2, "SHA-256"),
    (3, "GOST_R_34.11-94"),
    (4, "SHA-384"),
];

/// The length of the labels at `at` in the message, up to the pointer or the end.
fn after_name(p: Part<'_>, mut at: usize) -> Done<usize> {
    loop {
        let size = usize::from(p.u8(at)?);
        at += match size >> 6 {
            3 => return Ok(at + 2),
            0 if size == 0 => return Ok(at + 1),
            0 => 1 + size,
            // A bit string (RFC 2673).
            1 if size == 0x41 => 2 + bits(p.u8(at + 1)?).div_ceil(8),
            _ => return Err(Cut),
        };
    }
}
fn bits(count: u8) -> usize {
    if count == 0 {
        256
    } else {
        count.into()
    }
}

impl Show {
    /// Show the name at `at` of the message `p`, and say where what follows it starts.
    pub(super) fn dns_name(&mut self, p: Part<'_>, at: usize) -> Done<usize> {
        let end = after_name(p, at)?;
        let (mut here, mut limit) = (at, at);
        let mut empty = true;
        // The length of the labels so far. Pointers let a small message have a name of any
        // length, so what goes on after 255 bytes (RFC 1035, 2.3.4) is left out.
        let mut total = 0;
        loop {
            let size = usize::from(p.u8(here)?);
            if size < 192 && total > 255 || (1..64).contains(&size) && total + 1 + size > 256 {
                self.o.s("<DOMAIN NAME TOO LONG>");
                return Ok(end);
            }
            match size {
                0 => break,
                192.. => {
                    // Each pointer goes further back, so that a chain of them ends.
                    let to = (size & 63) << 8 | usize::from(p.u8(here + 1)?);
                    if to >= limit {
                        self.o.s("<BAD PTR>");
                        return Err(Cut);
                    }
                    limit = to;
                    here = to;
                    continue;
                }
                0x41 => {
                    let count = bits(p.u8(here + 1)?);
                    let label = p.get(here + 2, count.div_ceil(8))?;
                    self.o.s("\\[x");
                    let digits = count.div_ceil(4);
                    self.o.hexes(&label[..digits / 2]);
                    if digits % 2 == 1 {
                        self.o.hex(label[digits / 2] >> 4);
                    }
                    say!(self, "/{count}].");
                    here += 2 + label.len();
                    total += 2 + label.len();
                }
                64.. => return Err(Cut),
                _ => {
                    let label = p.get(here + 1, size)?;
                    self.o.text(label);
                    self.o.c(b'.');
                    here += 1 + size;
                    total += 1 + size;
                }
            }
            empty = false;
        }
        if empty {
            self.o.c(b'.');
        }
        Ok(end)
    }

    pub(super) fn dns_over_tcp(&mut self, p: Part<'_>) -> Done {
        self.proto = "domain";
        let size = p.size(0)?;
        let rest = p.skip(2);
        if size != rest.len {
            say!(
                self,
                " [prefix length({size}) != length({})] (invalid)",
                rest.len
            );
            return Ok(());
        }
        self.o.c(b' ');
        self.dns(rest, false)
    }

    pub(super) fn dns(&mut self, p: Part<'_>, multicast: bool) -> Done {
        self.proto = "domain";
        if p.len < 12 {
            say!(self, "domain [length {} < 12] (invalid)", p.len);
            return Ok(());
        }
        let flags = p.u16(2)?;
        let counts = [p.u16(4)?, p.u16(6)?, p.u16(8)?, p.u16(10)?];
        let flag = |bit: u16| flags & bit != 0;
        let operation = u32::from(flags >> 11 & 15);
        self.o.dec(p.u16(0)?);
        self.named(OPERATIONS, operation, " op%");
        let mut at = 12;
        if flag(0x8000) {
            self.named(CODES, self.dns_code(p, flags), " Resp%");
            for (bit, letter) in [(0x400, b'*'), (0, b'-'), (0x200, b'|'), (0x20, b'$')] {
                if if bit == 0 { !flag(0x80) } else { flag(bit) } {
                    self.o.c(letter);
                }
            }
            if counts[0] != 1 {
                say!(self, " [{}q]", counts[0]);
            }
            for i in 0..counts[0] {
                if i > 0 {
                    self.o.c(b',');
                }
                if self.opt.verbose > 1 {
                    self.o.s(" q:");
                    at = self.dns_question(p, at, multicast)?;
                } else {
                    at = after_name(p, at)? + 4;
                }
            }
            say!(self, " {}/{}/{}", counts[1], counts[2], counts[3]);
            let shown = if self.opt.verbose > 1 { 3 } else { 1 };
            self.dns_records(p, at, &counts[1..1 + shown], multicast)?;
        } else {
            if flag(0x100) {
                self.o.c(b'+');
            }
            if flag(0x10) {
                self.o.c(b'%');
            }
            if flags & 0x6cf != 0 {
                say!(self, " [b2&3=0x{flags:x}]");
            }
            if operation == 1 {
                if counts[0] != 0 {
                    say!(self, " [{}q]", counts[0]);
                }
                if counts[1] != 1 {
                    say!(self, " [{}a]", counts[1]);
                }
            } else {
                if counts[1] != 0 {
                    say!(self, " [{}a]", counts[1]);
                }
                if counts[0] != 1 {
                    say!(self, " [{}q]", counts[0]);
                }
            }
            if counts[2] != 0 {
                say!(self, " [{}n]", counts[2]);
            }
            if counts[3] != 0 {
                say!(self, " [{}au]", counts[3]);
            }
            for _ in 0..counts[0] {
                at = self.dns_question(p, at, multicast)?;
            }
            if self.opt.verbose > 1 {
                self.dns_records(p, at, &counts[1..], multicast)?;
            }
        }
        say!(self, " ({})", p.len);
        Ok(())
    }

    /// The code of a response, with the bits that EDNS adds to it when they were captured.
    fn dns_code(&self, p: Part<'_>, flags: u16) -> u32 {
        let low = u32::from(flags & 15);
        self.dns_high_code(p)
            .map_or(low, |high| u32::from(high) << 4 | low)
    }
    fn dns_high_code(&self, p: Part<'_>) -> Done<u8> {
        let mut at = 12;
        for _ in 0..p.u16(4)? {
            at = after_name(p, at)? + 4;
        }
        let records = u32::from(p.u16(6)?) + u32::from(p.u16(8)?) + u32::from(p.u16(10)?);
        for _ in 0..records {
            at = after_name(p, at)?;
            if p.u16(at)? == 41 {
                return p.u8(at + 4);
            }
            at += 10 + p.size(at + 8)?;
        }
        Err(Cut)
    }

    fn dns_question(&mut self, p: Part<'_>, at: usize, multicast: bool) -> Done<usize> {
        let end = after_name(p, at)?;
        let (kind, mut class) = (p.u16(end)?, p.u16(end + 2)?);
        self.o.c(b' ');
        self.named(TYPES, kind, "Type%");
        let unicast = multicast && class & 0x8000 != 0;
        if multicast {
            class &= 0x7fff;
        }
        if class != 1 {
            self.o.c(b' ');
            self.named(CLASSES, class, "(Class %)");
        }
        if multicast {
            self.o.s(if unicast { " (QU)" } else { " (QM)" });
        }
        self.o.s("? ");
        self.dns_name(p, at)?;
        Ok(end + 4)
    }

    fn dns_records(&mut self, p: Part<'_>, mut at: usize, counts: &[u16], multicast: bool) -> Done {
        for (section, count) in counts.iter().enumerate() {
            for i in 0..*count {
                if at >= p.d.len() && i > 0 {
                    return Err(Cut);
                } else if at >= p.d.len() && self.opt.verbose == 0 {
                    return Ok(());
                }
                if i > 0 {
                    self.o.c(b',');
                } else if section > 0 {
                    self.o.s(if section == 1 { " ns:" } else { " ar:" });
                }
                at = self.dns_record(p, at, multicast)?;
            }
        }
        Ok(())
    }

    fn dns_record(&mut self, p: Part<'_>, at: usize, multicast: bool) -> Done<usize> {
        if self.opt.verbose > 0 {
            self.o.c(b' ');
            self.dns_name(p, at)?;
        }
        let at = after_name(p, at)?;
        let kind = p.u16(at)?;
        let (mut class, life) = (p.u16(at + 2)?, p.u32(at + 4)?);
        let size = p.size(at + 8)?;
        let data = at + 10;
        if kind != 41 {
            let flush = multicast && class & 0x8000 != 0;
            if multicast {
                class &= 0x7fff;
            }
            if class != 1 {
                self.o.c(b' ');
                self.named(CLASSES, class, "(Class %)");
            }
            if flush {
                self.o.s(" (Cache flush)");
            }
            if self.opt.verbose > 2 {
                self.o.s(" [");
                self.life(life);
                self.o.c(b']');
            }
        }
        self.o.c(b' ');
        self.named(TYPES, kind, "Type%");
        // What a record holds has to be there as a whole, though its names point elsewhere.
        p.need(data + size)?;
        let whole = p;
        let p = whole.limit(data + size);
        match kind {
            1 => {
                self.o.c(b' ');
                let mark = self.o.0.len() - 1;
                match p.array(data) {
                    Ok(address) => self.ip4(address),
                    Err(cut) => {
                        self.o.0.truncate(mark);
                        return Err(cut);
                    }
                }
            }
            28 => {
                let address = p.array(data)?;
                self.o.c(b' ');
                self.ip6(address);
            }
            2 | 5 | 12 | 39 if size > 0 => {
                self.o.c(b' ');
                self.dns_name(p, data)?;
            }
            6 if self.opt.verbose > 0 => {
                self.o.c(b' ');
                let next = self.dns_name(p, data)?;
                self.o.c(b' ');
                let next = self.dns_name(p, next)?;
                p.need(next + 20)?;
                for field in 0..5 {
                    say!(self, " {}", p.u32(next + 4 * field)?);
                }
            }
            15 => {
                self.o.c(b' ');
                p.need(data + 3)?;
                self.dns_name(p, data + 2)?;
                say!(self, " {}", p.u16(data)?);
            }
            16 => {
                let mut next = data;
                while next < data + size {
                    self.o.s(" \"");
                    let text = p.slice(next + 1, p.u8(next)?.into());
                    self.o.text(text.d);
                    if text.d.len() < usize::from(p.u8(next)?) {
                        return Err(Cut);
                    }
                    self.o.c(b'"');
                    next += 1 + text.len;
                }
            }
            33 => {
                self.o.c(b' ');
                p.need(data + 7)?;
                self.dns_name(p, data + 6)?;
                say!(
                    self,
                    ":{} {} {}",
                    p.u16(data + 4)?,
                    p.u16(data)?,
                    p.u16(data + 2)?
                );
            }
            38 => {
                self.o.c(b' ');
                let prefix = p.u8(data)?;
                if prefix > 128 {
                    say!(self, "{prefix}(bad plen)");
                } else if prefix < 128 {
                    let there = (128 - usize::from(prefix)).div_ceil(8);
                    let mut address = [0; 16];
                    address[16 - there..].copy_from_slice(p.get(data + 1, there)?);
                    say!(self, "{prefix} ");
                    self.ip6(address);
                }
                if (1..=128).contains(&prefix) {
                    if prefix < 128 {
                        self.o.c(b' ');
                    }
                    let there = (128 - usize::from(prefix)).div_ceil(8);
                    self.dns_name(p, data + 1 + there)?;
                }
            }
            41 => {
                say!(self, " UDPsize={class}");
                if life & 0x8000 != 0 {
                    self.o.s(" DO");
                }
                let mut next = data;
                if size > 0 {
                    self.o.s(" [");
                    while next < data + size {
                        if next > data {
                            self.o.c(b',');
                        }
                        next = self.dns_option(p, next)?;
                    }
                    self.o.c(b']');
                }
            }
            250 if self.opt.verbose > 0 => {
                self.o.c(b' ');
                let mut next = self.dns_name(p, data)?;
                next += 6;
                say!(self, " fudge={}", p.u16(next)?);
                let code = p.size(next + 2)?;
                next += 4 + code;
                say!(self, " maclen={code}");
                say!(self, " origid={}", p.u16(next)?);
                say!(self, " error={}", p.u16(next + 2)?);
                say!(self, " otherlen={}", p.u16(next + 4)?);
            }
            256 => {
                say!(self, " {} {} ", p.u16(data)?, p.u16(data + 2)?);
                self.o.text(p.skip(data + 4).d);
            }
            _ => {}
        }
        Ok(data + size)
    }

    fn dns_option(&mut self, p: Part<'_>, at: usize) -> Done<usize> {
        let kind = p.u16(at)?;
        self.named(OPTIONS, kind, "Opt%");
        let size = p.size(at + 2)?;
        let value = p.get(at + 4, size)?;
        let end = at + 4 + size;
        if size == 0 {
            return Ok(end);
        }
        self.o.c(b' ');
        let good = match kind {
            5..=7 => {
                let table = if kind == 5 { ALGORITHMS } else { DIGESTS };
                let table = if kind == 7 { &table[..1] } else { table };
                for (i, algorithm) in value.iter().enumerate() {
                    if i > 0 {
                        self.o.c(b' ');
                    }
                    self.named(table, *algorithm, "Alg_%");
                }
                true
            }
            8 => self.dns_subnet(value),
            9 if size == 4 => {
                say!(self, "{} sec", p.u32(at + 4)?);
                true
            }
            10 if size == 8 || (16..=40).contains(&size) => {
                self.o.hexes(&value[..8]);
                if size > 8 {
                    self.o.c(b' ');
                    self.o.hexes(&value[8..]);
                }
                true
            }
            11 if size == 2 => {
                let time = p.u16(at + 4)?;
                say!(self, "{}.{} sec", time / 10, time % 10);
                true
            }
            9..=11 => false,
            12 => {
                say!(self, "({size})");
                true
            }
            13 => {
                let mut rest = value;
                while let [size, text @ ..] = rest {
                    let size = usize::from(*size);
                    if size == 0 {
                        self.o.c(b'.');
                        break;
                    }
                    self.o.text(&text[..text.len().min(size)]);
                    rest = text.get(size..).unwrap_or_default();
                    if !rest.is_empty() {
                        self.o.c(b'.');
                    }
                }
                true
            }
            14 if size % 2 == 0 => {
                for (i, tag) in value.chunks_exact(2).enumerate() {
                    if i > 0 {
                        self.o.c(b' ');
                    }
                    self.o.dec(u16::from_be_bytes([tag[0], tag[1]]));
                }
                true
            }
            14 => false,
            _ => {
                self.o.hexes(value);
                true
            }
        };
        if !good {
            self.o.s("(invalid)");
        }
        Ok(end)
    }
    /// The network of the client (RFC 7871).
    fn dns_subnet(&mut self, value: &[u8]) -> bool {
        let [0, family, source, scope, address @ ..] = value else {
            return false;
        };
        let room = match family {
            1 => 4,
            2 => 16,
            _ => return false,
        };
        if usize::from(*source).div_ceil(8) != address.len() || address.len() > room {
            return false;
        }
        let mut whole = [0; 16];
        whole[..address.len()].copy_from_slice(address);
        if room == 4 {
            self.ip4([whole[0], whole[1], whole[2], whole[3]]);
        } else {
            self.ip6(whole);
        }
        say!(self, "/{source}/{scope}");
        true
    }

    /// How long a record lives, in the units that are not zero.
    fn life(&mut self, seconds: u32) {
        let units = [
            (31_536_000, b'y'),
            (604_800, b'w'),
            (86400, b'd'),
            (3600, b'h'),
            (60, b'm'),
            (1, b's'),
        ];
        let mut rest = seconds;
        for (unit, letter) in units {
            if rest >= unit || seconds == 0 && unit == 1 {
                self.o.dec(rest / unit);
                self.o.c(letter);
                rest %= unit;
            }
        }
    }
}
