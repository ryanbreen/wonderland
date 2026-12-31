//! PIM, by which routers settle who sends what to groups (RFC 7761), with what its dense mode
//! (RFC 3973) and its bidirectional trees (RFC 5015) add to it. The options of its greeting are
//! those that IANA lists.
use super::{ip::Hosts, *};

const TYPES: &[(u32, &str)] = &[
    (0, "Hello"),
    (1, "Register"),
    (2, "Register Stop"),
    (3, "Join / Prune"),
    (4, "Bootstrap"),
    (5, "Assert"),
    (6, "Graft"),
    (7, "Graft Acknowledgement"),
    (8, "Candidate RP Advertisement"),
    (9, "Prune Refresh"),
    (10, "DF Election"),
    (11, "ECMP Redirect"),
];
const OPTIONS: &[(u32, &str)] = &[
    (1, "Hold Time"),
    (2, "LAN Prune Delay"),
    (18, "DR Priority (Old)"),
    (19, "DR Priority"),
    (20, "Generation ID"),
    (21, "State Refresh Capability"),
    (22, "Bi-Directional Capability"),
    (24, "Address List"),
    (65001, "Address List (Old)"),
];
const ELECTION: &[(u32, &str)] = &[(1, "Offer"), (2, "Winner"), (3, "Backoff"), (4, "Pass")];

/// How an address is written: alone, for a group, or for a source.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Unicast,
    Group,
    Source,
}

impl Show {
    pub(super) fn pim(&mut self, p: Part<'_>, h: &Hosts) -> Done {
        self.proto = "pimv2";
        let first = p.u8(0)?;
        let (version, kind) = (first >> 4, first & 15);
        say!(self, "PIMv{version}, ");
        let verbose = self.opt.verbose > 0;
        if version != 2 || !verbose {
            if version == 2 {
                self.named(TYPES, kind, "Unknown Type");
                self.o.s(", ");
            }
            say!(self, "length {}", p.len);
            return Ok(());
        }
        say!(self, "length {}\n\t", p.len);
        self.named(TYPES, kind, "Unknown Type");
        for least in [2, 4] {
            if p.len < least {
                say!(self, "[length {} < {least}]", p.len);
                return self.invalid();
            }
        }
        // The first documents had the length of an address in front of all of them instead of
        // the kind in front of each.
        let old = kind != 10 && p.u8(1)? & 15 != 0;
        if old {
            self.o.s(", RFC2117-encoding");
        }
        let there = p.u16(2)?;
        say!(self, ", cksum 0x{there:04x} ");
        self.o.s(if there == 0 || p.d.len() < p.len {
            "(unverified)"
        } else if pim_sum(h, p) == 0 || (kind == 1 && pim_sum(h, p.limit(8)) == 0) {
            "(correct)"
        } else {
            "(incorrect)"
        });
        let rest = p.skip(4);
        match kind {
            0 => self.pim_hello(rest),
            1 => self.pim_register(rest),
            _ if old => Ok(()),
            2 => {
                self.o.s(" group=");
                let rest = self.pim_address(rest, Form::Group)?;
                self.o.s(" source=");
                self.pim_address(rest, Form::Unicast).map(|_| ())
            }
            3 | 6 | 7 => self.pim_join(rest),
            4 => self.pim_bootstrap(rest),
            5 => {
                self.o.s(" group=");
                let rest = self.pim_address(rest, Form::Group)?;
                self.o.s(" src=");
                let rest = self.pim_address(rest, Form::Unicast)?;
                self.pim_metric(rest)
            }
            8 => {
                let (count, priority, hold) = (rest.u8(0)?, rest.u8(1)?, rest.u16(2)?);
                say!(self, " prefix-cnt={count} prio={priority} holdtime=");
                self.pim_time(hold);
                self.o.s(" RP=");
                let mut rest = self.pim_address(rest.skip(4), Form::Unicast)?;
                for i in 0..count {
                    if rest.len == 0 {
                        break;
                    }
                    say!(self, " Group{i}=");
                    rest = self.pim_address(rest, Form::Group)?;
                }
                Ok(())
            }
            9 => {
                self.o.s(" grp=");
                let rest = self.pim_address(rest, Form::Group)?;
                self.o.s(" src=");
                let rest = self.pim_address(rest, Form::Unicast)?;
                self.o.s(" originator=");
                let rest = self.pim_address(rest, Form::Unicast)?;
                self.pim_metric(rest)?;
                let (mask, ttl, flags) = (rest.u8(8)?, rest.u8(9)?, rest.u8(10)?);
                say!(self, " masklen={mask} ttl={ttl} flags ");
                let names = [
                    (0x80, "prune indicator"),
                    (0x40, "prune now"),
                    (0x20, "assert override"),
                ];
                self.flags(flags.into(), &names);
                self.o.s(" interval ");
                self.pim_time(rest.u8(11)?.into());
                Ok(())
            }
            10 => self.pim_election(p.u8(1)? >> 4, rest),
            _ => {
                say!(self, " [type {kind}]");
                Ok(())
            }
        }
    }
    /// Seconds as `1h2m3s`, without what is 0.
    fn pim_time(&mut self, seconds: u16) {
        let parts = [
            (seconds / 3600, b'h'),
            (seconds / 60 % 60, b'm'),
            (seconds % 60, b's'),
        ];
        if seconds == 0 {
            self.o.s("0s");
        }
        for (n, unit) in parts.into_iter().filter(|(n, _)| *n > 0) {
            self.o.dec(n);
            self.o.c(unit);
        }
    }
    fn pim_hello(&mut self, p: Part<'_>) -> Done {
        let mut rest = p;
        while rest.len > 0 {
            let (kind, size) = (rest.u16(0)?, rest.size(2)?);
            self.o.s("\n\t  ");
            self.named(OPTIONS, kind, "Unknown");
            say!(self, " Option ({kind}), length {size}, Value: ");
            if size > rest.len - 4 {
                return Err(Cut);
            }
            let data = rest.slice(4, size);
            data.need(size)?;
            let right = match kind {
                1 => size == 2,
                2 | 20 | 21 => size == 4,
                18 | 19 => size == 0 || size == 4,
                _ => true,
            };
            if !right {
                let wanted = if kind == 1 { 2 } else { 4 };
                say!(self, "[option length {size} != {wanted}]");
                self.invalid()?;
            }
            match kind {
                _ if !right => {}
                1 => self.pim_time(data.u16(0)?),
                2 => {
                    let delay = data.u16(0)?;
                    say!(
                        self,
                        "\n\t    T-bit={}, LAN delay {}ms, Override interval {}ms",
                        delay >> 15,
                        delay & 0x7fff,
                        data.u16(2)?
                    );
                }
                18 | 19 if size == 0 => self.o.s("Bi-Directional Capability (Old)"),
                18 | 19 => self.o.dec(data.u32(0)?),
                20 => say!(self, "0x{:08x}", data.u32(0)?),
                21 => {
                    say!(self, "v{}, interval ", data.u8(0)?);
                    self.pim_time(data.u8(1)?.into());
                    if data.u16(2)? != 0 {
                        say!(self, " ?0x{:04x}?", data.u16(2)?);
                    }
                }
                22 => {}
                24 | 65001 => {
                    let mut rest = data;
                    while rest.len > 0 {
                        if rest.len < data.len {
                            self.o.s(", ");
                        }
                        rest = self.pim_address(rest, Form::Unicast)?;
                    }
                }
                _ if self.opt.verbose < 2 => self.dump_under("\n\t    ", data, size),
                _ => {}
            }
            if self.opt.verbose > 1 && right {
                self.dump_under("\n\t    ", data, size);
            }
            rest = rest.skip(4 + size);
        }
        Ok(())
    }
    fn pim_register(&mut self, p: Part<'_>) -> Done {
        self.o.s(", Flags [ ");
        self.o.s(match p.u8(0)? >> 6 {
            0 => "none",
            1 => "Null",
            2 => "Border",
            _ => "Border, Null",
        });
        self.o.s(" ]\n\t");
        let inner = p.skip(4);
        match inner.u8(0)? >> 4 {
            // What says that a source is still there, with no more than its addresses.
            0 => {
                let (from, to) = (inner.array(12)?, inner.array(16)?);
                self.o.s("IP-Null-header ");
                self.ip4(from);
                self.o.s(" > ");
                self.ip4(to);
                Ok(())
            }
            4 => self.deeper(|show| show.ipv4(inner)),
            6 => self.deeper(|show| show.ipv6(inner)),
            version => {
                say!(self, "IP ver {version}");
                Ok(())
            }
        }
    }
    fn pim_join(&mut self, p: Part<'_>) -> Done {
        self.o.s(", upstream-neighbor: ");
        let rest = self.pim_address(p, Form::Unicast)?;
        let (count, hold) = (rest.u8(1)?, rest.u16(2)?);
        say!(self, "\n\t  {count} group(s), holdtime: ");
        if hold == 0xffff {
            self.o.s("infinite");
        } else {
            self.pim_time(hold);
        }
        let mut rest = rest.skip(4);
        for i in 1..=count {
            say!(self, "\n\t    group #{i}: ");
            rest = self.pim_address(rest, Form::Group)?;
            let (joined, pruned) = (rest.u16(0)?, rest.u16(2)?);
            say!(
                self,
                ", joined sources: {joined}, pruned sources: {pruned}"
            );
            rest = rest.skip(4);
            for (what, count) in [("joined", joined), ("pruned", pruned)] {
                for i in 1..=count {
                    say!(self, "\n\t      {what} source #{i}: ");
                    rest = self.pim_address(rest, Form::Source)?;
                }
            }
        }
        Ok(())
    }
    fn pim_bootstrap(&mut self, p: Part<'_>) -> Done {
        say!(
            self,
            " tag={:x} hashmlen={} BSRprio={} BSR=",
            p.u16(0)?,
            p.u8(2)?,
            p.u8(3)?
        );
        let mut rest = self.pim_address(p.skip(4), Form::Unicast)?;
        for i in 0.. {
            if rest.len == 0 {
                break;
            }
            say!(self, " (group{i}: ");
            rest = self.pim_address(rest, Form::Group)?;
            let count = rest.u8(1)?;
            say!(self, " RPcnt={} FRPcnt={count}", rest.u8(0)?);
            rest = rest.skip(4);
            for i in 0..count {
                if rest.len == 0 {
                    break;
                }
                say!(self, " RP{i}=");
                rest = self.pim_address(rest, Form::Unicast)?;
                self.o.s(",holdtime=");
                self.pim_time(rest.u16(0)?);
                say!(self, ",prio={}", rest.u8(2)?);
                rest = rest.skip(4);
            }
            self.o.c(b')');
        }
        Ok(())
    }
    fn pim_metric(&mut self, p: Part<'_>) -> Done {
        let preference = p.u32(0)?;
        if preference >> 31 != 0 {
            self.o.s(" RPT");
        }
        let metric = p.u32(4)?;
        say!(self, " pref={} metric={metric}", preference & 0x7fff_ffff);
        Ok(())
    }
    /// Who forwards for a shared tree on this link (RFC 5015, section 3.7).
    fn pim_election(&mut self, kind: u8, p: Part<'_>) -> Done {
        self.o.s("\n\t  ");
        self.named(ELECTION, kind, "Unknown");
        self.o.s(", rpa=");
        let rest = self.pim_address(p, Form::Unicast)?;
        say!(
            self,
            " sender pref={} sender metric={}",
            rest.u32(0)?,
            rest.u32(4)?
        );
        let rest = rest.skip(8);
        let other = match kind {
            3 => "offer",
            4 => "new winner",
            _ => return Ok(()),
        };
        say!(self, "\n\t  {other} addr=");
        let rest = self.pim_address(rest, Form::Unicast)?;
        say!(
            self,
            " {other} pref={} {other} metric={}",
            rest.u32(0)?,
            rest.u32(4)?
        );
        if kind == 3 {
            say!(self, " interval {}ms", rest.u16(8)?);
        }
        Ok(())
    }
    /// An address, and what stands behind it.
    fn pim_address<'a>(&mut self, p: Part<'a>, form: Form) -> Done<Part<'a>> {
        let (family, encoding) = (p.u8(0)?, p.u8(1)?);
        let size = match (family, encoding) {
            (1, 0) => 4,
            (2, 0) => 16,
            _ => return Err(Cut),
        };
        if form == Form::Unicast {
            self.pim_host(p.get(2, size)?);
            return Ok(p.skip(2 + size));
        }
        let (flags, mask) = (p.u8(2)?, p.u8(3)?);
        self.pim_host(p.get(4, size)?);
        if usize::from(mask) != size * 8 {
            say!(self, "/{mask}");
        }
        if form == Form::Group && flags != 0 {
            say!(self, "(0x{flags:02x})");
        }
        if form == Form::Source && flags != 0 {
            self.o.c(b'(');
            for (bit, name) in [(4, b'S'), (2, b'W'), (1, b'R')] {
                if flags & bit != 0 {
                    self.o.c(name);
                }
            }
            if flags & 0xf8 != 0 {
                say!(self, "+0x{flags:02x}");
            }
            self.o.c(b')');
        }
        Ok(p.skip(4 + size))
    }
    fn pim_host(&mut self, address: &[u8]) {
        if let Ok(four) = address.try_into() {
            self.ip4(four);
        } else if let Ok(six) = address.try_into() {
            self.ip6(six);
        }
    }
}

/// The checksum, which over IPv6 covers the addresses too. It is 0 if the one in the packet is
/// right.
fn pim_sum(h: &Hosts, p: Part<'_>) -> u16 {
    if h.is_six() {
        h.sum(103, p, p.len)
    } else {
        sum(&[p.d])
    }
}
