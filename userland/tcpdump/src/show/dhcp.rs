//! DHCP for IPv4 (RFC 2131, with the options of RFC 2132 and later), and for IPv6 (RFC 8415).
use super::*;

/// How the value of an option is written.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Addresses,
    /// Pairs, as `(a:b)`.
    Pairs,
    Signed,
    Long,
    Short,
    Flags,
    Bytes,
    Text,
    /// A name from a list, or the number.
    Name(&'static [(u32, &'static str)]),
    /// Each has its own way.
    Other,
}
use Form::*;

const NODES: &[(u32, &str)] = &[(1, "b-node"), (2, "p-node"), (4, "m-node"), (8, "h-node")];
const OVERLOAD: &[(u32, &str)] = &[(1, "file"), (2, "sname"), (3, "file+sname")];

const OPTIONS: &[(u8, &str, Form)] = &[
    (0, "PAD", Bytes),
    (1, "Subnet-Mask", Addresses),
    (2, "Time-Zone", Signed),
    (3, "Default-Gateway", Addresses),
    (4, "Time-Server", Addresses),
    (5, "IEN-Name-Server", Addresses),
    (6, "Domain-Name-Server", Addresses),
    (7, "LOG", Addresses),
    (8, "CS", Addresses),
    (9, "LPR-Server", Addresses),
    (10, "IM", Addresses),
    (11, "RL", Addresses),
    (12, "Hostname", Text),
    (13, "BS", Short),
    (14, "DP", Text),
    (15, "Domain-Name", Text),
    (16, "SS", Addresses),
    (17, "RP", Text),
    (18, "EP", Text),
    (19, "IPF", Flags),
    (20, "SRT", Flags),
    (21, "PF", Pairs),
    (22, "RSZ", Short),
    (23, "TTL", Bytes),
    (24, "MTU-Timeout", Long),
    (25, "MTU-Table", Short),
    (26, "MTU", Short),
    (27, "LSN", Flags),
    (28, "BR", Addresses),
    (29, "MD", Flags),
    (30, "MS", Flags),
    (31, "Router-Discovery", Flags),
    (32, "RSA", Addresses),
    (33, "Static-Route", Pairs),
    (34, "UT", Flags),
    (35, "AT", Long),
    (36, "IE", Flags),
    (37, "TT", Bytes),
    (38, "KI", Long),
    (39, "KG", Flags),
    (40, "YD", Text),
    (41, "YS", Addresses),
    (42, "NTP", Addresses),
    (43, "Vendor-Option", Bytes),
    (44, "Netbios-Name-Server", Addresses),
    (45, "WDD", Addresses),
    (46, "Netbios-Node", Name(NODES)),
    (47, "Netbios-Scope", Text),
    (48, "XFS", Addresses),
    (49, "XDM", Addresses),
    (50, "Requested-IP", Addresses),
    (51, "Lease-Time", Long),
    (52, "OO", Name(OVERLOAD)),
    (53, "DHCP-Message", Other),
    (54, "Server-ID", Addresses),
    (55, "Parameter-Request", Other),
    (56, "MSG", Text),
    (57, "MSZ", Short),
    (58, "RN", Long),
    (59, "RB", Long),
    (60, "Vendor-Class", Text),
    (61, "Client-ID", Other),
    (64, "N+D", Short),
    (65, "N+S", Addresses),
    (66, "TFTP", Text),
    (67, "BF", Text),
    (68, "MH", Addresses),
    (69, "SMTP", Addresses),
    (70, "POP3", Addresses),
    (71, "NNTP", Addresses),
    (72, "WWW", Addresses),
    (73, "FG", Addresses),
    (74, "IRC", Addresses),
    (75, "STS", Addresses),
    (76, "STDA", Addresses),
    (77, "User-Class", Other),
    (78, "SLP-DA", Bytes),
    (79, "SLP-SCOPE", Bytes),
    (80, "SLP-NA", Text),
    (81, "FQDN", Other),
    (82, "Agent-Information", Other),
    (83, "ARMT", Bytes),
    (88, "TZSTR", Text),
    (89, "FQDNS", Bytes),
    (90, "AUTH", Bytes),
    (91, "Last-Transaction-Time", Signed),
    (92, "Associated-IP", Addresses),
    (93, "ARCH", Short),
    (94, "NDI", Bytes),
    (95, "LDAP", Text),
    (97, "GUID", Bytes),
    (98, "UAP", Text),
    (100, "POSIX-TZ", Text),
    (101, "TZ-Name", Text),
    (112, "NI", Addresses),
    (113, "NITAG", Text),
    (114, "URL", Text),
    (116, "NOAUTO", Flags),
    (117, "NSSEARCH", Short),
    (118, "SUBNET", Addresses),
    (121, "Classless-Static-Route", Other),
    (143, "SZTP-Redirect", Other),
    (150, "TFTP-Server-Address", Addresses),
    (161, "MUD-URL", Text),
    (249, "Classless-Static-Route-Microsoft", Other),
    (255, "END", Bytes),
];
fn option(kind: u8) -> Option<(&'static str, Form)> {
    let at = OPTIONS.binary_search_by_key(&kind, |o| o.0).ok()?;
    Some((OPTIONS[at].1, OPTIONS[at].2))
}

impl Show {
    pub(super) fn dhcp(&mut self, p: Part<'_>) -> Done {
        self.proto = "bootp";
        let op = p.u8(0)?;
        self.o.s("BOOTP/DHCP, ");
        self.named(&[(1, "Request"), (2, "Reply")], op, "");
        if op != 1 && op != 2 {
            say!(self, "unknown (0x{op:02x})");
        }
        let (kind, size) = (p.u8(1)?, p.u8(2)?);
        let ethernet = kind == 1 && size == 6;
        if ethernet && op == 1 {
            let address = p.get(28, 6)?;
            self.o.s(" from ");
            self.mac(address);
        }
        say!(self, ", length {}", p.len);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        p.need(10)?;
        if kind != 1 {
            say!(self, ", htype {kind}");
        }
        if kind != 1 || size != 6 {
            say!(self, ", hlen {size}");
        }
        let (hops, secs, flags) = (p.u8(3)?, p.u16(8)?, p.u16(10)?);
        if hops != 0 {
            say!(self, ", hops {hops}");
        }
        say!(self, ", xid 0x{:x}", p.u32(4)?);
        if secs != 0 {
            say!(self, ", secs {secs}");
        }
        self.o.s(", Flags ");
        self.flags(flags.into(), &[(0x8000, "Broadcast")]);
        if self.opt.verbose > 1 {
            say!(self, " (0x{flags:04x})");
        }
        for (name, at) in [
            ("Client-IP", 12),
            ("Your-IP", 16),
            ("Server-IP", 20),
            ("Gateway-IP", 24),
        ] {
            let address: [u8; 4] = p.array(at)?;
            if address != [0; 4] {
                say!(self, "\n\t  {name} ");
                self.ip4(address);
            }
        }
        if ethernet {
            self.o.s("\n\t  Client-Ethernet-Address ");
            self.mac(p.get(28, 6)?);
        }
        for (name, at, room) in [("sname", 44, 64), ("file", 108, 128)] {
            if p.u8(at)? != 0 {
                say!(self, "\n\t  {name} \"");
                let text = p.slice(at, room);
                let end = text.d.iter().position(|b| *b == 0);
                self.o.text(&text.d[..end.unwrap_or(text.d.len())]);
                self.o.c(b'"');
                if end.is_none() {
                    return Err(Cut);
                }
            }
        }
        match p.u32(236)? {
            0 => Ok(()),
            0x6382_5363 => {
                self.o
                    .s("\n\t  Vendor-rfc1048 Extensions\n\t    Magic Cookie 0x63825363");
                self.dhcp_options(p.skip(240))
            }
            magic => {
                say!(self, "\n\t  Vendor-#0x{magic:x}");
                Ok(())
            }
        }
    }

    fn dhcp_options(&mut self, p: Part<'_>) -> Done {
        let mut at = 0;
        while at < p.d.len() {
            let kind = p.u8(at)?;
            at += 1;
            if kind == 0 || kind == 255 {
                let mut more = 1;
                while kind == 0 && p.d.get(at) == Some(&0) {
                    at += 1;
                    more += 1;
                }
                if self.opt.verbose > 2 {
                    say!(
                        self,
                        "\n\t    {} ({kind}), length 0",
                        if kind == 0 { "PAD" } else { "END" }
                    );
                    if more > 1 {
                        say!(self, ", occurs {more}");
                    }
                }
                continue;
            }
            let size = usize::from(p.u8(at)?);
            at += 1;
            let (name, form) = option(kind).unwrap_or(("Unknown", Bytes));
            say!(self, "\n\t    {name} ({kind}), length {size}");
            if size > 0 {
                self.o.s(": ");
            }
            let value = p.get(at, size).inspect_err(|_| {
                if size == 0 {
                    self.o.s(": ");
                }
            })?;
            at += size;
            let form = match (form, size) {
                (Other, 1) if kind == 53 => {
                    self.dhcp_message(value[0]);
                    continue;
                }
                (Bytes, _) if name == "Unknown" && size % 4 == 0 => Long,
                (Bytes, _) if name == "Unknown" && size % 2 == 0 => Short,
                (Other, _) if kind == 53 => Bytes,
                (form, _) => form,
            };
            let left = match form {
                Other => self.dhcp_special(
                    kind,
                    Part {
                        d: value,
                        len: size,
                    },
                )?,
                form => self.dhcp_value(form, value),
            };
            if left > 0 {
                say!(self, "\n\t  trailing data length {left}");
            }
        }
        Ok(())
    }
    fn dhcp_message(&mut self, kind: u8) {
        const KINDS: [&str; 13] = [
            "Discover",
            "Offer",
            "Request",
            "Decline",
            "ACK",
            "NACK",
            "Release",
            "Inform",
            "",
            "LeaseQuery",
            "LeaseUnassigned",
            "LeaseUnknown",
            "LeaseActive",
        ];
        match KINDS.get(usize::from(kind).wrapping_sub(1)) {
            Some(name) if !name.is_empty() => self.o.s(name),
            _ => say!(self, "Unknown ({kind})"),
        }
    }
    /// Write a value of a common form, and say how many bytes are left over.
    fn dhcp_value(&mut self, form: Form, value: &[u8]) -> usize {
        let size = match form {
            Addresses | Signed | Long => 4,
            Pairs => 8,
            Short => 2,
            Text => {
                self.o.c(b'"');
                self.o.text(value);
                self.o.c(b'"');
                return 0;
            }
            Name(names) => {
                match value.first() {
                    Some(value) => self.named(names, *value, "#%"),
                    None => {
                        self.o.s("[ERROR: length < 1 bytes]");
                        return 0;
                    }
                }
                return value.len() - 1;
            }
            _ => 1,
        };
        let mut items = value.chunks_exact(size);
        for (i, item) in (&mut items).enumerate() {
            if i > 0 {
                self.o.c(if form == Bytes { b'.' } else { b',' });
            }
            let long = |at: usize| [item[at], item[at + 1], item[at + 2], item[at + 3]];
            match form {
                Addresses => self.ip4(long(0)),
                Pairs => {
                    self.o.c(b'(');
                    self.ip4(long(0));
                    self.o.c(b':');
                    self.ip4(long(4));
                    self.o.c(b')');
                }
                Signed => say!(self, "{}", i32::from_be_bytes(long(0))),
                Long => self.o.dec(u32::from_be_bytes(long(0))),
                Short => self.o.dec(u16::from_be_bytes([item[0], item[1]])),
                Flags => match item[0] {
                    0 => self.o.c(b'N'),
                    1 => self.o.c(b'Y'),
                    other => say!(self, "{other}?"),
                },
                _ => self.o.dec(item[0]),
            }
        }
        items.remainder().len()
    }
    fn dhcp_special(&mut self, kind: u8, p: Part<'_>) -> Done<usize> {
        let too_short = |show: &mut Self, least: usize| {
            say!(show, "[ERROR: length < {least} bytes]");
            Ok(0)
        };
        match kind {
            55 => {
                for (i, wanted) in p.d.iter().enumerate() {
                    self.o.s(if i % 4 == 0 { "\n\t      " } else { ", " });
                    say!(
                        self,
                        "{} ({wanted})",
                        option(*wanted).map_or("Unknown", |o| o.0)
                    );
                }
            }
            61 => {
                let Some((kind, id)) = p.d.split_first() else {
                    return too_short(self, 1);
                };
                let name = match kind {
                    0 => {
                        self.o.c(b'"');
                        self.o.text(id);
                        self.o.c(b'"');
                        return Ok(0);
                    }
                    1 => "ether",
                    6 => "ieee802",
                    7 => "arcnet",
                    15 => "frelay",
                    23 => "strip",
                    24 => "ieee1394",
                    _ => "",
                };
                match name {
                    "" => say!(self, "hardware-type {kind}, "),
                    name => say!(self, "{name} "),
                }
                self.o.colons(id);
            }
            77 => {
                if p.len < 2 {
                    return too_short(self, 2);
                }
                let (mut rest, mut number) = (p.d, 1);
                while let Some((&size, after)) = rest.split_first() {
                    say!(self, "\n\t      instance#{number}: ");
                    let size = usize::from(size);
                    if size == 0 || size > after.len() {
                        self.o.s("[ERROR: invalid option]");
                        break;
                    }
                    self.o.c(b'"');
                    self.o.text(&after[..size]);
                    say!(self, "\", length {size}");
                    rest = &after[size..];
                    number += 1;
                }
            }
            81 => {
                if p.len < 3 {
                    return too_short(self, 3);
                }
                let flags = p.d[0];
                if flags & 0xf0 != 0 {
                    say!(self, "[ERROR: MBZ nibble 0x{:x} != 0] ", flags >> 4);
                }
                if flags & 15 != 0 {
                    self.o.c(b'[');
                    for (bit, letter) in b"SOEN".iter().enumerate() {
                        if flags & 1 << bit != 0 {
                            self.o.c(*letter);
                        }
                    }
                    self.o.s("] ");
                }
                if p.d[1] != 0 || p.d[2] != 0 {
                    say!(self, "{}/{} ", p.d[1], p.d[2]);
                }
                self.o.c(b'"');
                self.o.text(&p.d[3..]);
                self.o.c(b'"');
            }
            82 => {
                let mut rest = p.d;
                while let [kind, size, after @ ..] = rest {
                    let size = usize::from(*size);
                    let name = match kind {
                        1 => "Circuit-ID",
                        2 => "Remote-ID",
                        6 => "Subscriber-ID",
                        _ => "Unknown",
                    };
                    say!(self, "\n\t      {name} SubOption {kind}, length {size}: ");
                    if size > after.len() {
                        self.o.s("length goes past end of option");
                        return Ok(0);
                    }
                    if name == "Unknown" {
                        self.hex_lines("\n\t\t", &after[..size], 0);
                    } else {
                        self.o.text(&after[..size]);
                    }
                    rest = &after[size..];
                }
                return Ok(rest.len());
            }
            121 | 249 => {
                if p.len < 5 {
                    return too_short(self, 5);
                }
                let mut rest = p.d;
                while let Some((&width, after)) = rest.split_first() {
                    if rest.len() < p.len {
                        self.o.c(b',');
                    }
                    if width > 32 {
                        say!(self, "[ERROR: Mask width ({width}) > 32]");
                        break;
                    }
                    let given = usize::from(width).div_ceil(8);
                    if after.len() < given + 4 {
                        say!(
                            self,
                            "[ERROR: Remaining length ({}) < {} bytes]",
                            after.len(),
                            given + 4
                        );
                        break;
                    }
                    self.o.c(b'(');
                    if width == 0 {
                        self.o.s("default");
                    } else {
                        let mut net = [0; 4];
                        net[..given].copy_from_slice(&after[..given]);
                        self.o.ip4(net);
                        say!(self, "/{width}");
                    }
                    self.o.c(b':');
                    self.ip4([
                        after[given],
                        after[given + 1],
                        after[given + 2],
                        after[given + 3],
                    ]);
                    self.o.c(b')');
                    rest = &after[given + 4..];
                }
            }
            _ => {
                let mut rest = p.d;
                while !rest.is_empty() {
                    let [a, b, after @ ..] = rest else {
                        self.o.s("[ERROR: length < 2 bytes]");
                        return Ok(rest.len());
                    };
                    let size = usize::from(u16::from_be_bytes([*a, *b]));
                    say!(self, "\n\t\t    length {size}: ");
                    if size > after.len() {
                        self.o.s("length goes past end of option");
                        return Ok(0);
                    }
                    self.o.c(b'"');
                    self.o.text(&after[..size]);
                    self.o.c(b'"');
                    rest = &after[size..];
                }
            }
        }
        Ok(0)
    }
}

const TYPES_6: [&str; 15] = [
    "solicit",
    "advertise",
    "request",
    "confirm",
    "renew",
    "rebind",
    "reply",
    "release",
    "decline",
    "reconfigure",
    "inf-req",
    "relay-fwd",
    "relay-reply",
    "leasequery",
    "leasequery-reply",
];
const OPTIONS_6: &[(u32, &str)] = &[
    (1, "client-ID"),
    (2, "server-ID"),
    (3, "IA_NA"),
    (4, "IA_TA"),
    (5, "IA_ADDR"),
    (6, "option-request"),
    (7, "preference"),
    (8, "elapsed-time"),
    (9, "relay-message"),
    (11, "authentication"),
    (12, "server-unicast"),
    (13, "status-code"),
    (14, "rapid-commit"),
    (15, "user-class"),
    (16, "vendor-class"),
    (17, "vendor-specific-info"),
    (18, "interface-ID"),
    (19, "reconfigure-message"),
    (20, "reconfigure-accept"),
    (21, "SIP-servers-domain"),
    (22, "SIP-servers-address"),
    (23, "DNS-server"),
    (24, "DNS-search-list"),
    (25, "IA_PD"),
    (26, "IA_PD-prefix"),
    (27, "NIS-server"),
    (28, "NIS+-server"),
    (29, "NIS-domain-name"),
    (30, "NIS+-domain-name"),
    (31, "SNTP-servers"),
    (32, "lifetime"),
    (33, "BCMCS-domain-name"),
    (34, "BCMCS-server"),
    (36, "Geoconf-Civic"),
    (37, "Remote-ID"),
    (38, "Subscriber-ID"),
    (39, "Client-FQDN"),
    (40, "PANA-agent"),
    (41, "POSIX-timezone"),
    (42, "POSIX-tz-database"),
    (43, "Echo-request-option"),
    (44, "Lease-query"),
    (45, "LQ-client-data"),
    (46, "Clt-time"),
    (47, "LQ-relay-data"),
    (48, "LQ-client-link"),
    (56, "NTP-server"),
    (59, "Bootfile-URL"),
    (64, "AFTR-Name"),
    (112, "MUD-URL"),
    (136, "SZTP-redirect"),
];

impl Show {
    pub(super) fn dhcp6(&mut self, p: Part<'_>) -> Done {
        self.proto = "dhcp6";
        self.o.s("dhcp6");
        p.need(4)?;
        let kind = p.u8(0)?;
        self.o.c(b' ');
        match TYPES_6.get(usize::from(kind).wrapping_sub(1)) {
            Some(name) => self.o.s(name),
            None => say!(self, "msgtype-{kind}"),
        }
        if self.opt.verbose == 0 {
            return Ok(());
        }
        self.o.s(" (");
        let options = if kind == 12 || kind == 13 {
            let (link, peer) = (p.array(2), p.array(18));

            let link = link?;
            self.o.s("linkaddr=");
            self.ip6(link);
            let peer = peer?;
            self.o.s(" peeraddr=");
            self.ip6(peer);
            p.skip(34)
        } else {
            say!(self, "xid={:x}", p.u24(1)?);
            p.skip(4)
        };
        self.options6(options);
        self.o.c(b')');
        Ok(())
    }
    /// Options that end too early end with the mark for it, and what holds them goes on.
    fn options6(&mut self, p: Part<'_>) {
        let all = self.deeper(|show| {
            let mut at = 0;
            while at < p.len {
                show.option6(p, &mut at)?;
            }
            Ok(())
        });
        if all.is_err() {
            self.cut();
        }
    }
    fn option6(&mut self, all: Part<'_>, at: &mut usize) -> Done {
        let (kind, size) = (all.u16(*at)?, all.size(*at + 2)?);
        let p = all.slice(*at + 4, size);
        p.need(size)?;
        *at += 4 + size;
        self.o.s(" (");
        self.named(OPTIONS_6, kind, "opt_%");
        self.value6(kind, p)?;
        self.o.c(b')');
        Ok(())
    }
    fn addresses6(&mut self, p: Part<'_>) -> Done<bool> {
        for at in (0..p.len / 16 * 16).step_by(16) {
            self.o.c(b' ');
            self.ip6(p.array(at)?);
        }
        Ok(p.len % 16 == 0)
    }
    fn value6(&mut self, kind: u16, p: Part<'_>) -> Done {
        // The number of bytes that each kind has at least, or exactly.
        let good = match kind {
            1 | 2 => match (p.len >= 2).then(|| p.u16(0)).transpose()? {
                None => false,
                Some(1) => p.len >= 8,
                Some(2) => p.len >= 8,
                Some(3) => p.len >= 4,
                _ => true,
            },
            3 | 25 => p.len >= 12,
            4 | 37 => p.len >= 4,
            5 => p.len >= 24,
            6 | 43 => p.len % 2 == 0,
            7 | 19 => p.len == 1,
            8 => p.len == 2,
            11 => p.len >= 11,
            13 => p.len >= 2,
            26 => p.len >= 25,
            32 | 46 => p.len == 4,
            41 | 42 => p.len >= 5,
            44 => p.len >= 17,
            47 => p.len >= 16,
            56 => p.len >= 4,
            64 => p.len >= 3,
            _ => true,
        };
        if !good {
            self.o.s(" ?");
            return Ok(());
        }
        let short = |show: &mut Self, p: Part<'_>| {
            show.o.hexes(p.limit(10).d);
            show.o.s("...");
        };
        match kind {
            1 | 2 => match p.u16(0)? {
                1 => {
                    say!(self, " hwaddr/time type {} time {} ", p.u16(2)?, p.u32(4)?);
                    self.o.hexes(p.skip(8).d);
                }
                2 => {
                    say!(self, " enterprise {} ", p.u32(2)?);
                    self.o.hexes(p.skip(6).d);
                }
                3 => {
                    say!(self, " hwaddr type {} ", p.u16(2)?);
                    self.o.hexes(p.skip(4).d);
                }
                4 => {
                    self.o.s(" uuid ");
                    if p.len == 18 {
                        self.o.hexes(p.skip(2).d);
                    } else {
                        self.o.s(" ?");
                    }
                }
                other => say!(self, " type {other}"),
            },
            3 | 25 => {
                say!(
                    self,
                    " IAID:{} T1:{} T2:{}",
                    p.u32(0)?,
                    p.u32(4)?,
                    p.u32(8)?
                );
                self.options6(p.skip(12));
            }
            4 => {
                say!(self, " IAID:{}", p.u32(0)?);
                self.options6(p.skip(4));
            }
            5 => {
                self.o.c(b' ');
                self.ip6(p.array(0)?);
                say!(self, " pltime:{} vltime:{}", p.u32(16)?, p.u32(20)?);
                self.options6(p.skip(24));
            }
            26 => {
                self.o.c(b' ');
                self.ip6(p.array(9)?);
                say!(
                    self,
                    "/{} pltime:{} vltime:{}",
                    p.u8(8)?,
                    p.u32(0)?,
                    p.u32(4)?
                );
                self.options6(p.skip(25));
            }
            6 | 43 => {
                for at in (0..p.len).step_by(2) {
                    self.o.c(b' ');
                    self.named(OPTIONS_6, p.u16(at)?, "opt_%");
                }
            }
            7 => say!(self, " {}", p.u8(0)?),
            8 => say!(self, " {}", p.u16(0)?),
            32 | 46 => say!(self, " {}", p.u32(0)?),
            9 => {
                self.o.s(" (");
                // The parenthesis that this option closes is the one of the message.
                if self.dhcp6(p).is_err() {
                    self.cut();
                    return Ok(());
                }
                self.o.0.pop_if(|last| *last == b')');
                self.o.c(b')');
            }
            11 => {
                self.o.s(" proto: ");
                self.named(&[(2, "delayed"), (3, "reconfigure")], p.u8(0)?, "%");
                self.o.s(", alg: ");
                self.named(&[(1, "HMAC-MD5")], p.u8(1)?, "%");
                self.o.s(", RDM: ");
                self.named(&[(0, "mono")], p.u8(2)?, "%");
                self.o.s(", RD:");
                for at in (3..11).step_by(2) {
                    say!(self, " {:04x}", p.u16(at)?);
                }
                self.o.s(" ??");
            }
            13 => {
                const CODES: [&str; 11] = [
                    "Success",
                    "UnspecFail",
                    "NoAddrsAvail",
                    "NoBinding",
                    "NotOnLink",
                    "UseMulticast",
                    "NoPrefixAvail",
                    "UnknownQueryType",
                    "MalformedQuery",
                    "NotConfigured",
                    "NotAllowed",
                ];
                let code = p.u16(0)?;
                match CODES.get(usize::from(code)) {
                    Some(name) => say!(self, " {name}"),
                    None => say!(self, " code{code}"),
                }
            }
            15 => {
                self.o.c(b' ');
                let mut at = 0;
                while at < p.len {
                    if p.len - at < 2 {
                        self.o.s(" ?");
                        break;
                    }
                    if at > 0 {
                        self.o.c(b',');
                    }
                    let size = p.size(at)?;
                    if at + 2 + size > p.len {
                        self.o.s(" ?");
                        break;
                    }
                    self.o.text(p.get(at + 2, size)?);
                    at += 2 + size;
                }
            }
            18 | 38 => {
                self.o.c(b' ');
                short(self, p);
            }
            19 => {
                self.o.s(" for ");
                match p.u8(0)? {
                    5 => self.o.s("renew"),
                    11 => self.o.s("inf-req"),
                    other => say!(self, "???({other:02x})"),
                }
            }
            21 | 24 => {
                let mut at = 0;
                while at < p.len {
                    self.o.c(b' ');
                    at = self.dns_name(p, at)?;
                }
            }
            22 | 23 | 27 | 28 | 31 | 34 | 40 | 48 => {
                if !self.addresses6(p)? {
                    self.o.s(" ?");
                }
            }
            37 => {
                say!(self, " {} ", p.u32(0)?);
                short(self, p.skip(4));
            }
            41 | 42 => {
                self.o.c(b' ');
                let end = p.d.iter().position(|b| *b == 0).unwrap_or(p.d.len());
                self.o.text(&p.d[..end]);
            }
            44 => {
                self.o.c(b' ');
                self.named(&[(1, "by-address"), (2, "by-clientID")], p.u8(0)?, "type_%");
                self.o.c(b' ');
                self.ip6(p.array(1)?);
                self.options6(p.skip(17));
            }
            45 => self.options6(p),
            47 => {
                self.o.c(b' ');
                self.ip6(p.array(0)?);
                self.o.c(b' ');
                short(self, p.skip(16));
            }
            56 => {
                let mut at = 0;
                while at < p.len {
                    let (kind, size) = (p.u16(at)?, p.size(at + 2)?);
                    let value = p.slice(at + 4, size);
                    value.need(size)?;
                    at += 4 + size;
                    say!(self, " subopt:{kind}");
                    match kind {
                        1 | 2 if size == 16 => {
                            self.addresses6(value)?;
                        }
                        3 => {
                            self.o.c(b' ');
                            self.dns_name(value, 0)?;
                        }
                        _ => self.o.s(" ?"),
                    }
                }
            }
            59 => {
                self.o.c(b' ');
                self.o.text(p.d);
            }
            64 => {
                self.o.c(b' ');
                let mut at = 0;
                while at < p.len {
                    let size = usize::from(p.u8(at)?);
                    if size == 0 || at + 1 + size > p.len {
                        break;
                    }
                    if at > 0 {
                        self.o.c(b'.');
                    }
                    self.o.text(p.get(at + 1, size)?);
                    at += 1 + size;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
