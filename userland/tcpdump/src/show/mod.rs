//! Packets as text. Each protocol has a method of [`Show`], which reads a [`Part`] of the packet
//! and hands what it carries to the next. A read behind the end of what was captured is an error
//! that ends the line with the name of the protocol, as in `[|tcp]`.
mod appletalk;
mod app;
mod babel;
mod bfd;
mod bgp;
mod control;
mod dccp;
mod decnet;
mod dhcp;
mod dns;
mod dtp;
mod eigrp;
mod esp;
mod flow;
mod frames;
mod icmp;
mod ip;
mod isakmp;
mod ipx;
mod isis;
mod l2tp;
mod lan;
mod ldp;
mod link;
mod lisp;
mod media;
mod mobile;
mod names;
mod negotiate;
mod neighbor;
mod openflow;
mod ospf;
mod pgm;
mod pim;
mod ptp;
mod radio;
mod radius;
mod resp;
mod route;
mod rsvp;
mod rx;
mod sctp;
mod service;
mod sflow;
mod snmp;
mod stamp;
mod telnet;
mod transport;
mod tunnel;
mod wifi;

pub use esp::Keys;
pub use link::known as link_is_known;

pub use names::Lookup;
pub use stamp::Stamp;

use crate::out::Out;
use std::{collections::HashMap, net::IpAddr};

/// The captured bytes ended.
pub struct Cut;
pub type Done<T = ()> = Result<T, Cut>;

/// What one protocol sees of a packet: the bytes that were captured, and the length that it had
/// on the wire.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    pub d: &'a [u8],
    pub len: usize,
}

impl<'a> Part<'a> {
    pub fn need(self, n: usize) -> Done {
        if n > self.d.len() {
            Err(Cut)
        } else {
            Ok(())
        }
    }
    #[inline]
    pub fn get(self, at: usize, n: usize) -> Done<&'a [u8]> {
        at.checked_add(n)
            .and_then(|end| self.d.get(at..end))
            .ok_or(Cut)
    }
    #[inline]
    pub fn array<const N: usize>(self, at: usize) -> Done<[u8; N]> {
        self.get(at, N)?.try_into().map_err(|_| Cut)
    }
    pub fn u8(self, at: usize) -> Done<u8> {
        self.d.get(at).copied().ok_or(Cut)
    }
    pub fn u16(self, at: usize) -> Done<u16> {
        Ok(u16::from_be_bytes(self.array(at)?))
    }
    pub fn u24(self, at: usize) -> Done<u32> {
        Ok(u32::from(self.u8(at)?) << 16 | u32::from(self.u16(at + 1)?))
    }
    pub fn u32(self, at: usize) -> Done<u32> {
        Ok(u32::from_be_bytes(self.array(at)?))
    }
    pub fn u64(self, at: usize) -> Done<u64> {
        Ok(u64::from_be_bytes(self.array(at)?))
    }
    /// A 16-bit field that gives a length.
    pub fn size(self, at: usize) -> Done<usize> {
        self.u16(at).map(usize::from)
    }
    /// What follows the first `n` bytes.
    pub fn skip(self, n: usize) -> Self {
        Part {
            d: self.d.get(n..).unwrap_or_default(),
            len: self.len.saturating_sub(n),
        }
    }
    /// No more than `n` bytes.
    pub fn limit(self, n: usize) -> Self {
        Part {
            d: &self.d[..self.d.len().min(n)],
            len: self.len.min(n),
        }
    }
    /// `n` bytes from `at`, whether they were captured or not.
    pub fn slice(self, at: usize, n: usize) -> Self {
        self.skip(at).limit(n)
    }
    /// Something that says to have `n` bytes from `at`. What was captured behind them can still
    /// be read, as fields have it whose place does not depend on that length.
    fn within(self, at: usize, n: usize) -> Self {
        Part {
            d: self.d.get(at..).unwrap_or_default(),
            len: n,
        }
    }
}

/// What the user asked to see.
#[derive(Clone, Default)]
pub struct Options {
    pub verbose: u8,
    pub ether: bool,
    pub quiet: bool,
    pub absolute: bool,
    pub no_sums: bool,
    /// The number of `-n`.
    pub numeric: u8,
    pub no_domain: bool,
    pub as_dots: bool,
    /// The numbers of `-A`, `-x`, and `-X`.
    pub ascii: u8,
    pub hex: u8,
    pub both: u8,
    pub times: u8,
    pub number: bool,
    pub nano: bool,
    pub kind: Option<Kind>,
    /// `-f`: the network and its mask, outside of which IPv4 addresses show as numbers.
    pub near: Option<[u32; 2]>,
    /// `-M`: what the digests of messages were made with.
    pub secret: Option<Vec<u8>>,
}

/// `-T`: what the payload of UDP or TCP is, whatever the ports say.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Aodv,
    Carp,
    Domain,
    Netflow,
    Pgm,
    Ptp,
    Radius,
    Resp,
    Rtcp,
    Rtp,
    Snmp,
    Someip,
    Tftp,
    Vxlan,
}
impl Kind {
    pub fn named(name: &[u8]) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_slice() {
            b"aodv" => Kind::Aodv,
            b"carp" => Kind::Carp,
            b"cnfp" => Kind::Netflow,
            b"domain" => Kind::Domain,
            b"pgm" => Kind::Pgm,
            b"ptp" => Kind::Ptp,
            b"radius" => Kind::Radius,
            b"resp" => Kind::Resp,
            b"rtcp" => Kind::Rtcp,
            b"rtp" => Kind::Rtp,
            b"snmp" => Kind::Snmp,
            b"someip" => Kind::Someip,
            b"tftp" => Kind::Tftp,
            b"vxlan" => Kind::Vxlan,
            _ => return None,
        })
    }
}

/// One packet as it was captured.
pub struct Packet<'a> {
    pub seconds: i64,
    pub fraction: u32,
    pub length: usize,
    pub data: &'a [u8],
}

#[derive(PartialEq, Eq, Hash)]
struct Talk(IpAddr, u16, IpAddr, u16);

pub struct Show {
    pub o: Out,
    pub opt: Options,
    /// The innermost protocol so far.
    proto: &'static str,
    stamp: Stamp,
    lookup: Lookup,
    talks: HashMap<Talk, (u32, u32)>,
    /// Who began an exchange of keys, by the cookie that it chose.
    begun: HashMap<[u8; 8], ip::Address>,
    calls: app::Calls<(u32, u16), &'static str>,
    rx_calls: rx::Known,
    keys: Keys,
    /// Why no other packet can be shown: the status of the program, and what it says.
    pub fatal: Option<(u8, String)>,
    count: u64,
    /// The length of the link header, once it is known.
    header: Option<usize>,
    /// The packet ended where not even its first fields can be read.
    broken: bool,
    /// How many bytes of this packet digests were made of.
    hashed: usize,
    /// How many headers there are around the present one.
    depth: u16,
}

/// The most headers in each other that are followed. A packet could have thousands, and each
/// takes some of the stack.
const DEEPEST: u16 = 256;

impl Show {
    pub fn new(opt: Options, stamp: Stamp, lookup: Lookup, keys: Keys) -> Self {
        Show {
            o: Out::default(),
            opt,
            proto: "",
            stamp,
            lookup,
            talks: HashMap::new(),
            begun: HashMap::new(),
            calls: Default::default(),
            rx_calls: Default::default(),
            keys,
            fatal: None,
            count: 0,
            header: None,
            broken: false,
            hashed: 0,
            depth: 0,
        }
    }

    /// Put the text of one packet at the end of the output.
    pub fn packet(&mut self, link: u16, p: &Packet<'_>) {
        self.count += 1;
        if self.opt.number {
            let digits = self.count.ilog10() as usize + 1;
            self.o.b(&b"     "[..5usize.saturating_sub(digits)]);
            self.o.dec(self.count);
            self.o.s("  ");
        }
        if p.data.is_empty() {
            self.o.s("[Invalid header: caplen==0");
            if p.length == 0 {
                self.o.s(", len==0");
            }
            return self.o.s("]\n");
        }
        if p.length < p.data.len() {
            return say!(
                self,
                "[Invalid header: len({}) < caplen({})]\n",
                p.length,
                p.data.len()
            );
        }
        if p.length > crate::MAX_LENGTH {
            return say!(
                self,
                "[Invalid header: len({}) > {}]\n",
                p.length,
                crate::MAX_LENGTH
            );
        }
        self.stamp.show(&mut self.o, p.seconds, p.fraction);
        let whole = Part {
            d: p.data,
            len: p.length,
        };
        (self.proto, self.header, self.broken) = ("", None, false);
        self.hashed = 0;
        let header = match self.link(link, whole) {
            Ok(header) => header,
            Err(Cut) => {
                self.cut();
                // `-x` leaves the link header out only after these.
                match self.proto {
                    _ if self.broken => 0,
                    "ether" | "802.11" => self.header.unwrap_or(whole.d.len()),
                    "dhcp6" | "domain" | "dstopt" | "gre" | "hbhopt" | "icmp" | "icmp6" | "ip"
                    | "ip6" | "lldp" | "llc" | "nfs" | "null" | "ppp" | "radius" | "sll"
                    | "tcp" | "tftp" | "udp" | "vlan" | "vxlan" => self.header.unwrap_or(0),
                    _ => 0,
                }
            }
        };
        self.dumps(whole, header.min(p.data.len()));
        self.o.c(b'\n');
    }

    fn dumps(&mut self, p: Part<'_>, header: usize) {
        let rest = &p.d[header..];
        let Options {
            ascii, hex, both, ..
        } = self.opt;
        if both > 0 {
            self.hex_ascii("\n\t", if both > 1 { p.d } else { rest }, 0);
        } else if hex > 0 {
            self.hex_lines("\n\t", if hex > 1 { p.d } else { rest }, 0);
        } else if ascii > 0 {
            let bytes = if ascii > 1 { p.d } else { rest };
            if !bytes.is_empty() {
                self.o.c(b'\n');
            }
            for (i, &byte) in bytes.iter().enumerate() {
                match byte {
                    // The end of a line of text is a single newline, also where only half of it is there.
                    b'\r' if i + 2 >= bytes.len() || bytes[i + 1] == b'\n' => {}
                    b'\n' | b'\t' | b' '..=b'~' => self.o.c(byte),

                    _ => self.o.c(b'.'),
                }
            }
        }
    }

    /// Go into a header that can hold others like itself.
    fn deeper<T>(&mut self, go: impl FnOnce(&mut Self) -> Done<T>) -> Done<T> {
        if self.depth == DEEPEST {
            self.o.s(" [too many headers in each other]");
            return Err(Cut);
        }
        self.depth += 1;
        let done = go(self);
        self.depth -= 1;
        done
    }

    /// A field of text that zeros fill up.
    fn word(&mut self, bytes: &[u8]) {
        for byte in bytes.iter().take_while(|b| **b != 0) {
            self.o.safe(*byte);
        }
    }

    fn cut(&mut self) {
        self.o.s(" [|");
        self.o.s(self.proto);
        self.o.c(b']');
    }
    /// The protocol cannot be what the packet says.
    /// Whether the digest of a message is right: HMAC-MD5 (RFC 2104) over its parts, with the
    /// secret of `-M`. A digest that is not right comes back. There is nothing to say without
    /// a secret, or after so many of them that a packet cannot be a real one.
    fn proven(&mut self, given: &[u8], parts: &[&[u8]]) -> Option<Result<(), Vec<u8>>> {
        let secret = self.opt.secret.as_ref()?;
        self.hashed += parts.iter().map(|part| part.len()).sum::<usize>();
        if self.hashed > 1 << 20 {
            return None;
        }
        let right = bu_mac::hmac("md5", secret, parts);
        Some(if right == given { Ok(()) } else { Err(right) })
    }

    fn invalid(&mut self) -> Done {
        self.o.s(" (invalid)");
        Ok(())
    }

    /// The same, where the rest of it was not captured.
    fn invalid_in(&mut self, p: Part<'_>) -> Done {
        self.invalid()?;
        p.need(p.len)
    }

    /// Lines of 16 bytes, in groups of two.
    fn hex_lines(&mut self, indent: &str, bytes: &[u8], from: usize) {
        for (i, line) in bytes.chunks(16).enumerate() {
            self.hex_start(indent, from + 16 * i);
            for (k, &byte) in line.iter().enumerate() {
                if k % 2 == 0 {
                    self.o.c(b' ');
                }
                self.o.hex2(byte);
            }
        }
    }
    fn hex_ascii(&mut self, indent: &str, bytes: &[u8], from: usize) {
        for (i, line) in bytes.chunks(16).enumerate() {
            self.hex_start(indent, from + 16 * i);
            let mut text = *b"                                          ";
            const HEX: &[u8; 16] = b"0123456789abcdef";
            for (k, &byte) in line.iter().enumerate() {
                let at = 1 + 2 * k + k / 2;
                text[at] = HEX[usize::from(byte >> 4)];
                text[at + 1] = HEX[usize::from(byte & 15)];
            }
            self.o.b(&text);
            for &byte in line {
                self.o.c(if byte.is_ascii_graphic() { byte } else { b'.' });
            }
        }
    }
    fn hex_start(&mut self, indent: &str, at: usize) {
        self.o.s(indent);
        self.o.s("0x");
        self.o.hex4(at as u16);
        self.o.s(": ");
    }
    /// The bytes of something that has no decoder.
    fn dump(&mut self, p: Part<'_>) {
        self.hex_ascii("\n\t", p.d, 0);
    }
    /// The bytes under a line that explains them.
    fn dump_under(&mut self, indent: &str, p: Part<'_>, n: usize) {
        self.hex_lines(indent, p.limit(n).d, 0);
    }

    /// `[a, b]` of the names whose bits are set, or `[none]`.
    fn flags(&mut self, value: u32, names: &[(u32, &str)]) {
        self.o.c(b'[');
        self.bits(value, names);
        self.o.c(b']');
    }
    fn bits(&mut self, value: u32, names: &[(u32, &str)]) {
        let mut first = true;
        for (bit, name) in names {
            if value & bit != 0 {
                if !first {
                    self.o.s(", ");
                }
                self.o.s(name);
                first = false;
            }
        }
        if first {
            self.o.s("none");
        }
    }
    /// The name of a number, or `unknown` with the number in `%`.
    fn named(&mut self, table: &[(u32, &str)], value: impl Into<u32>, unknown: &str) {
        let value = value.into();
        match name_of(table, value) {
            Some(name) => self.o.s(name),
            None => self.unnamed(value, unknown),
        }
    }
    fn unnamed(&mut self, value: u32, unknown: &str) {
        match unknown.split_once("%x") {
            Some((before, after)) => {
                self.o.s(before);
                self.o.hex(value);
                self.o.s(after);
            }
            None => {
                let (before, after) = unknown.split_once('%').unwrap_or((unknown, ""));
                self.o.s(before);
                if unknown.contains('%') {
                    self.o.dec(value);
                }
                self.o.s(after);
            }
        }
    }
}

pub fn name_of<'a>(table: &[(u32, &'a str)], value: u32) -> Option<&'a str> {
    table
        .iter()
        .find(|(n, _)| *n == value)
        .map(|(_, name)| *name)
}

/// The Internet checksum (RFC 1071) of some pieces, each of which has an even length but the last.
pub fn sum(pieces: &[&[u8]]) -> u16 {
    let mut total = 0u64;
    for piece in pieces {
        let mut words = piece.chunks_exact(8);
        for word in &mut words {
            let word = u64::from_be_bytes(word.try_into().unwrap_or_default());
            total += (word >> 32) + (word & 0xffff_ffff);
        }
        for pair in words.remainder().chunks(2) {
            total += u64::from(u16::from_be_bytes([
                pair[0],
                pair.get(1).copied().unwrap_or(0),
            ]));
        }
    }
    while total >> 16 != 0 {
        total = (total & 0xffff) + (total >> 16);
    }
    !(total as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    /// The files of the suite's fixtures, each a pcap file of this machine's kind of numbers, and
    /// what `-T` says of it.
    fn files() -> Vec<(Option<Kind>, Vec<u8>)> {
        let digit = |b: u8| (b as char).to_digit(16).unwrap() as u8;
        [
            include_str!("../../suite/fixtures/protocols.json"),
            include_str!("../../suite/fixtures/more.json"),
            include_str!("../../suite/fixtures/apps.json"),
        ]
        .iter()
        .flat_map(|text| text.split("\"path\": \"").skip(1))
        .map(|entry| {
            let name = entry.split('.').next().unwrap();
            let hex = entry.split("\"hex\": \"").nth(1).unwrap();
            let hex = hex.split('"').next().unwrap().as_bytes();
            let bytes = hex.chunks(2).map(|c| digit(c[0]) << 4 | digit(c[1]));
            (Kind::named(name.as_bytes()), bytes.collect())
        })
        .collect()
    }

    const TCP: u8 = 6;
    const UDP: u8 = 17;
    /// A packet of IPv4 with DATA to this port, or without one in another PROTOCOL.
    fn packet(protocol: u8, port: u16, data: &[u8]) -> Vec<u8> {
        let mut inner = [40000u16.to_be_bytes(), port.to_be_bytes()].concat();
        match protocol {
            TCP => inner.extend([0, 0, 0, 1, 0, 0, 0, 1, 0x50, 0x18, 0, 0, 0, 0, 0, 0]),
            UDP => {
                inner.extend((data.len() as u16 + 8).to_be_bytes());
                inner.extend([0; 2]);
            }
            _ => inner.clear(),
        }
        inner.extend(data);
        let mut whole = vec![0x45, 0];
        whole.extend((inner.len() as u16 + 20).to_be_bytes());
        whole.extend([0, 0, 0, 0, 64, protocol, 0, 0, 192, 0, 2, 1, 192, 0, 2, 2]);
        whole.extend(inner);
        whole
    }
    /// The text of DATA to this port over UDP or, for BGP and RPKI-RTR, over TCP.
    fn shown(port: u16, data: &[u8]) -> String {
        let whole = packet(if matches!(port, 179 | 323) { TCP } else { UDP }, port, data);
        let opt = Options { verbose: 1, numeric: 1, ..Options::default() };
        let stamp = Stamp::new(1, false, None);
        let mut show = Show::new(opt, stamp, Lookup::default(), Keys::default());
        let (seconds, fraction, length) = (0, 0, whole.len());
        show.packet(101, &Packet { seconds, fraction, length, data: &whole });
        String::from_utf8(show.o.0).unwrap()
    }
    /// An update of BGP (RFC 4271 section 4.3) with the routes that go, and an attribute.
    fn update(gone: &[u8], kind: u8, value: &[u8]) -> String {
        let mut rest = (gone.len() as u16).to_be_bytes().to_vec();
        rest.extend(gone);
        if value.is_empty() {
            rest.extend([0; 2]);
        } else {
            rest.extend((value.len() as u16 + 3).to_be_bytes());
            rest.extend([0xc0, kind, value.len() as u8]);
            rest.extend(value);
        }
        let mut all = vec![0xff; 16];
        all.extend((rest.len() as u16 + 19).to_be_bytes());
        all.push(2);
        all.extend(rest);
        shown(179, &all)
    }

    #[test]
    fn only_an_empty_update_ends_a_table() {
        assert!(update(&[], 0, &[]).contains("End-of-Rib"));
        let gone = update(&[24, 192, 0, 2], 0, &[]);
        assert!(gone.contains("192.0.2.0/24") && !gone.contains("End-of-Rib"), "{gone}");
    }

    /// RFC 8950 section 3 and RFC 4364 section 4.3.2.
    #[test]
    fn the_length_of_a_next_hop_says_its_family() {
        let (four, six) = (&[10, 0, 0, 1][..], &[&[0x20, 1, 0xd, 0xb8][..], &[0; 11], &[1]].concat()[..]);
        let near = &[&[0xfe, 0x80][..], &[0; 13], &[1]].concat()[..];
        let none = &[0; 8][..];
        for (family, kind, hop, wanted) in [
            (1, 1, vec![four], "nexthop: 10.0.0.1, nh-length: 4,"),
            (1, 1, vec![six], "nexthop: 2001:db8::1, nh-length: 16,"),
            (1, 1, vec![six, near], "nexthop: 2001:db8::1, fe80::1, nh-length: 32,"),
            (2, 1, vec![four], "nexthop: 10.0.0.1, nh-length: 4,"),
            (2, 1, vec![six], "nexthop: 2001:db8::1, nh-length: 16,"),
            (1, 128, vec![none, four], "nexthop: RD: 0:0 (= 0.0.0.0), 10.0.0.1, nh-length: 12,"),
            (1, 128, vec![none, six], "nexthop: RD: 0:0 (= 0.0.0.0), 2001:db8::1, nh-length: 24,"),
            (2, 128, vec![none, four], "nexthop: RD: 0:0 (= 0.0.0.0), 10.0.0.1, nh-length: 12,"),
        ] {
            let hop = hop.concat();
            let value = [&[0, family, kind, hop.len() as u8][..], &hop, &[0]].concat();
            let text = update(&[], 14, &value);
            assert!(text.contains(wanted), "{text}");
        }
    }

    #[test]
    fn communities_have_something_between_them() {
        let (number, name) = ([0xfd, 0xe8, 0, 1], [0xff, 0xff, 0xff, 1]);
        for (values, wanted) in [
            ([name, number, number], " NO_EXPORT, 65000:1, 65000:1"),
            ([number, name, name], "65000:1,  NO_EXPORT NO_EXPORT"),
            ([name, name, number], " NO_EXPORT NO_EXPORT, 65000:1"),
        ] {
            let text = update(&[], 8, &values.concat());
            assert!(text.contains(wanted), "{text}");
        }
    }

    #[test]
    fn a_message_of_kerberos_has_its_version() {
        for (first, wanted) in [(0x6a, " v5"), (0x6b, " v5"), (0x6c, " v5"), (0x6d, " v5"), (4, " v4"), (0x30, "")] {
            let text = shown(88, &[first, 0x81, 0x10]);
            assert!(text.contains(&format!("kerberos{wanted}\n")), "{text}");
        }
    }

    /// A unit of RPKI-RTR has eight bytes at least, also one that version 0 does not know.
    #[test]
    fn a_unit_says_how_long_it_is() {
        let text = shown(323, &[0, 9, 0, 0, 0, 0, 0, 0]);
        assert!(text.contains("Unknown PDU (9), length: 0 (invalid)"), "{text}");
        let mut report = vec![0, 10, 0, 0, 0, 0, 0, 24, 0, 0, 0, 8];
        report.extend([0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let text = shown(323, &report);
        assert!(text.contains("Unknown PDU (9), length: 0 (invalid)"), "{text}");
    }

    fn numbers(mut state: u64) -> impl FnMut(usize) -> usize {
        move |n| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as usize % n
        }
    }
    const LONGEST: usize = 40_000;

    /// Small numbers stand for kinds and for lengths that are too short, where changes to a real
    /// packet seldom make both.
    #[test]
    fn packets_of_small_numbers_come_to_an_end() {
        use crate::links::*;
        let mut random = numbers(0x2026_1231_9e37_79b9);
        let mut cases = vec![];
        cases.extend([323, 639, 1723].map(|port| (RAW, None, TCP, port)));
        cases.extend([654, 3784, 3785, 4784, 4790, 6635, 6784, 30490].map(|port| (RAW, None, UDP, port)));
        for kind in [Kind::Aodv, Kind::Netflow, Kind::Pgm, Kind::Ptp, Kind::Rtcp, Kind::Rtp, Kind::Someip] {
            cases.push((RAW, Some(kind), UDP, 9));
        }
        cases.push((RAW, Some(Kind::Carp), 112, 0));
        for link in [PPP_SERIAL, C_HDLC, PFLOG, NFLOG, PRISM, PPI, USB, USB_MAPPED] {
            cases.push((link, None, 0, 0));
        }
        for (link, kind, protocol, port) in cases {
            let mut shows = [0, 1, 2, 3].map(|verbose| {
                let opt = Options { verbose, ether: verbose == 1, numeric: 1, kind, ..Options::default() };
                Show::new(opt, Stamp::new(1, false, None), Lookup::default(), Keys::default())
            });
            for round in 0..4000 {
                let mut data: Vec<u8> = (0..1 + random(100)).map(|_| [0, random(16), random(64), random(256)][random(4)] as u8).collect();
                if link == RAW {
                    data = packet(protocol, port, &data);
                }
                let kept = if random(3) == 0 { 1 + random(data.len()) } else { data.len() };
                let length = if random(2) == 0 { data.len() } else { kept };
                let show = &mut shows[round % 4];
                show.packet(link, &Packet { seconds: 0, fraction: 0, length, data: &data[..kept] });
                let said = std::mem::take(&mut show.o.0).len();
                assert!((1..LONGEST).contains(&said), "{said} bytes for {data:02x?}");
            }
        }
    }

    /// Whatever stands in a packet, or is missing from it, its text comes to an end, and is not
    /// far longer than that of a whole one.
    #[test]
    fn damaged_packets_come_to_an_end() {
        let mut random = numbers(0x2026_1230_9e37_79b9);
        let keys = "0x1234@198.51.100.2 3des-cbc:0123456789abcdefghijklmn";
        for (kind, file) in files() {
            let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
            let link = number(20) as u16;
            let mut shows = [0, 1, 2, 3].map(|verbose| {
                let opt = Options {
                    verbose,
                    ether: verbose == 1,
                    numeric: 1,
                    kind,
                    secret: Some(b"sekret".to_vec()),
                    ..Options::default()
                };
                let (stamp, keys) = (Stamp::new(1, false, None), Keys::new(OsStr::new(keys)));
                Show::new(opt, stamp, Lookup::default(), keys)
            });
            let (mut at, mut packets) = (24, 0);
            while at < file.len() {
                let size = number(at + 8) as usize;
                let whole = &file[at + 16..at + 16 + size];
                at += 16 + size;
                packets += 1;
                for round in 0..400 {
                    let mut data = whole.to_vec();
                    for _ in 0..random(4) {
                        let byte = &mut data[random(size)];
                        *byte = match random(4) {
                            0 => random(256) as u8,
                            1 => byte.wrapping_add(1),
                            2 => byte.wrapping_sub(1),
                            _ => [0, 1, 128, 255][random(4)],
                        };
                    }
                    let kept = if random(3) == 0 { 1 + random(size) } else { size };
                    let show = &mut shows[round % 4];
                    show.packet(
                        link,
                        &Packet {
                            seconds: 0,
                            fraction: 0,
                            length: if random(2) == 0 { size } else { kept },
                            data: &data[..kept],
                        },
                    );
                    let said = std::mem::take(&mut show.o.0).len();
                    assert!((1..LONGEST).contains(&said), "{said} bytes for {data:02x?}");
                }
            }
            assert!(packets > 3, "{packets}");
        }
    }
}
