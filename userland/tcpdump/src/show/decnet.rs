//! DECnet Phase IV: the routing layer (DNA Phase IV Routing Layer Functional Specification, version 2.0.0) and the
//! logical links of NSP above it (DNA NSP Functional Specification, version 3.2.0). Numbers have their low byte first.
use super::*;

/// Why a link ends. The numbers were seen from outside, in what a packaged program says of them.
const REASONS: &[(u32, &str)] = &[
    (0, "object rejected connect"),
    (1, "insufficient resources"),
    (2, "unrecognized node name"),
    (3, "node is shutting down"),
    (4, "unrecognized object"),
    (5, "invalid object name format"),
    (6, "object too busy"),
    (7, "protocol error discovered"),
    (8, "third party abort"),
    (9, "user abort"),
    (10, "invalid node name format"),
    (11, "local node shutting down"),
    (32, "insufficient local resources"),
    (33, "insufficient remote user resources"),
    (34, "invalid access control information"),
    (36, "bad ACCOUNT information"),
    (38, "no response from object"),
    (39, "node unreachable"),
    (41, "no link terminate"),
    (42, "disconnect complete"),
    (43, "bad image data in connect"),
];

fn low(p: Part<'_>, at: usize) -> Done<u16> {
    p.array(at).map(u16::from_le_bytes)
}

impl Show {
    /// A packet on Ethernet, with its length in front.
    pub(super) fn decnet(&mut self, whole: Part<'_>) -> Done {
        self.proto = "decnet";
        let done = self.decnet_packet(whole);
        // A space ends most of what is said, and the mark of a cut has its own.
        if done.is_err() && self.o.0.last() == Some(&b' ') {
            self.o.0.pop();
        }
        done
    }
    fn decnet_packet(&mut self, whole: Part<'_>) -> Done {
        let size = usize::from(low(whole, 0)?);
        if size > whole.len - 2 {
            say!(self, " (pktlen {size} > {})", whole.len - 2);
            return self.invalid();
        }
        let mut p = whole.skip(2).limit(size);
        if p.u8(0)? & 0x80 != 0 {
            // Bytes for nothing, and their number with this one.
            let pad = usize::from(p.u8(0)? & 0x7f);
            if pad == 0 || pad >= p.len {
                say!(self, " (padding {pad})");
                return self.invalid();
            }
            if self.opt.verbose > 0 {
                say!(self, "[pad:{pad}] ");
            }
            p = p.skip(pad);
        }
        let flags = p.u8(0)?;
        if flags & 0x40 != 0 {
            self.o.s("future-version-decnet");
            self.undecoded(whole);
            return Ok(());
        }
        if flags & 1 != 0 {
            return self.decnet_control(p, flags >> 1 & 7);
        }
        let (to, from, visits, header) = match flags & 7 {
            2 => (low(p, 1)?, low(p, 3)?, p.u8(5)? & 63, 6),
            // Only the last two bytes of the six are no constant.
            6 => (low(p, 7)?, low(p, 15)?, p.u8(18)?, 21),
            _ => {
                self.o.s("unknown message flags under mask");
                self.undecoded(whole);
                return Ok(());
            }
        };
        self.decnet_node(from);
        self.o.s(" > ");
        self.decnet_node(to);
        say!(self, " {size} ");
        if self.opt.verbose > 0 {
            for (bit, name) in [(8, "RQR "), (16, "RTS "), (32, "IE ")] {
                if flags & bit != 0 && (bit != 32 || header == 21) {
                    self.o.s(name);
                }
            }
            say!(self, "{visits} hops ");
        }
        p.need(header)?;
        self.nsp(p.skip(header))
    }
    /// An area and a node of it.
    fn decnet_node(&mut self, node: u16) {
        say!(self, "{}.{}", node >> 10, node & 1023);
    }

    fn decnet_kind(&mut self, flags: u8) {
        self.o.s(match flags & 3 {
            1 => " l2rout",
            2 => " l1rout",
            3 => " endnode",
            _ => " reserved-ntype?",
        });
        for (bit, name) in [(4, " verif"), (8, " reject"), (16, " vfailed")] {
            if flags & bit != 0 {
                self.o.s(name);
            }
        }
    }
    fn decnet_version(&mut self, p: Part<'_>, at: usize) -> Done {
        let version: [u8; 3] = p.array(at)?;
        say!(
            self,
            " vers {} eco {} ueco {}",
            version[0],
            version[1],
            version[2]
        );
        Ok(())
    }
    /// What routers and end nodes say of themselves and of the ways that they know.
    fn decnet_control(&mut self, p: Part<'_>, kind: u8) -> Done {
        let source = |show: &mut Self, at| -> Done {
            let node = low(p, at)?;
            show.o.s(" src ");
            show.decnet_node(node);
            Ok(())
        };
        match kind {
            0 => {
                self.o.s("init");
                let flags = p.u8(3)?;
                self.decnet_kind(flags & 7);
                if flags & 8 != 0 {
                    self.o.s(" blo");
                }
                source(self, 1)?;
                say!(self, " blksize {}", low(p, 4)?);
                self.decnet_version(p, 6)?;
                say!(self, " hello {}", low(p, 9)?);
            }
            1 | 2 => {
                self.o.s(if kind == 1 { "verification" } else { "test" });
                source(self, 1)?;
                if p.len > 3 {
                    let first = p.u8(3)?;
                    self.o.s(if kind == 1 { " fcnval" } else { " data" });
                    say!(self, " {first:o}");
                }
            }
            3 | 4 => {
                self.o.s(if kind == 3 {
                    "lev-1-routing"
                } else {
                    "lev-2-routing"
                });
                source(self, 1)?;
                self.o.c(b' ');
                self.decnet_routes(p, if kind == 3 { "ids" } else { "areas" })?;
            }
            5 | 6 => {
                self.o.s(if kind == 5 {
                    "router-hello"
                } else {
                    "endnode-hello"
                });
                let flags = p.u8(10)?;
                self.decnet_kind(flags);
                for (bit, name) in [(32, " nomcast"), (64, " blo")] {
                    if flags & bit != 0 {
                        self.o.s(name);
                    }
                }
                self.decnet_version(p, 1)?;
                source(self, 8)?;
                say!(self, " blksize {}", low(p, 11)?);
                if kind == 5 {
                    say!(self, " pri {}", p.u8(13)?);
                    say!(self, " hello {}", low(p, 15)?);
                } else {
                    let router = low(p, 26)?;
                    self.o.s(" rtr ");
                    self.decnet_node(router);
                    say!(self, " hello {}", low(p, 28)?);
                    if p.len > 31 {
                        say!(self, " data {}", p.u8(31)?);
                    }
                }
            }
            _ => {
                self.o.s("unknown control message");
                self.undecoded(p);
            }
        }
        Ok(())
    }
    /// How far it is to nodes or to areas: segments of a first one and one word for each. Neighbors with the same
    /// way are shown together. A checksum ends them.
    fn decnet_routes(&mut self, p: Part<'_>, what: &str) -> Done {
        let mut at = 4;
        while at + 2 < p.len {
            let count = usize::from(low(p, at)?);
            let first = u32::from(low(p, at + 2)?);
            at += 4;
            let mut i = 0;
            while i < count {
                let way = low(p, at + 2 * i)?;
                let mut end = i + 1;
                while end < count && low(p, at + 2 * end).is_ok_and(|other| other == way) {
                    end += 1;
                }
                say!(self, "{{{what} {}", first + i as u32);
                if end > i + 1 {
                    say!(self, "-{}", first + end as u32 - 1);
                }
                say!(self, " cost {} hops {}}} ", way & 1023, way >> 10 & 31);
                i = end;
            }
            at += 2 * count;
        }
        Ok(())
    }

    /// A message of a logical link.
    fn nsp(&mut self, p: Part<'_>) -> Done {
        self.proto = "nsp";
        let flags = p.u8(0)?;
        // An acknowledgment is all that has no source.
        if flags == 0x24 {
            say!(self, "conn-ack {}", low(p, 1)?);
            return Ok(());
        }
        let (to, from) = (low(p, 1)?, low(p, 3)?);
        let named = |show: &mut Self, name: &str| say!(show, "{name} {from}>{to} ");
        let kind = flags >> 2 & 3;
        let reserved = match (kind, flags >> 4 & 7) {
            (0, 1) => {
                named(self, "link-service");
                let at = self.nsp_number(p, ["ackdat", "nakdat"])?;
                let (what, count) = (p.u8(at)?, p.u8(at + 1)?);
                match (what >> 2, what & 3) {
                    (0, 3) => self.o.s("reserved-fcmod? 3"),
                    (0, change) => {
                        say!(self, "dat seg count {count} ");
                        self.o
                            .s(["", "donotsend-data ", "send-data "][usize::from(change)]);
                    }
                    (1, _) => say!(self, "intr req count {count} "),
                    _ => say!(self, "reserved-fcval-int? {what:x}"),
                }
                return Ok(());
            }
            (0, 3) => {
                self.o.s("intr ");
                return self.nsp_number(p, ["ackdat", "nakdat"]).map(|_| ());
            }
            (0, 5 | 7) => "subtype",
            (0, _) => {
                named(self, "data");
                return self.nsp_number(p, ["oack", "onak"]).map(|_| ());
            }
            (1, 0) => {
                named(self, "data-ack");
                return self.nsp_heard(p, ["oack", "onak"]).map(|_| ());
            }
            (1, 1) => {
                named(self, "ils-ack");
                return self.nsp_heard(p, ["ackdat", "nakdat"]).map(|_| ());
            }
            (1, _) => "acktype",
            (2, kind @ (1 | 2 | 6)) => {
                named(
                    self,
                    match kind {
                        1 => "conn-initiate",
                        2 => "conn-confirm",
                        _ => "retrans-conn-initiate",
                    },
                );
                let (services, version, size) = (p.u8(5)?, p.u8(6)?, low(p, 7)?);
                match services >> 2 & 3 {
                    1 => self.o.s("seg "),
                    2 => self.o.s("msg "),
                    _ => {}
                }
                let version = ["3.2", "3.1", "4.0", "4.1"][usize::from(version & 3)];
                say!(self, "ver {version} segsize {size} ");
                if kind == 2 {
                    self.nsp_data(p, 9)?;
                }
                return Ok(());
            }
            (2, kind @ (3 | 4)) => {
                named(
                    self,
                    if kind == 3 {
                        "disconn-initiate"
                    } else {
                        "disconn-confirm"
                    },
                );
                self.named(REASONS, low(p, 5)?, "reason-%");
                self.o.c(b' ');
                if kind == 3 {
                    self.nsp_data(p, 7)?;
                }
                return Ok(());
            }
            (2, _) => "ctltype",
            _ => "type",
        };
        say!(self, "reserved-{reserved}? {flags:x} {from} > {to}");
        Ok(())
    }
    /// How much a user gives along with the end or the start of a link.
    fn nsp_data(&mut self, p: Part<'_>, at: usize) -> Done {
        if p.len > at && p.u8(at)? != 0 {
            say!(self, "optlen {} ", p.u8(at)?);
        }
        Ok(())
    }
    /// What has come: messages of the same kind, and perhaps those of the `other` one. Where the next field is.
    fn nsp_heard(&mut self, p: Part<'_>, other: [&str; 2]) -> Done<usize> {
        let mut at = 5;
        for names in [["ack", "nak"], other] {
            if p.len < at + 2 {
                break;
            }
            let number = low(p, at)?;
            if number & 0x8000 == 0 {
                break;
            }
            let refused = usize::from(number >> 12 & 1);
            say!(self, "{} {} ", names[refused], number & 0xfff);
            at += 2;
        }
        Ok(at)
    }
    /// What has come, and the message's own number.
    fn nsp_number(&mut self, p: Part<'_>, other: [&str; 2]) -> Done<usize> {
        let at = self.nsp_heard(p, other)?;
        say!(self, "seg {} ", low(p, at)? & 0xfff);
        Ok(at + 2)
    }
}
