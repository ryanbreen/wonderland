//! ICMP (RFC 792 and its extensions), and ICMPv6 with neighbor discovery and multicast listeners
//! (RFC 4443, RFC 4861, RFC 8106, RFC 2710, and RFC 3810).
use super::{
    ip::{corrected, float, Hosts},
    *,
};

const UNREACHABLE: [&str; 16] = [
    "net % unreachable",
    "host % unreachable",
    "",
    "",
    "% unreachable - need to frag",
    "% unreachable - source route failed",
    "net % unreachable - unknown",
    "host % unreachable - unknown",
    "% unreachable - source host isolated",
    "net % unreachable - admin prohibited",
    "host % unreachable - admin prohibited",
    "net % unreachable - tos prohibited",
    "host % unreachable - tos prohibited",
    "host % unreachable - admin prohibited filter",
    "host % unreachable - host precedence violation",
    "host % unreachable - precedence cutoff",
];

impl Show {
    pub(super) fn icmp(&mut self, p: Part<'_>, h: &Hosts) -> Done {
        self.proto = "icmp";
        self.broken = p.d.len() < 8;
        let start = self.o.0.len();
        self.o.s("ICMP ");
        if let Err(cut) = self.icmp_message(p) {
            // Half a message is not shown.
            self.o.0.truncate(start);
            return Err(cut);
        }
        self.o.s(", length ");
        self.o.dec(p.len as u64);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        if !self.opt.no_sums && !h.fragment && p.d.len() >= p.len {
            let left = sum(&[p.d]);
            if left != 0 {
                let there = p.u16(2)?;
                say!(
                    self,
                    " (wrong icmp cksum {there:x} (->{:x})!)",
                    corrected(there, left)
                );
            }
        }
        let kind = p.u8(0)?;
        if matches!(kind, 3 | 4 | 5 | 11 | 12) {
            let mut inner = p.skip(8);
            let mut extension = p.skip(136);
            let stated = usize::from(p.u8(5)?) * 4;
            let extended = matches!(kind, 3 | 11 | 12) && p.len > 136;
            if extended {
                // Many routers leave the length out, and put it behind the first 128 bytes.
                let there = p.skip(8 + stated);
                if stated > 0 && there.len > 0 && there.u8(0)? >> 4 == 2 {
                    extension = there;
                }
                inner = inner.limit(p.len - 8 - extension.len);
            }
            self.o.s("\n\t");
            // The packet inside may be as long as it says: only its beginning is here.
            let stated = inner.size(2).unwrap_or(inner.len);
            if self
                .ipv4(Part {
                    d: inner.d,
                    len: stated,
                })
                .is_err()
            {
                self.cut();
            }
            self.proto = "icmp";
            if extended {
                self.icmp_extension(extension)?;
            }
        }
        Ok(())
    }

    fn icmp_message(&mut self, p: Part<'_>) -> Done {
        let kind = p.u8(0)?;
        // The destination of the packet that this one is about.
        let about = |show: &mut Self, text: &str| {
            let (before, after) = text.split_once('%').unwrap_or((text, ""));
            show.o.s(before);
            show.ip4(p.array(24)?);
            show.o.s(after);
            Ok(())
        };
        match kind {
            0 | 8 => {
                self.o.s(if kind == 8 {
                    "echo request, id "
                } else {
                    "echo reply, id "
                });
                self.o.dec(p.u16(4)?);
                self.o.s(", seq ");
                self.o.dec(p.u16(6)?);
            }
            3 => {
                let code = p.u8(1)?;
                match code {
                    2 => {
                        let protocol = p.u8(17)?;
                        about(self, "% protocol ")?;
                        say!(self, "{protocol} unreachable");
                    }
                    3 => {
                        let protocol = p.u8(17)?;
                        let ports = p.skip(8 + usize::from(p.u8(8)? & 15) * 4);
                        let port = ports.u16(2)?;
                        about(self, "% ")?;
                        match protocol {
                            6 | 17 => {
                                self.o.s(if protocol == 6 {
                                    "tcp port "
                                } else {
                                    "udp port "
                                });
                                self.port(protocol == 6, port);
                            }
                            _ => say!(self, "protocol {protocol} port {port}"),
                        }
                        self.o.s(" unreachable");
                    }
                    _ => match UNREACHABLE.get(usize::from(code)) {
                        Some(text) => about(self, text)?,
                        None => {
                            about(self, "% unreachable - #")?;
                            self.o.dec(code);
                        }
                    },
                }
                if code == 4 && p.u16(6)? != 0 {
                    say!(self, " (mtu {})", p.u16(6)?);
                }
            }
            4 => self.o.s("source quench"),
            5 => {
                match p.u8(1)? {
                    0 => about(self, "redirect % to net ")?,
                    1 => about(self, "redirect % to host ")?,
                    2 => about(self, "redirect-tos % to net ")?,
                    3 => about(self, "redirect-tos % to host ")?,
                    code => {
                        say!(self, "redirect-#{code} ");
                        about(self, "% to ")?;
                    }
                }
                self.ip4(p.array(4)?);
            }
            9 => {
                self.o.s("router advertisement lifetime ");
                let seconds = p.u16(6)?;
                match seconds {
                    0..60 => self.o.dec(seconds),
                    60..3600 => say!(self, "{}:{:02}", seconds / 60, seconds % 60),
                    _ => say!(
                        self,
                        "{}:{:02}:{:02}",
                        seconds / 3600,
                        seconds / 60 % 60,
                        seconds % 60
                    ),
                }
                let (count, size) = (p.u8(4)?, p.u8(5)?);
                say!(self, " {count}:");
                if size != 2 {
                    say!(self, " [size {size}]");
                } else {
                    for i in 0..usize::from(count) {
                        let address = p.array(8 + 8 * i)?;
                        let preference = p.u32(12 + 8 * i)?;
                        self.o.s(" {");
                        self.ip4(address);
                        say!(self, " {preference}}}");
                    }
                }
            }
            10 => self.o.s("router solicitation"),
            11 => match p.u8(1)? {
                0 => self.o.s("time exceeded in-transit"),
                1 => self.o.s("ip reassembly time exceeded"),
                code => say!(self, "time exceeded-#{code}"),
            },
            12 => match p.u8(1)? {
                0 => say!(self, "parameter problem - octet {}", p.u8(4)?),
                code => say!(self, "parameter problem - code {code}"),
            },
            13 | 14 => {
                self.o.s(if kind == 13 {
                    "time stamp query id "
                } else {
                    "time stamp reply id "
                });
                say!(self, "{} seq {}", p.u16(4)?, p.u16(6)?);
                if kind == 14 {
                    for (name, at) in [(": org ", 8), (", recv ", 12), (", xmit ", 16)] {
                        let ms = p.u32(at)?;
                        let (h, m, s) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
                        say!(self, "{name}{h:02}:{m:02}:{s:02}.{:03}", ms % 1000);
                    }
                }
            }
            15 => self.o.s("information request"),
            16 => self.o.s("information reply"),
            17 => self.o.s("address mask request"),
            18 => say!(self, "address mask is 0x{:08x}", p.u32(8)?),
            _ => say!(self, "type-#{kind}"),
        }
        Ok(())
    }

    /// Objects behind the packet, such as the labels that it had (RFC 4884 and RFC 4950).
    fn icmp_extension(&mut self, p: Part<'_>) -> Done {
        if p.len < 8 {
            return Ok(());
        }
        let version = p.u8(0)? >> 4;
        say!(self, "\n\tICMP Multi-Part extension v{version}");
        if version != 2 {
            self.o.s(", packet not supported");
            return Ok(());
        }
        let right = sum(&[p.d]) == 0;
        say!(
            self,
            ", checksum 0x{:04x} ({}), length {}",
            p.u16(2)?,
            if right { "correct" } else { "incorrect" },
            p.len
        );
        let mut at = 4;
        while at + 4 <= p.len {
            let (size, class, kind) = (p.size(at)?, p.u8(at + 2)?, p.u8(at + 3)?);
            let name = match class {
                1 => "MPLS Stack Entry",
                2 => "Interface Identification",
                _ => "unknown",
            };
            say!(
                self,
                "\n\t  {name} Object ({class}), Class-Type: {kind}, length {size}"
            );
            if size < 4 {
                break;
            }
            let object = p.slice(at + 4, size - 4);
            object.need(object.len)?;
            match (class, kind) {
                (1, 1) => {
                    for (i, entry) in object.d.chunks_exact(4).enumerate() {
                        let entry = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]);
                        self.o.s(if i == 0 {
                            "\n\t    label "
                        } else {
                            "\n\t    label "
                        });
                        say!(self, "{}, tc {}", entry >> 12, entry >> 9 & 7);
                        if entry & 0x100 != 0 {
                            self.o.s(", [S]");
                        }
                        say!(self, ", ttl {}", entry & 255);
                    }
                }
                _ => self.dump_under("\n\t    ", object, usize::MAX),
            }
            at += size;
        }
        Ok(())
    }

    pub(super) fn icmp6(&mut self, p: Part<'_>, h: &Hosts) -> Done {
        self.proto = "icmp6";
        let verbose = self.opt.verbose;
        if verbose > 0 && !self.opt.no_sums && !h.fragment && p.d.len() >= p.len && p.len >= 4 {
            let left = h.sum(58, p, p.len);
            if left == 0 {
                self.o.s("[icmp6 sum ok] ");
            } else {
                let there = p.u16(2)?;
                say!(
                    self,
                    "[bad icmp6 cksum 0x{there:04x} -> 0x{:04x}!] ",
                    corrected(there, left)
                );
            }
        }
        self.o.s("ICMP6, ");
        let kind = p.u8(0)?;
        let name = match kind {
            1 => "destination unreachable",
            2 => "packet too big",
            3 => "time exceeded in-transit",
            4 => "parameter problem",
            128 => "echo request",
            129 => "echo reply",
            130 => "multicast listener query",
            131 => "multicast listener report",
            132 => "multicast listener done",
            133 => "router solicitation",
            134 => "router advertisement",
            135 => "neighbor solicitation",
            136 => "neighbor advertisement",
            137 => "redirect",
            143 => "multicast listener report v2",
            _ => {
                say!(self, "unknown icmp6 type ({kind}), length {}", p.len);
                if verbose < 2 {
                    self.dump_under("\n\t", p, usize::MAX);
                }
                return Ok(());
            }
        };
        self.o.s(name);
        let detailed = verbose > 0 && matches!(kind, 133..=137);
        if detailed {
            say!(self, ", length {}", p.len);
        }
        let code = p.u8(1)?;
        match kind {
            1 => {
                p.need(8)?;
                let about = p.skip(8);
                match code {
                    0 | 1 | 3 => {
                        let to = about.array(24)?;
                        self.o.s(match code {
                            0 => ", unreachable route ",
                            1 => ",  unreachable prohibited ",
                            _ => ", unreachable address ",
                        });
                        self.ip6(to);
                    }
                    2 => {
                        let (from, to) = (about.array(8)?, about.array(24)?);
                        self.o.s(", beyond scope ");
                        self.ip6(to);
                        self.o.s(", source address ");
                        self.ip6(from);
                    }
                    4 => {
                        self.o.s(", unreachable port");
                        self.unreachable_port(about)?;
                    }
                    _ => {
                        say!(self, ", unknown unreach code ({code})");
                        if verbose < 2 {
                            self.dump_under("\n\t", p, usize::MAX);
                        }
                        return Ok(());
                    }
                }
            }
            2 => say!(self, ", mtu {}", p.u32(4)?),
            3 => match code {
                0 => {
                    let to = p.array(32)?;
                    self.o.s(" for ");
                    self.ip6(to);
                }
                1 => self.o.s(" (reassembly)"),
                _ => say!(self, ", unknown code ({code})"),
            },
            4 => {
                let octet = p.u32(4)?;
                match code {
                    0 => say!(self, ", erroneous - octet {octet}"),
                    1 => say!(self, ", next header - octet {octet}"),
                    2 => say!(self, ", option - octet {octet}"),
                    3 => say!(self, ", incomplete header chain - octet {octet}"),
                    _ => say!(self, ", code-#{code}"),
                }
            }
            128 | 129 => {
                self.o.s(", id ");
                self.o.dec(p.u16(4)?);
                self.o.s(", seq ");
                self.o.dec(p.u16(6)?);
            }
            130 if p.len >= 28 => self.listener_query(p)?,
            130..=132 => {
                let group = p.array(8)?;
                say!(self, "max resp delay: {} addr: ", p.u16(4)?);
                self.ip6(group);
            }
            133 if detailed => self.neighbor_options(p, 8)?,
            134 if detailed => {
                p.need(16)?;
                say!(self, "\n\thop limit {}, Flags ", p.u8(4)?);
                let flags = p.u8(5)?;
                self.flags(
                    flags.into(),
                    &[
                        (0x80, "managed"),
                        (0x40, "other stateful"),
                        (0x20, "home agent"),
                    ],
                );
                say!(
                    self,
                    ", pref {}, router lifetime {}s",
                    PREFERENCES[usize::from(flags >> 3 & 3)],
                    p.u16(6)?
                );
                say!(
                    self,
                    ", reachable time {}ms, retrans timer {}ms",
                    p.u32(8)?,
                    p.u32(12)?
                );
                self.neighbor_options(p, 16)?;
            }
            135 | 136 => {
                let target = p.array(8)?;
                self.o.s(if kind == 135 {
                    ", who has "
                } else {
                    ", tgt is "
                });
                self.ip6(target);
                if detailed {
                    if kind == 136 {
                        self.o.s(", Flags ");
                        let names = [
                            (0x8000_0000, "router"),
                            (0x4000_0000, "solicited"),
                            (0x2000_0000, "override"),
                        ];
                        self.flags(p.u32(4)?, &names);
                    }
                    self.neighbor_options(p, 24)?;
                }
            }
            137 => {
                let (to, about) = (p.array(8)?, p.array(24)?);
                self.o.s(", ");
                self.ip6(about);
                self.o.s(" to ");
                self.ip6(to);
                if detailed {
                    self.neighbor_options(p, 40)?;
                }
            }
            143 => self.listener_report(p)?,
            _ => {}
        }
        if verbose == 0 {
            self.o.s(", length ");
            self.o.dec(p.len as u64);
        }
        Ok(())
    }

    /// The port that a packet wanted, behind all of its extension headers.
    fn unreachable_port(&mut self, p: Part<'_>) -> Done {
        let to: [u8; 16] = p.array(24)?;
        let mut protocol = p.u8(6)?;
        let mut at = 40;
        loop {
            match protocol {
                0 | 43 | 60 => {
                    protocol = p.u8(at)?;
                    at += (usize::from(p.u8(at + 1)?) + 1) * 8;
                }
                44 => {
                    protocol = p.u8(at)?;
                    at += 8;
                }
                _ => break,
            }
        }
        let port = p.u16(at + 2)?;
        self.o.s(", ");
        self.ip6(to);
        match protocol {
            6 | 17 => {
                self.o.s(if protocol == 6 {
                    " tcp port "
                } else {
                    " udp port "
                });
                self.port(protocol == 6, port);
            }
            _ => say!(self, " protocol {protocol} port {port} "),
        }
        Ok(())
    }

    fn neighbor_options(&mut self, whole: Part<'_>, mut at: usize) -> Done {
        const NAMES: &[(u32, &str)] = &[
            (1, "source link-address"),
            (2, "destination link-address"),
            (3, "prefix info"),
            (4, "redirected header"),
            (5, "mtu"),
            (7, "advertisement interval"),
            (8, "homeagent information"),
            (24, "route info"),
            (25, "rdnss"),
            (31, "dnssl"),
        ];
        while at < whole.len {
            let (kind, units) = (whole.u8(at)?, usize::from(whole.u8(at + 1)?));
            if units == 0 {
                return Err(Cut);
            }
            let size = units * 8;
            whole.need(at + size)?;
            let p = whole.slice(at, size);
            self.o.s("\n\t  ");
            self.named(NAMES, kind, "unknown");
            say!(self, " option ({kind}), length {size} ({units}): ");
            match kind {
                1 | 2 => self.mac(p.skip(2).d),
                3 => {
                    let prefix = p.array(16)?;
                    self.ip6(prefix);
                    say!(self, "/{}, Flags ", p.u8(2)?);
                    self.flags(
                        p.u8(3)?.into(),
                        &[(0x80, "onlink"), (0x40, "auto"), (0x20, "router")],
                    );
                    self.o.s(", valid time ");
                    self.lifetime(p.u32(4)?);
                    self.o.s(", pref. time ");
                    self.lifetime(p.u32(8)?);
                }
                5 => say!(self, " {}", p.u32(4)?),
                7 => say!(self, " {}ms", p.u32(4)?),
                8 => say!(self, " preference {}, lifetime {}", p.u16(4)?, p.u16(6)?),
                24 => {
                    let mut prefix = [0; 16];
                    let there = &p.skip(8).limit(16).d;
                    prefix[..there.len()].copy_from_slice(there);
                    self.o.c(b' ');
                    self.ip6(prefix);
                    say!(
                        self,
                        "/{}, pref={}",
                        p.u8(2)?,
                        PREFERENCES[usize::from(p.u8(3)? >> 3 & 3)]
                    );
                    self.o.s(", lifetime=");
                    self.lifetime(p.u32(4)?);
                }
                25 => {
                    self.o.s(" lifetime ");
                    self.lifetime(p.u32(4)?);
                    self.o.c(b',');
                    for i in 0..(size - 8) / 16 {
                        self.o.s(" addr: ");
                        self.ip6(p.array(8 + 16 * i)?);
                    }
                }
                31 => {
                    self.o.s(" lifetime ");
                    self.lifetime(p.u32(4)?);
                    self.o.s(", domain(s):");
                    let mut next = 8;
                    while next < size && p.u8(next)? != 0 {
                        self.o.c(b' ');
                        next = self.dns_name(p, next)?;
                    }
                }
                4 if self.opt.verbose == 1 => {}
                4 => self.dump_under("\n\t    ", whole.skip(40), size),
                _ if self.opt.verbose == 1 => {
                    self.dump_under("\n\t  ", p.skip(2), usize::MAX);
                    return Ok(());
                }
                _ => {}
            }
            if kind == 4 && self.opt.verbose == 1 {
                self.dump_under("\n\t    ", whole.skip(40), size);
            }
            if self.opt.verbose > 1 {
                self.dump_under("\n\t    ", p.skip(2), usize::MAX);
            }
            at += size;
        }
        Ok(())
    }
    fn lifetime(&mut self, seconds: u32) {
        if seconds == u32::MAX {
            self.o.s("infinity");
        } else {
            say!(self, "{seconds}s");
        }
    }

    fn listener_query(&mut self, p: Part<'_>) -> Done {
        self.o.s(" v2");
        let code = p.u16(4)?;
        let delay = if code < 32768 {
            code.into()
        } else {
            (u32::from(code & 0xfff) | 0x1000) << ((code >> 12 & 7) + 3)
        };
        if self.opt.verbose > 0 {
            say!(self, " [max resp delay={delay}]");
        }
        let group = p.array(8)?;
        self.o.s(" [gaddr ");
        self.ip6(group);
        if self.opt.verbose > 0 {
            let flags = p.u8(24)?;
            if flags & 8 != 0 {
                self.o.s(" sflag");
            }
            if flags & 7 != 0 {
                say!(self, " robustness={}", flags & 7);
            }
            say!(self, " qqi={}", float(p.u8(25)?, 4));
        }
        let sources = p.size(26)?;
        if sources > 0 {
            if p.len < 28 + 16 * sources {
                say!(self, " [invalid number of sources]");
            } else if self.opt.verbose > 1 {
                self.sources(p, 28, sources)?;
            } else {
                say!(self, ", {sources} source(s)");
            }
        }
        self.o.c(b']');
        Ok(())
    }
    fn sources(&mut self, p: Part<'_>, at: usize, count: usize) -> Done {
        self.o.s(" {");
        for i in 0..count {
            let source = p.array(at + 16 * i)?;
            self.o.c(b' ');
            self.ip6(source);
        }
        self.o.s(" }");
        Ok(())
    }
    fn listener_report(&mut self, p: Part<'_>) -> Done {
        if p.len < 8 {
            say!(self, " [invalid len {}]", p.len);
            return Ok(());
        }
        let groups = p.size(6)?;
        say!(self, ", {groups} group record(s)");
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let mut at = 8;
        for _ in 0..groups {
            if p.len < at + 20 {
                self.o.s(" [invalid number of groups]");
                break;
            }
            let group = p.array(at + 4)?;
            self.o.s(" [gaddr ");
            self.ip6(group);
            self.o.c(b' ');
            self.group_kind(p.u8(at)?, " [v2-report-#%]");
            let sources = p.size(at + 2)?;
            if p.len < at + 20 + 16 * sources {
                say!(self, " [invalid number of sources {sources}]");
                break;
            }
            if self.opt.verbose == 1 {
                say!(self, ", {sources} source(s)");
            } else {
                self.sources(p, at + 20, sources)?;
            }
            at += 20 + 16 * sources;
            self.o.c(b']');
        }
        Ok(())
    }
}

const PREFERENCES: [&str; 4] = ["medium", "high", "*reserved*", "low"];
