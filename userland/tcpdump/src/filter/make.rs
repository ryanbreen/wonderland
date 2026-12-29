//! What each word of a filter asks of a packet.
use super::graph::{Is, Op, Size, Source, Sum, Tree, With, ADD, AND, MUL, OR, SHL, SUB};
use crate::{bpf::SYSTEM, links};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

type Made<T = Tree> = Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// None was given: either.
    Any,
    From,
    To,
    Either,
    Both,
    Address(u8),
    Receiver,
    Sender,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Host,
    Net,
    Port,
    Range,
    Proto,
    Chain,
    Gateway,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Qualifier {
    pub proto: &'static str,
    pub dir: Dir,
    pub kind: Kind,
}

pub enum Number {
    Is(u32),
    Named(String),
}

/// A value to compute from the packet.
#[derive(Clone, Debug)]
pub enum Relation {
    Number(u32),
    Length,
    Load {
        /// What the packet has to be, for the value to be there.
        check: Tree,
        from: Base,
        size: Size,
        index: Box<Relation>,
    },
    Negative(Box<Relation>),
    Sum(Sum, Box<Relation>, Box<Relation>),
    /// Zero, whatever this is; but the packet has to have it.
    Nothing(Box<Relation>),
}

/// A place in the packet: a number, on top of what a register place holds if there is one.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    place: Option<u8>,
    k: u32,
}
impl Spot {
    fn at(k: u32) -> Self {
        Spot { place: None, k }
    }
    fn on(self, more: u32) -> Self {
        Spot {
            k: self.k.wrapping_add(more),
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Base {
    At(Spot),
    /// Behind the IPv4 header that is there.
    Behind(Spot),
}

/// What the packets start with, or what comes after the last `mpls`, `pppoes`, or `geneve`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    Ethernet,
    /// Four bytes with the family, in the order of the machine that wrote it.
    Family {
        swapped: bool,
    },
    Raw,
    Four,
    Six,
    Cooked,
    Cooked2,
    /// From the number of the protocol on, as PPP over Ethernet has it.
    Ppp,
    /// The same on a serial line, where two bytes can come before the number, and the number
    /// can be a single one.
    Serial,
    Wifi,
    Labels,
    Other,
}

pub struct Maker {
    link: Link,
    /// The name of the link type in messages.
    name: String,
    /// Where the header of the link, the number of the protocol, and what it carries start.
    header: Spot,
    kind: Spot,
    body: Spot,
    /// From there to the network header, and to it when there is no SNAP header in between.
    net: u32,
    net_plain: u32,
    labelled: bool,
    wifi: bool,
    radiotap: bool,
    serial: bool,
    netmask: Option<u32>,
    /// Packets come from the kernel, and not from a file.
    live: bool,
    /// The program does not see the header of a cooked packet.
    headless: bool,
    /// Whether the kernel has taken a VLAN tag out of the packet, if that is known.
    taken: Option<bool>,
    /// The filter has the word `vlan`.
    pub tagged: bool,
    /// Behind `geneve` there may be no Ethernet header. Then these two places hold the same.
    maybe: Option<[u8; 2]>,
    /// The parts of `geneve` headers use these places, from the end on.
    places: u8,
    /// The filter asks what only the whole packet can tell, as this program puts it together.
    pub whole: bool,
}

/// Where the length of a radiotap header is kept, and where what a frame carries starts.
const RADIO: u8 = 15;
const FRAME: u8 = 14;
/// Where the number of the protocol starts on a serial line, and what follows it.
const NUMBER: u8 = 15;
const INSIDE: u8 = 14;

const IP: u32 = 0x800;
const IP6: u32 = 0x86dd;
const ARP: u32 = 0x806;
const RARP: u32 = 0x8035;
const ATALK: u32 = 0x809b;
const AARP: u32 = 0x80f3;
const IPX: u32 = 0x8137;
// These are no Ethernet types but the access points of LLC.
const SAP_STP: u32 = 0x42;
const SAP_IPX: u32 = 0xe0;
const SAP_NETBEUI: u32 = 0xf0;
const SAP_ISO: u32 = 0xfe;
/// The greatest length that a field for type or length can hold.
const LENGTHS: u32 = 1500;

pub struct Setting {
    pub link: u16,
    pub swapped: bool,
    pub netmask: Option<u32>,
    /// Packets come from the system, and not from a file.
    pub live: bool,
    /// The program is for the system, which does not see the header of a cooked packet, and
    /// can have taken a VLAN tag out of a frame.
    pub kernel: bool,
}

const NAMES: &[&str] = &[
    "link", "ip", "arp", "rarp", "sctp", "tcp", "udp", "icmp", "igmp", "igrp", "pim", "vrrp",
    "carp", "atalk", "aarp", "decnet", "lat", "sca", "moprc", "mopdl", "ip6", "icmp6", "ah", "esp",
    "iso", "esis", "isis", "clnp", "l1", "l2", "iih", "lsp", "snp", "csnp", "psnp", "stp", "ipx",
    "netbeui", "radio",
];

/// The kernel has taken a VLAN tag out of the frame.
pub fn is_taken() -> Tree {
    test(Spot::at(SYSTEM + 48), Size::Byte, 0, Is::Equal, 1)
}

impl Maker {
    pub fn new(setting: &Setting) -> Self {
        let (link, kind, body, net, net_plain) = match setting.link {
            links::ETHERNET => (Link::Ethernet, 12, 14, 0, 3),
            links::NULL | links::LOOP => (
                Link::Family {
                    swapped: setting.swapped,
                },
                0,
                4,
                0,
                0,
            ),
            links::RAW => (Link::Raw, 0, 0, 0, 0),
            links::IPV4 => (Link::Four, 0, 0, 0, 0),
            links::IPV6 => (Link::Six, 0, 0, 0, 0),
            links::PPP => (Link::Serial, 0, 0, 0, 0),
            links::PPP_ETHER => (Link::Ppp, 6, 8, 0, 0),
            links::COOKED if setting.kernel => (Link::Cooked, SYSTEM, 0, 0, 0),
            links::COOKED => (Link::Cooked, 14, 16, 0, 0),
            links::COOKED2 if setting.kernel => (Link::Cooked2, SYSTEM, 0, 0, 0),
            links::COOKED2 => (Link::Cooked2, 0, 20, 0, 0),
            links::WIFI | links::RADIOTAP => (Link::Wifi, 0, 0, 8, 3),
            _ => (Link::Other, 0, 0, 0, 0),
        };
        let wifi = link == Link::Wifi;
        let serial = link == Link::Serial;
        let radiotap = setting.link == links::RADIOTAP;
        let name = links::name(setting.link)
            .map_or(setting.link.to_string(), |(_, words)| words.to_string());
        Maker {
            link,
            name,
            header: Spot {
                place: radiotap.then_some(RADIO),
                k: 0,
            },
            kind: Spot {
                place: match link {
                    Link::Wifi => Some(FRAME),
                    Link::Serial => Some(NUMBER),
                    _ => None,
                },
                k: if wifi { 6 } else { kind },
            },
            body: Spot {
                place: (wifi || serial).then_some(if wifi { FRAME } else { INSIDE }),
                k: body,
            },
            net,
            net_plain,
            labelled: false,
            wifi,
            radiotap,
            serial,
            netmask: setting.netmask,
            live: setting.live,
            headless: setting.kernel && matches!(link, Link::Cooked | Link::Cooked2),
            taken: None,
            tagged: false,
            maybe: None,
            places: if wifi || serial { FRAME } else { RADIO + 1 },
            whole: false,
        }
    }

    /// Make a filter for frames without a tag that the kernel took, or for those with one.
    pub fn with_tag(mut self, taken: bool) -> Self {
        self.taken = Some(taken);
        self
    }

    pub fn proto(word: &str) -> Option<&'static str> {
        NAMES.iter().find(|name| **name == word).copied()
    }

    /// Put before a filter what finds the places that it uses.
    pub fn with_start(&self, tree: Tree) -> Tree {
        let uses = |place: u8| uses(&tree, place);
        let (radio, frame) = (uses(RADIO), uses(FRAME));
        if self.serial && (radio || frame) {
            return serial_start(frame).and(tree);
        }
        if !self.wifi || !(radio || frame) {
            return tree;
        }
        let mut start = Vec::new();
        if self.radiotap {
            // The length of the header, in the order of small machines.
            start.push(Tree::Do(vec![
                Op::A(Source::At(Size::Byte, 3)),
                Op::Sum(SHL, With::Number(8)),
                Op::ToX,
                Op::A(Source::At(Size::Byte, 2)),
                Op::Sum(OR, With::X),
                Op::Keep(RADIO),
            ]));
        }
        if frame {
            let radio = Spot {
                place: self.radiotap.then_some(RADIO),
                k: 0,
            };
            let mut ops = Vec::new();
            match radio.place {
                Some(place) => ops.push(Op::A(Source::Place(place))),
                None => ops.push(Op::A(Source::Number(0))),
            }
            ops.extend([Op::Sum(ADD, With::Number(24)), Op::Keep(FRAME)]);
            start.push(Tree::Do(ops));
            let more = |k| {
                Tree::Do(vec![
                    Op::A(Source::Place(FRAME)),
                    Op::Sum(ADD, With::Number(k)),
                    Op::Keep(FRAME),
                ])
            };
            let data = self.wifi_data();
            // Between two access points there is a fourth address, quality of service has two
            // bytes, and radiotap may say that zeros fill the header up to a multiple of four.
            let four = masked(radio, Size::Byte, 1, 3, 3).and(more(6));
            let quality = test(radio, Size::Byte, 0, Is::Shares, 0x80).and(more(2));
            let mut longer = Tree::All(vec![
                data,
                four.or(Tree::Always(true)),
                quality.or(Tree::Always(true)),
            ]);
            if self.radiotap {
                let flag =
                    |byte: u32, bit: u32| test(Spot::at(0), Size::Byte, byte, Is::Shares, bit);
                let filled = flag(4, 2).and(flag(7, 0x80).not()).and(
                    flag(4, 1)
                        .and(flag(16, 0x20))
                        .or(flag(4, 1).not().and(flag(8, 0x20))),
                );
                let odd = vec![
                    Op::X(Source::Place(RADIO)),
                    Op::A(Source::Place(FRAME)),
                    Op::Sum(SUB, With::X),
                ];
                longer = longer
                    .and(Tree::Test(odd, Is::Shares, With::Number(2)))
                    .and(filled)
                    .and(more(2));
            }
            start.push(longer.or(Tree::Always(true)));
        }
        start.push(tree);
        Tree::All(start)
    }

    /// There is a header of the link here.
    fn framed(&self) -> Tree {
        match self.maybe {
            None => Tree::Always(true),
            Some([header, body]) => {
                let ops = vec![Op::X(Source::Place(header)), Op::A(Source::Place(body))];
                Tree::Test(ops, Is::Equal, With::X).not()
            }
        }
    }
    fn wifi_data(&self) -> Tree {
        let kind = |bit| test(self.header, Size::Byte, 0, Is::Shares, bit);
        kind(4).not().and(kind(8))
    }

    fn network(&self) -> Spot {
        self.body.on(self.net)
    }

    /// The packet carries this protocol: an Ethernet type, or an access point of LLC.
    fn carries(&self, proto: u32) -> Made {
        let kind = |k| test(self.kind, Size::Half, 0, Is::Equal, k);
        let body = |size, at, k| test(self.body, size, at, Is::Equal, k);
        let snap = |vendor: u32, k| {
            body(Size::Word, 4, (vendor & 0xffff) << 16 | k).and(body(
                Size::Word,
                0,
                0xaaaa_0300 | vendor >> 16,
            ))
        };
        let access = |proto| match proto {
            SAP_ISO | SAP_NETBEUI => body(Size::Half, 0, proto << 8 | proto),
            _ => body(Size::Byte, 0, proto),
        };
        let vendor = if proto == ATALK { 0x08_0007 } else { 0 };
        let nibble = |v| masked(self.body, Size::Byte, 0, 0xf0, v);
        Ok(match self.link {
            Link::Ethernet => {
                let short = test(self.kind, Size::Half, 0, Is::Greater, LENGTHS).not();
                match proto {
                    SAP_IPX => kind(IPX).or(short.and(snap(0, IPX).or(access(proto)).or(body(
                        Size::Half,
                        0,
                        0xffff,
                    )))),
                    ATALK | AARP => kind(proto).or(short.and(snap(vendor, proto))),
                    ..=LENGTHS => short.and(access(proto)),
                    _ => kind(proto),
                }
            }
            Link::Wifi => self.wifi_data().and(match proto {
                ATALK => snap(vendor, proto),
                ..=LENGTHS => access(proto),
                _ => kind(proto),
            }),
            Link::Cooked => match proto {
                SAP_IPX => kind(IPX)
                    .or(kind(1))
                    .or(kind(4).and(access(proto).or(snap(0, IPX)))),
                ATALK | AARP => kind(proto).or(kind(4).and(snap(vendor, proto))),
                ..=LENGTHS => kind(4).and(access(proto)),
                _ => kind(proto),
            },
            Link::Cooked2 => kind(proto),
            Link::Ppp => kind(in_ppp(proto)),
            Link::Serial => {
                let k = in_ppp(proto);
                let one = test(self.kind, Size::Byte, 0, Is::Equal, k);
                match k {
                    ..=255 if k & 1 == 1 => kind(k).or(one),
                    _ => kind(k),
                }
            }
            Link::Family { swapped } => {
                let family = |k: u32| {
                    let k = if swapped { k.swap_bytes() } else { k };
                    test(self.kind, Size::Word, 0, Is::Equal, k)
                };
                match proto {
                    IP => family(2),
                    // The systems of the BSD family each have a number of their own for it.
                    IP6 => family(30).or(family(24)).or(family(28)),
                    _ => Tree::Always(false),
                }
            }
            Link::Raw => match proto {
                IP => nibble(0x40),
                IP6 => nibble(0x60),
                _ => Tree::Always(false),
            },
            Link::Four => Tree::Always(proto == IP),
            Link::Six => Tree::Always(proto == IP6),
            Link::Labels => {
                // Nothing says what is under labels but the last one's mark and its first bits.
                let last = masked(self.body, Size::Byte, 2u32.wrapping_neg(), 1, 1);
                match proto {
                    IP => last.and(nibble(0x40)),
                    IP6 => last.and(nibble(0x60)),
                    _ => return Err("unsupported protocol over mpls".into()),
                }
            }
            Link::Other => {
                return Err(format!(
                    "filters by protocol are not supported for {}",
                    self.name
                ))
            }
        })
    }

    /// An IPv4 packet with this protocol, or an IPv6 one, also behind a fragment header.
    fn four(&self, proto: u32) -> Made {
        Ok(self
            .carries(IP)?
            .and(test(self.network(), Size::Byte, 9, Is::Equal, proto)))
    }
    fn six_with(&self, proto: u32) -> Made {
        let next = |k| test(self.network(), Size::Byte, 6, Is::Equal, k);
        let behind = next(44).and(test(self.network(), Size::Byte, 40, Is::Equal, proto));
        Ok(self.carries(IP6)?.and(match proto {
            44 => next(44),
            _ => next(proto).or(behind),
        }))
    }

    /// The name of a protocol alone.
    pub fn abbreviation(&self, proto: &'static str) -> Made {
        let both = |k| Ok(self.four(k)?.or(self.six_with(k)?));
        let iso = |k| {
            let at = self.body.on(self.net_plain);
            Ok(self
                .carries(SAP_ISO)?
                .and(test(at, Size::Byte, 0, Is::Equal, k)))
        };
        let isis = |kinds: &[u32]| {
            let kinds = kinds.iter().map(|k| self.isis_kind(*k)).collect();
            Ok(iso(0x83)?.and(Tree::Any(kinds)))
        };
        match proto {
            "sctp" => both(132),
            "tcp" => both(6),
            "udp" => both(17),
            "pim" => both(103),
            "ah" => both(51),
            "esp" => both(50),
            "icmp" => self.four(1),
            "igmp" => self.four(2),
            "igrp" => self.four(9),
            "vrrp" | "carp" => self.four(112),
            "icmp6" => self.six_with(58),
            "clnp" => iso(0x81),
            "esis" => iso(0x82),
            "isis" => iso(0x83),
            "l1" => isis(&[26, 24, 18, 15, 17]),
            "l2" => isis(&[27, 25, 20, 16, 17]),
            "iih" => isis(&[17, 15, 16]),
            "lsp" => isis(&[18, 20]),
            "snp" => isis(&[27, 26, 24, 25]),
            "csnp" => isis(&[24, 25]),
            "psnp" => isis(&[26, 27]),
            "link" => Err("link layer applied in wrong context".into()),
            "radio" => Err("'radio' is not a valid protocol type".into()),
            _ => self.carries(ether_type(proto).unwrap_or(0)),
        }
    }
    fn isis_kind(&self, kind: u32) -> Tree {
        let at = self.body.on(self.net_plain);
        test(at, Size::Byte, 4, Is::Equal, kind)
    }

    /// `PROTO proto NUMBER`.
    fn with_proto(&self, q: Qualifier, k: u32) -> Made {
        match q.proto {
            "" => Ok(self.four(k)?.or(self.six_with(k)?)),
            "ip" => self.four(k),
            "ip6" => self.six_with(k),
            "link" => self.carries(k),
            "iso" => {
                let at = self.body.on(self.net_plain);
                Ok(self
                    .carries(SAP_ISO)?
                    .and(test(at, Size::Byte, 0, Is::Equal, k)))
            }
            "isis" => Ok(self.abbreviation("isis")?.and(self.isis_kind(k))),
            "arp" | "rarp" => Err(format!("{} does not encapsulate another protocol", q.proto)),
            "lat" | "sca" | "moprc" | "mopdl" => Err(format!(
                "{} does not encapsulate another protocol",
                q.proto.to_uppercase()
            )),
            "atalk" => Err("AppleTalk encapsulation is not specifiable".into()),
            "decnet" => Err("DECNET encapsulation is not specifiable".into()),
            "clnp" => Err("'clnp proto' is not supported".into()),
            proto => Err(format!("'{proto} proto' is bogus")),
        }
    }

    /// `protochain`: follow the headers that say what comes after them.
    fn chain(&self, q: Qualifier, proto: u32) -> Made {
        let net = self.network();
        let one = |six: bool| {
            let mut ops = Vec::new();
            match net.place {
                Some(place) => ops.push(Op::X(Source::Place(place))),
                None => ops.push(Op::X(Source::Number(0))),
            }
            // X goes from header to header, and the number of the next one is in A.
            if six {
                ops.extend([
                    Op::ToA,
                    Op::Sum(ADD, With::Number(40)),
                    Op::Keep(0),
                    Op::A(Source::Beyond(Size::Byte, net.k.wrapping_add(6))),
                ]);
            } else {
                ops.extend([
                    Op::A(Source::Beyond(Size::Byte, net.k)),
                    Op::Sum(AND, With::Number(15)),
                    Op::Sum(SHL, With::Number(2)),
                    Op::Sum(ADD, With::X),
                    Op::Keep(0),
                    Op::A(Source::Beyond(Size::Byte, net.k.wrapping_add(9))),
                ]);
            }
            ops.push(Op::X(Source::Place(0)));
            let start = ops.len();
            // How long a header is: its own number, plus one of these, times the other.
            let step = |more: u32, times: u32| {
                vec![
                    Op::A(Source::Beyond(Size::Byte, net.k)),
                    Op::Keep(1),
                    Op::A(Source::Beyond(Size::Byte, net.k.wrapping_add(1))),
                    Op::Sum(ADD, With::Number(more)),
                    Op::Sum(MUL, With::Number(times)),
                    Op::Sum(ADD, With::X),
                    Op::ToX,
                    Op::A(Source::Place(1)),
                ]
            };
            let options: &[u32] = if six { &[0, 60, 43, 44] } else { &[] };
            let mut body = Vec::new();
            let each = 9;
            // What it looks for, no next header, the headers with options, and AH.
            let tests = 2 + options.len() + 1;
            let (first, second) = (tests + 1, tests + 1 + if six { each } else { 0 });
            let end = second + each;
            for (n, k) in [proto, 59].into_iter().enumerate() {
                body.push(Op::JumpIf(k, (end - n - 1) as u8));
            }
            for k in options {
                body.push(Op::JumpIf(*k, (first - body.len() - 1) as u8));
            }
            body.push(Op::JumpIf(51, (second - body.len() - 1) as u8));
            body.push(Op::Jump((end - body.len() - 1) as i32));
            for (used, more, times) in [(six, 1, 8), (true, 2, 4)] {
                if used {
                    body.extend(step(more, times));
                    body.push(Op::Jump(-(body.len() as i32) - 1));
                }
            }
            debug_assert_eq!((start > 0, body.len()), (true, end));
            ops.extend(body);
            Tree::Loop(ops, proto)
        };
        let (four, six) = (
            Ok::<_, String>(self.carries(IP)?.and(one(false))),
            Ok::<_, String>(self.carries(IP6)?.and(one(true))),
        );
        match q.proto {
            "" => Ok(four?.or(six?)),
            "ip" => four,
            "ip6" => six,
            _ => Err("bad protocol applied for 'protochain'".into()),
        }
    }

    /// A number after a keyword.
    pub fn number(&mut self, q: Qualifier, k: u32) -> Made {
        match q.kind {
            Kind::Host | Kind::Net if q.proto == "decnet" => self.decnet(q, k),
            Kind::Host | Kind::Net if q.proto == "link" => Err("illegal link layer address".into()),
            Kind::Host => self.host(q, k, u32::MAX, false),
            Kind::Net => {
                let (net, mask) = grow(k, u32::MAX);
                self.host(q, net, mask, true)
            }
            Kind::Port | Kind::Range => {
                ports_only(q)?;
                if k > 65535 {
                    return Err(format!("illegal port number {k} > 65535"));
                }
                self.port(q, (k, k), None)
            }
            Kind::Proto => self.with_proto(q, k),
            Kind::Chain => self.chain(q, k),
            Kind::Gateway => Err("'gateway' requires a name".into()),
        }
    }

    /// Two to four numbers with dots: an address, or the start of one.
    pub fn dotted(&mut self, q: Qualifier, text: &str) -> Made {
        if q.proto == "decnet" && matches!(q.kind, Kind::Host | Kind::Net) {
            let mut parts = text.split('.').map(|part| part.parse::<u32>().unwrap_or(0));
            let (area, node) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
            return self.decnet(q, area << 10 | node);
        }
        let (net, bits) = part(text)?;
        let mask = prefix(bits);
        match q.kind {
            Kind::Host | Kind::Net if q.proto == "link" => Err("illegal link layer address".into()),
            Kind::Host => self.host(q, net, mask, false),
            Kind::Net => {
                let (net, mask) = grow(net, mask);
                self.host(q, net, mask, true)
            }
            Kind::Port | Kind::Range => {
                ports_only(q)?;
                Err(format!("illegal port number {net} > 65535"))
            }
            Kind::Proto => self.with_proto(q, net),
            Kind::Chain => self.chain(q, net),
            Kind::Gateway => Err("'gateway' requires a name".into()),
        }
    }

    /// `net ADDRESS/BITS` and `net ADDRESS mask MASK`.
    pub fn net(&mut self, q: Qualifier, text: &str, bits: Option<u32>, mask: &str) -> Made {
        let (net, _) = part(text)?;
        let (mask, whole) = match bits {
            Some(bits) if bits > 32 => return Err("mask length must be <= 32".into()),
            Some(bits) => (prefix(bits), format!("{text}/{bits}")),
            None => (part(mask)?.0, format!("{text} mask {mask}")),
        };
        if net & !mask != 0 {
            return Err(format!("non-network bits set in \"{whole}\""));
        }
        if q.kind != Kind::Net {
            return Err("Mask syntax for networks only".into());
        }
        if q.proto == "link" {
            return Err("illegal link layer address".into());
        }
        self.host(q, net, mask, true)
    }

    pub fn six(&mut self, q: Qualifier, address: Ipv6Addr, text: &str, bits: Option<u32>) -> Made {
        if bits.is_some_and(|bits| bits > 128) {
            return Err("mask length must be <= 128".into());
        }
        let length = bits.unwrap_or(128);
        let mask = u128::MAX.checked_shl(128 - length).unwrap_or(0);
        if u128::from(address) & !mask != 0 {
            return Err(format!("non-network bits set in \"{text}/{length}\""));
        }
        match q.kind {
            Kind::Host if bits.is_some() => Err("Mask syntax for networks only".into()),
            Kind::Host | Kind::Net => self.host6(q, address.into(), mask, q.kind == Kind::Net),
            _ => Err("invalid qualifier against IPv6 address".into()),
        }
    }

    pub fn mac(&mut self, q: Qualifier, mac: [u8; 6]) -> Made {
        if q.proto != "link" || q.kind != Kind::Host {
            return Err("ethernet address used in non-ether expression".into());
        }
        self.station(mac, q.dir)
    }

    /// A name after a keyword.
    pub fn name(&mut self, q: Qualifier, name: &str) -> Made {
        match q.kind {
            Kind::Host if q.proto == "link" => match ether_host(name) {
                Some(mac) => self.station(mac, q.dir),
                None => Err(format!("unknown ether host '{name}'")),
            },
            Kind::Host if q.proto == "decnet" => Err(format!(
                "decnet name support not included, '{name}' cannot be translated"
            )),
            Kind::Host => {
                let found = bu_inet::host(name.as_bytes())
                    .map(|(_, found)| found)
                    .unwrap_or_default();
                if found.is_empty() {
                    return Err(format!("unknown host '{name}'"));
                }
                // The name may have addresses that the protocol before it does not.
                let fits = |ip: &IpAddr| match q.proto {
                    "ip" => ip.is_ipv4(),
                    "ip6" => ip.is_ipv6(),
                    _ => true,
                };
                let mut tree = Tree::Always(false);
                let mut any = false;
                for ip in found.iter().filter(|ip| fits(ip)) {
                    any = true;
                    tree = tree.or(match ip {
                        IpAddr::V4(ip) => self.host(q, (*ip).into(), u32::MAX, false)?,
                        IpAddr::V6(ip) => self.host6(q, (*ip).into(), u128::MAX, false)?,
                    });
                }
                match any {
                    true => Ok(tree),
                    false => Err(format!(
                        "unknown host '{name}' for specified address family"
                    )),
                }
            }
            Kind::Net => {
                let net = network(name).ok_or_else(|| format!("unknown network '{name}'"))?;
                let (net, mask) = grow(net, u32::MAX);
                self.host(q, net, mask, true)
            }
            Kind::Port => {
                ports_only(q)?;
                let (port, proto) =
                    service(name).ok_or_else(|| format!("unknown port '{name}'"))?;
                agrees(q, name, proto)?;
                self.port(q, (port, port), proto)
            }
            Kind::Range => {
                ports_only(q)?;
                let (low, high, proto) = range(name)?;
                agrees(q, name, proto)?;
                self.port(q, (low.min(high), low.max(high)), proto)
            }
            Kind::Proto => {
                let k = self.proto_number(q, name)?;
                self.with_proto(q, k)
            }
            Kind::Chain => {
                let k = self.proto_number(q, name)?;
                self.chain(q, k)
            }
            Kind::Gateway => Err("'gateway' not supported in this configuration".into()),
        }
    }

    fn proto_number(&self, q: Qualifier, name: &str) -> Made<u32> {
        match q.proto {
            "" | "ip" | "ip6" => protocol(name).ok_or(format!("unknown ip proto '{name}'")),
            "iso" => match name {
                "clnp" => Ok(0x81),
                "esis" => Ok(0x82),
                "isis" => Ok(0x83),
                _ => Err(format!("unknown osi proto '{name}'")),
            },
            "link" => ether_type(name).ok_or(format!("unknown ether proto '{name}'")),
            // What stands before it is wrong, whatever the name is.
            _ => Ok(0),
        }
    }

    /// A pair of fields, one for each direction, that have to be so.
    fn either(&self, dir: Dir, field: impl Fn(bool) -> Tree) -> Made {
        Ok(match dir {
            Dir::From => field(true),
            Dir::To => field(false),
            Dir::Any | Dir::Either => field(true).or(field(false)),
            Dir::Both => field(true).and(field(false)),
            _ => return Err(not_for(dir, "addresses other than 802.11 MAC addresses")),
        })
    }

    fn host(&self, q: Qualifier, address: u32, mask: u32, net: bool) -> Made {
        let ends = |from: u32, to: u32| {
            self.either(q.dir, |sender| {
                let at = if sender { from } else { to };
                masked(self.network(), Size::Word, at, mask, address)
            })
        };
        let ip = || Ok::<_, String>(self.carries(IP)?.and(ends(12, 16)?));
        let arp = |kind| Ok::<_, String>(self.carries(kind)?.and(ends(14, 24)?));
        let title = match q.proto {
            "" if self.labelled => return ip(),
            "" => return Ok(ip()?.or(arp(ARP)?).or(arp(RARP)?)),
            "ip" => return ip(),
            "arp" => return arp(ARP),
            "rarp" => return arp(RARP),
            "ip6" => return Err("'ip6' modifier applied to ip host".into()),
            "atalk" => "AppleTalk",
            "aarp" => "AARP",
            "lat" => "LAT",
            "sca" => "SCA",
            "moprc" => "MOPRC",
            "mopdl" => "MOPDL",
            "iso" => "ISO",
            "ipx" => "IPX",
            proto => {
                let what = if net { "net" } else { "host" };
                return Err(format!("'{proto}' modifier applied to {what}"));
            }
        };
        Err(format!("{title} host filtering not implemented"))
    }

    fn host6(&self, q: Qualifier, address: u128, mask: u128, net: bool) -> Made {
        if !matches!(q.proto, "" | "ip6") {
            let what = if net { "ip6 net" } else { "ip6 host" };
            return Err(match q.proto {
                "link" => format!("link-layer modifier applied to {what}"),
                "atalk" => format!("AppleTalk modifier applied to {what}"),
                proto => format!("'{proto}' modifier applied to {what}"),
            });
        }
        let ends = self.either(q.dir, |sender| {
            let at = if sender { 8 } else { 24 };
            let mut tree = Tree::Always(true);
            for n in 0..4u32 {
                let of = |whole: u128| (whole >> (96 - 32 * n)) as u32;
                if of(mask) != 0 {
                    tree = tree.and(masked(
                        self.network(),
                        Size::Word,
                        at + 4 * n,
                        of(mask),
                        of(address),
                    ));
                }
            }
            tree
        })?;
        Ok(self.carries(IP6)?.and(ends))
    }

    /// DECnet has its addresses at one of four places, by the flags before them. Its numbers have
    /// their low byte first.
    fn decnet(&self, q: Qualifier, address: u32) -> Made {
        let address = u32::from((address as u16).swap_bytes());
        let net = self.network();
        let field = |sender: bool| {
            let forms = [
                (Size::Byte, 0x07, 0x02, [5, 3]),
                (Size::Half, 0xff07, 0x8102, [6, 4]),
                (Size::Byte, 0x07, 0x06, [17, 9]),
                (Size::Half, 0xff07, 0x8106, [18, 10]),
            ];
            Tree::Any(
                forms
                    .into_iter()
                    .map(|(size, mask, flags, at)| {
                        let at = at[usize::from(!sender)];
                        masked(net, size, 2, mask, flags).and(test(
                            net,
                            Size::Half,
                            at,
                            Is::Equal,
                            address,
                        ))
                    })
                    .collect(),
            )
        };
        Ok(self.carries(0x6003)?.and(self.either(q.dir, field)?))
    }

    fn port(&self, q: Qualifier, (low, high): (u32, u32), named: Option<u32>) -> Made {
        let protos: &[u32] = match (q.proto, &named) {
            ("tcp", _) => &[6],
            ("udp", _) => &[17],
            ("sctp", _) => &[132],
            (_, Some(k)) => std::slice::from_ref(k),
            _ => &[132, 6, 17],
        };
        let ranged = q.kind == Kind::Range;
        let ends = |base: Base| {
            self.either(q.dir, |sender| {
                let at = if sender { 0 } else { 2 };
                if ranged {
                    test_from(base, Size::Half, at, Is::AtLeast, low)
                        .and(test_from(base, Size::Half, at, Is::Greater, high).not())
                } else {
                    test_from(base, Size::Half, at, Is::Equal, low)
                }
            })
        };
        let net = self.network();
        let any = |at: u32| {
            let one = |k: &u32| test(net, Size::Byte, at, Is::Equal, *k);
            Tree::Any(protos.iter().map(one).collect())
        };
        let six = self
            .carries(IP6)?
            .and(any(6))
            .and(ends(Base::At(net.on(40)))?);
        let four = self
            .carries(IP)?
            .and(any(9))
            .and(self.first_fragment())
            .and(ends(Base::Behind(net))?);
        Ok(six.or(four))
    }

    fn first_fragment(&self) -> Tree {
        test(self.network(), Size::Half, 6, Is::Shares, 0x1fff).not()
    }

    /// An Ethernet address, or one of the four in a wireless frame.
    fn station(&self, mac: [u8; 6], dir: Dir) -> Made {
        let low = u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]);
        let high = u32::from(mac[0]) << 8 | u32::from(mac[1]);
        let is = |at: u32| {
            test(self.header, Size::Word, at + 2, Is::Equal, low).and(test(
                self.header,
                Size::Half,
                at,
                Is::Equal,
                high,
            ))
        };
        if self.link == Link::Ethernet {
            return match dir {
                Dir::Address(_) | Dir::Receiver | Dir::Sender => Err(format!(
                    "{} only supported on 802.11 with 802.11 headers",
                    quoted(dir)
                )),
                _ => Ok(self
                    .framed()
                    .and(self.either(dir, |sender| is(if sender { 6 } else { 0 }))?)),
            };
        }
        if self.link != Link::Wifi {
            return Err("ethernet addresses supported only on ethernet/FDDI/token ring/802.11/ATM LANE/Fibre Channel".into());
        }
        let bits = |mask, k| masked(self.header, Size::Byte, 0, mask, k);
        // Acknowledgments and what clears the way have a single address.
        let second = || {
            bits(0x0c, 4)
                .and(bits(0xf0, 0xc0).or(bits(0xf0, 0xd0)))
                .not()
                .and(is(10))
        };
        let data = test(self.header, Size::Byte, 0, Is::Shares, 8);
        Ok(match dir {
            Dir::Address(1) => is(4),
            Dir::Address(2) => second(),
            Dir::Address(3) => bits(0x0c, 4).not().and(is(16)),
            Dir::Address(_) => masked(self.header, Size::Byte, 1, 3, 3).and(is(24)),
            Dir::Receiver => data.and(is(4)),
            Dir::Sender => data.and(second()),
            _ => self.either(dir, |sender| self.wifi_end(sender, is))?,
        })
    }

    /// Where the address of the sender or the receiver is depends on whether a frame goes to or
    /// comes from an access point.
    fn wifi_end(&self, sender: bool, is: impl Fn(u32) -> Tree) -> Tree {
        let kind = |bit| test(self.header, Size::Byte, 0, Is::Shares, bit);
        let to = || test(self.header, Size::Byte, 1, Is::Shares, 1);
        let from = || test(self.header, Size::Byte, 1, Is::Shares, 2);
        let data = if sender {
            from()
                .and(to().and(is(24)).or(to().not().and(is(16))))
                .or(from().not().and(is(10)))
        } else {
            to().and(is(16)).or(to().not().and(is(4)))
        };
        let others = is(if sender { 10 } else { 4 });
        kind(4)
            .not()
            .and(kind(8).and(data).or(kind(8).not().and(others)))
    }

    pub fn broadcast(&mut self, proto: &str) -> Made {
        match proto {
            "" | "link" => match self.link {
                Link::Ethernet | Link::Wifi => self.station([0xff; 6], Dir::To),
                _ => Err("not a broadcast link".into()),
            },
            "ip" => {
                let Some(netmask) = self.netmask else {
                    return Err("netmask not known, so 'ip broadcast' not supported".into());
                };
                let hosts = !netmask;
                let to = |k| masked(self.network(), Size::Word, 16, hosts, k);
                Ok(self.carries(IP)?.and(to(0).or(to(hosts))))
            }
            _ => Err("only link-layer/IP broadcast filters supported".into()),
        }
    }

    pub fn multicast(&mut self, proto: &str) -> Made {
        let network = |at, is, k| test(self.network(), Size::Byte, at, is, k);
        let group = |at| test(self.header, Size::Byte, at, Is::Shares, 1);
        match (proto, self.link) {
            ("ip", _) => Ok(self.carries(IP)?.and(network(16, Is::AtLeast, 224))),
            ("ip6", _) => Ok(self.carries(IP6)?.and(network(24, Is::Equal, 255))),
            ("" | "link", Link::Ethernet) => Ok(self.framed().and(group(0))),
            ("" | "link", Link::Wifi) => Ok(self.wifi_end(false, group)),
            _ => Err("link-layer multicast filters supported only on ethernet/FDDI/token ring/ARCNET/802.11/ATM LANE/Fibre Channel".into()),
        }
    }

    pub fn length(&mut self, most: bool, k: u32) -> Tree {
        self.whole |= self.headless;
        let is = if most { Is::Greater } else { Is::AtLeast };
        let tree = Tree::Test(vec![Op::A(Source::Length)], is, With::Number(k));
        if most {
            tree.not()
        } else {
            tree
        }
    }

    pub fn way(&mut self, inbound: bool) -> Made {
        let out = match self.link {
            _ if self.headless => test(Spot::at(SYSTEM + 4), Size::Half, 0, Is::Equal, 4),
            Link::Cooked => test(self.header, Size::Half, 0, Is::Equal, 4),
            Link::Cooked2 => test(self.header, Size::Byte, 10, Is::Equal, 4),
            _ if self.live => test(Spot::at(SYSTEM + 4), Size::Half, 0, Is::Equal, 4),
            _ => {
                return Err(format!(
                    "inbound/outbound not supported on {} when reading savefiles",
                    self.name
                ))
            }
        };
        Ok(if inbound { out.not() } else { out })
    }

    pub fn interface(&mut self, k: u32) -> Made {
        match self.link {
            Link::Cooked2 if !self.headless => Ok(test(self.header, Size::Word, 4, Is::Equal, k)),
            _ if self.live => Ok(test(Spot::at(SYSTEM + 8), Size::Word, 0, Is::Equal, k)),
            _ => Err(format!(
                "ifindex not supported on {} when reading savefiles",
                self.name
            )),
        }
    }

    /// `vlan`: all that comes after it is about what is behind the tag.
    pub fn vlan(&mut self, id: Option<u32>) -> Made {
        if self.labelled {
            return Err("no VLAN match after MPLS".into());
        }
        if let Some(id) = id.filter(|id| *id > 4095) {
            return Err(format!("VLAN tag {id} greater than maximum 4095"));
        }
        if !matches!(self.link, Link::Ethernet | Link::Wifi) {
            return Err(format!("no VLAN support for {}", self.name));
        }
        self.tagged = true;
        if self.taken == Some(true) {
            // It is this tag, and what follows it is where it always is.
            self.taken = Some(false);
            let tag = Spot::at(SYSTEM + 44);
            return Ok(match id {
                Some(id) => masked(tag, Size::Half, 0, 0xfff, id),
                None => is_taken(),
            });
        }
        let mut tree = self
            .carries(0x8100)?
            .or(self.carries(0x88a8)?)
            .or(self.carries(0x9100)?);
        let tag = match self.link {
            Link::Wifi => self.body.on(8),
            _ => self.body,
        };
        if let Some(id) = id {
            tree = tree.and(masked(tag, Size::Half, 0, 0xfff, id));
        }
        self.kind = self.kind.on(4);
        self.body = self.body.on(4);
        Ok(tree)
    }

    pub fn mpls(&mut self, label: Option<u32>) -> Made {
        if let Some(label) = label.filter(|label| *label > 0xf_ffff) {
            return Err(format!("MPLS label {label} greater than maximum 1048575"));
        }
        let mut tree = match self.link {
            Link::Ethernet | Link::Ppp | Link::Serial => self.carries(0x8847)?,
            // There is one more if the last one before is not marked.
            Link::Labels => test(self.body, Size::Byte, 2u32.wrapping_neg(), Is::Shares, 1).not(),
            _ => return Err(format!("no MPLS support for {}", self.name)),
        };
        if let Some(label) = label {
            tree = tree.and(masked(self.body, Size::Word, 0, 0xffff_f000, label << 12));
        }
        self.labelled = true;
        self.link = Link::Labels;
        self.body = self.body.on(4);
        Ok(tree)
    }

    pub fn discovery(&mut self) -> Made {
        self.carries(0x8863)
    }
    pub fn session(&mut self, id: Option<u32>) -> Made {
        if let Some(id) = id.filter(|id| *id > 65535) {
            return Err(format!(
                "PPPoE session number {id} greater than maximum 65535"
            ));
        }
        let mut tree = self.carries(0x8864)?;
        let body = self.network();
        if let Some(id) = id {
            tree = tree.and(masked(body, Size::Word, 0, 0xffff, id));
        }
        self.link = Link::Ppp;
        self.name = "PPP".into();
        self.header = body.on(6);
        self.kind = body.on(6);
        self.body = body.on(8);
        (self.net, self.net_plain) = (0, 0);
        Ok(tree)
    }

    /// `geneve`: a header of its own behind UDP, and in it an Ethernet frame or a bare packet.
    pub fn geneve(&mut self, network: Option<u32>) -> Made {
        if let Some(k) = network.filter(|k| *k > 0xff_ffff) {
            return Err(format!("Geneve VNI {k} greater than maximum 16777215"));
        }
        if self.places < 8 {
            return Err("too many geneve headers in one filter".into());
        }
        let net = self.network();
        let [header, kind, body] = [1, 2, 3].map(|n| self.places - n);
        self.places -= 3;
        let checks = |base: Base| {
            let port = test_from(base, Size::Half, 2, Is::Equal, 6081);
            let version = masked_from(base, Size::Byte, 8, 0xc0, 0);
            let number = network
                .map(|k| masked_from(base, Size::Word, 12, 0xffff_ff00, k << 8))
                .unwrap_or(Tree::Always(true));
            let mut ops = Vec::new();
            address(base, &mut ops);
            ops.push(Op::Sum(ADD, With::Number(8)));
            ops.push(Op::Keep(header));
            port.and(version).and(number).and(Tree::Do(ops))
        };
        let udp = |at| test(net, Size::Byte, at, Is::Equal, 17);
        let four = self
            .carries(IP)?
            .and(udp(9))
            .and(self.first_fragment())
            .and(checks(Base::Behind(net)));
        let six = self
            .carries(IP6)?
            .and(udp(6))
            .and(checks(Base::At(net.on(40))));
        let spot = |place| Spot {
            place: Some(place),
            k: 0,
        };
        // Its options have a length in words of four bytes.
        let inside = Tree::Do(vec![
            Op::X(Source::Place(header)),
            Op::ToA,
            Op::Sum(ADD, With::Number(2)),
            Op::Keep(kind),
            Op::A(Source::Beyond(Size::Byte, 0)),
            Op::Sum(AND, With::Number(0x3f)),
            Op::Sum(SHL, With::Number(2)),
            Op::Sum(ADD, With::Number(8)),
            Op::Sum(ADD, With::X),
            Op::Keep(body),
            Op::Keep(header),
        ]);
        let ethernet = test(spot(kind), Size::Half, 0, Is::Equal, 0x6558).and(Tree::Do(vec![
            Op::A(Source::Place(body)),
            Op::Keep(header),
            Op::Sum(ADD, With::Number(12)),
            Op::Keep(kind),
            Op::Sum(ADD, With::Number(2)),
            Op::Keep(body),
        ]));
        self.link = Link::Ethernet;
        self.name = "Ethernet".into();
        (self.header, self.kind, self.body) = (spot(header), spot(kind), spot(body));
        (self.net, self.net_plain) = (0, 3);
        self.maybe = Some([header, body]);
        Ok(four
            .or(six)
            .and(inside)
            .and(ethernet.or(Tree::Always(true))))
    }

    pub fn llc(&mut self, kind: Option<&str>) -> Made {
        let is = match self.link {
            Link::Ethernet => {
                let long = test(self.kind, Size::Half, 0, Is::Greater, LENGTHS);
                long.not()
                    .and(test(self.body, Size::Half, 0, Is::Equal, 0xffff).not())
            }
            Link::Wifi => self.wifi_data(),
            _ => return Err(format!("'llc' not supported for {}", self.name)),
        };
        let (mask, k) = match kind {
            None => return Ok(is),
            Some("i") => (0x01, 0x00),
            Some("s") => (0x03, 0x01),
            Some("u") => (0x03, 0x03),
            Some("rr") => (0x0f, 0x01),
            Some("rnr") => (0x0f, 0x05),
            Some("rej") => (0x0f, 0x09),
            Some("ui") => (0xef, 0x03),
            Some("ua") => (0xef, 0x63),
            Some("disc") => (0xef, 0x43),
            Some("sabme") => (0xef, 0x6f),
            Some("test") => (0xef, 0xe3),
            Some("xid") => (0xef, 0xaf),
            Some("frmr") => (0xef, 0x87),
            Some(name) => return Err(format!("unknown LLC type name \"{name}\"")),
        };
        Ok(is.and(masked(self.body, Size::Byte, 2, mask, k)))
    }

    fn wifi_only(&self, what: &str) -> Made<()> {
        match self.link {
            Link::Wifi => Ok(()),
            _ => Err(what.into()),
        }
    }
    pub fn wifi_type(&self, kind: Number) -> Made<u32> {
        match kind {
            Number::Is(k) if k & !0x0c != 0 => Err(format!("invalid 802.11 type value 0x{k:02x}")),
            Number::Is(k) => Ok(k),
            Number::Named(name) => match name.as_str() {
                "mgt" | "management" => Ok(0),
                "ctl" | "control" => Ok(4),
                "data" => Ok(8),
                _ => Err(format!("unknown 802.11 type name \"{name}\"")),
            },
        }
    }
    pub fn wifi_is(&self, kind: u32, sub: Option<Number>) -> Made {
        let (mask, k) = match sub {
            None => (0x0c, kind),
            Some(Number::Is(sub)) if sub & !0xf0 != 0 => {
                return Err(format!("invalid 802.11 subtype value 0x{sub:02x}"))
            }
            Some(Number::Is(sub)) => (0xfc, kind | sub),
            Some(Number::Named(name)) => {
                let found = SUBTYPES
                    .iter()
                    .find(|(of, sub, _)| *of == kind && *sub == name);
                let found =
                    found.ok_or_else(|| format!("unknown 802.11 subtype name \"{name}\""))?;
                (0xfc, kind | found.2)
            }
        };
        self.wifi_only("802.11 link-layer types supported only on 802.11")?;
        Ok(masked(self.header, Size::Byte, 0, mask, k))
    }
    pub fn wifi_subtype(&self, name: &str) -> Made {
        let found = SUBTYPES.iter().find(|(_, sub, _)| *sub == name);
        let (kind, _, sub) = found.ok_or("unknown 802.11 type name")?;
        self.wifi_is(*kind, Some(Number::Is(*sub)))
    }
    pub fn wifi_way(&self, way: Number) -> Made {
        let k = match way {
            Number::Is(k) => k,
            Number::Named(name) => match name.as_str() {
                "nods" => 0,
                "tods" => 1,
                "fromds" => 2,
                "dstods" => 3,
                _ => return Err("unknown 802.11 direction".into()),
            },
        };
        self.wifi_only("frame direction supported only with 802.11 headers")?;
        Ok(masked(self.header, Size::Byte, 1, 3, k))
    }

    /// `PROTO[INDEX:SIZE]`.
    pub fn load(&mut self, proto: &'static str, index: Relation, size: u32) -> Made<Relation> {
        let size = match size {
            1 => Size::Byte,
            2 => Size::Half,
            4 => Size::Word,
            _ => return Err("data size must be 1, 2, or 4".into()),
        };
        let net = self.network();
        let behind = |tree: Tree| {
            Ok::<_, String>((
                self.carries(IP)?.and(tree).and(self.first_fragment()),
                Base::Behind(net),
            ))
        };
        let (check, from) = match proto {
            "link" => {
                self.whole |= self.headless;
                (self.framed(), Base::At(self.header))
            }
            "radio" if self.radiotap => (Tree::Always(true), Base::At(Spot::at(0))),
            "radio" => return Err("radio information not present in capture".into()),
            "ip" | "ip6" | "arp" | "rarp" | "atalk" | "decnet" | "lat" | "sca" | "moprc"
            | "mopdl" => (self.carries(ether_type(proto).unwrap_or(0))?, Base::At(net)),
            "sctp" | "tcp" | "udp" | "icmp" | "igmp" | "igrp" | "pim" | "vrrp" | "carp" => {
                behind(self.abbreviation(proto)?)?
            }
            "icmp6" => (
                self.carries(IP6)?
                    .and(test(net, Size::Byte, 6, Is::Equal, 58)),
                Base::At(net.on(40)),
            ),
            _ => return Err("unsupported index operation".into()),
        };
        Ok(Relation::Load {
            check,
            from,
            size,
            index: Box::new(index),
        })
    }

    pub fn relation(&mut self, left: &Relation, sign: &str, right: &Relation) -> Made {
        let (is, not) = match sign {
            "=" => (Is::Equal, false),
            "!=" => (Is::Equal, true),
            ">" => (Is::Greater, false),
            ">=" => (Is::AtLeast, false),
            "<" => (Is::AtLeast, true),
            _ => (Is::Greater, true),
        };
        self.whole |= self.headless && (has_length(left) || has_length(right));
        let mut checks = Tree::Always(true);
        for side in [left, right] {
            let mut list = Vec::new();
            needs(side, &mut list);
            for check in list {
                checks = checks.and(check);
            }
        }
        let mut places = Places::new(self.places);
        let mut ops = Vec::new();
        let mut not = not;
        let tree = match (left, right) {
            (Relation::Number(a), Relation::Number(b)) => Tree::Always(match is {
                Is::Equal => a == b,
                Is::Greater => a > b,
                _ => a >= b,
            }),
            (left, Relation::Number(k)) => {
                let (mut left, mut k) = (left, *k);
                let equal = is == Is::Equal;
                while let (true, Relation::Sum(SUB, a, b)) = (equal, left) {
                    let Relation::Number(b) = **b else {
                        break;
                    };
                    (left, k) = (a, k.wrapping_add(b));
                }
                match left {
                    // Is the difference nothing? Then the two are equal.
                    Relation::Sum(SUB, a, b) if equal && k == 0 => {
                        two(a, b, &mut ops, &mut places)?;
                        Tree::Test(ops, is, With::X)
                    }
                    Relation::Sum(AND, a, b) if equal && k == 0 && number(b).is_some() => {
                        value(a, &mut ops, &mut places)?;
                        not = !not;
                        Tree::Test(ops, Is::Shares, With::Number(number(b).unwrap_or(0)))
                    }
                    left => {
                        value(left, &mut ops, &mut places)?;
                        Tree::Test(ops, is, With::Number(k))
                    }
                }
            }
            (left, right) => {
                two(left, right, &mut ops, &mut places)?;
                Tree::Test(ops, is, With::X)
            }
        };
        Ok(checks.and(if not { tree.not() } else { tree }))
    }
}

fn number(relation: &Relation) -> Option<u32> {
    match relation {
        Relation::Number(k) => Some(*k),
        _ => None,
    }
}
fn has_length(relation: &Relation) -> bool {
    match relation {
        Relation::Length => true,
        Relation::Number(_) => false,
        Relation::Load { index: a, .. } | Relation::Negative(a) | Relation::Nothing(a) => {
            has_length(a)
        }
        Relation::Sum(_, a, b) => has_length(a) || has_length(b),
    }
}
/// What a packet has to be for this to have a value.
fn needs(relation: &Relation, list: &mut Vec<Tree>) {
    match relation {
        Relation::Number(_) | Relation::Length => {}
        Relation::Load { check, index, .. } => {
            needs(index, list);
            list.push(check.clone());
        }
        Relation::Negative(a) | Relation::Nothing(a) => needs(a, list),
        Relation::Sum(_, a, b) => {
            needs(a, list);
            needs(b, list);
        }
    }
}

/// Which of the places are in use, with the next free one after the last.
struct Places {
    used: u16,
    next: u8,
}
impl Places {
    fn new(most: u8) -> Self {
        Places {
            used: u16::MAX.checked_shl(most.into()).unwrap_or(0),
            next: 0,
        }
    }
    fn take(&mut self) -> Made<u8> {
        for n in 0..16 {
            let place = (self.next + n) % 16;
            if self.used & 1 << place == 0 {
                self.used |= 1 << place;
                self.next = (place + 1) % 16;
                return Ok(place);
            }
        }
        Err("too many registers needed to evaluate expression".into())
    }
    fn free(&mut self, place: u8) {
        self.used &= !(1 << place);
    }
}

/// Leave a value in A. The place that is given back is kept for it, though it is used only when
/// A is needed before the value is.
fn value(relation: &Relation, ops: &mut Vec<Op>, places: &mut Places) -> Made<u8> {
    match relation {
        Relation::Number(k) => ops.push(Op::A(Source::Number(*k))),
        Relation::Length => ops.push(Op::A(Source::Length)),
        Relation::Nothing(_) => ops.push(Op::A(Source::Number(0))),
        Relation::Negative(a) => {
            let place = value(a, ops, places)?;
            places.free(place);
            places.next = place;
            ops.push(Op::Negate);
        }
        Relation::Sum(op, a, b) => {
            let place = if let Relation::Number(k) = **b {
                let first = value(a, ops, places)?;
                ops.push(Op::Sum(*op, With::Number(k)));
                let second = places.take()?;
                places.free(first);
                second
            } else {
                let place = two(a, b, ops, places)?;
                ops.push(Op::Sum(*op, With::X));
                place
            };
            places.free(place);
            places.next = place;
        }
        Relation::Load {
            from, size, index, ..
        } => {
            let first;
            if let Relation::Number(k) = **index {
                first = places.take()?;
                match *from {
                    Base::At(spot) => at(spot.on(k), *size, ops),
                    Base::Behind(spot) => {
                        behind(spot, ops);
                        ops.push(Op::A(Source::Beyond(*size, spot.k.wrapping_add(k))));
                    }
                }
            } else {
                first = value(index, ops, places)?;
                let spot = match *from {
                    Base::At(spot) => {
                        if let Some(place) = spot.place {
                            ops.push(Op::X(Source::Place(place)));
                            ops.push(Op::Sum(ADD, With::X));
                        }
                        spot
                    }
                    Base::Behind(spot) => {
                        if spot.place.is_some() {
                            ops.push(Op::Keep(first));
                            behind(spot, ops);
                            ops.push(Op::A(Source::Place(first)));
                        } else {
                            behind(spot, ops);
                        }
                        ops.push(Op::Sum(ADD, With::X));
                        spot
                    }
                };
                ops.push(Op::ToX);
                ops.push(Op::A(Source::Beyond(*size, spot.k)));
            }
            let place = places.take()?;
            places.free(first);
            return Ok(place);
        }
    }
    places.take()
}

/// Leave the first in A and the second in X.
fn two(a: &Relation, b: &Relation, ops: &mut Vec<Op>, places: &mut Places) -> Made<u8> {
    let first = value(a, ops, places)?;
    let known = match a {
        Relation::Number(k) => {
            ops.pop();
            Some(*k)
        }
        _ => {
            ops.push(Op::Keep(first));
            None
        }
    };
    let second = value(b, ops, places)?;
    ops.push(Op::ToX);
    ops.push(Op::A(known.map_or(Source::Place(first), Source::Number)));
    places.free(first);
    Ok(second)
}

/// Load from a place into A.
fn at(spot: Spot, size: Size, ops: &mut Vec<Op>) {
    match spot.place {
        None => ops.push(Op::A(Source::At(size, spot.k))),
        Some(place) => ops.extend([
            Op::X(Source::Place(place)),
            Op::A(Source::Beyond(size, spot.k)),
        ]),
    }
}
/// Leave in X how far it is from the start of an IPv4 header to its end, on top of what its own
/// place holds.
fn behind(spot: Spot, ops: &mut Vec<Op>) {
    match spot.place {
        None => ops.push(Op::X(Source::HeaderAt(spot.k))),
        Some(place) => ops.extend([
            Op::X(Source::Place(place)),
            Op::A(Source::Beyond(Size::Byte, spot.k)),
            Op::Sum(AND, With::Number(15)),
            Op::Sum(SHL, With::Number(2)),
            Op::Sum(ADD, With::X),
            Op::ToX,
        ]),
    }
}
/// Leave a place itself in A.
fn address(base: Base, ops: &mut Vec<Op>) {
    let spot = match base {
        Base::At(spot) => {
            match spot.place {
                None => ops.push(Op::A(Source::Number(0))),
                Some(place) => ops.push(Op::A(Source::Place(place))),
            }
            spot
        }
        Base::Behind(spot) => {
            behind(spot, ops);
            ops.push(Op::ToA);
            spot
        }
    };
    ops.push(Op::Sum(ADD, With::Number(spot.k)));
}

fn load(base: Base, size: Size, more: u32) -> Vec<Op> {
    let mut ops = Vec::new();
    match base {
        Base::At(spot) => at(spot.on(more), size, &mut ops),
        Base::Behind(spot) => {
            behind(spot, &mut ops);
            ops.push(Op::A(Source::Beyond(size, spot.k.wrapping_add(more))));
        }
    }
    ops
}
/// The number that PPP has for a protocol.
fn in_ppp(proto: u32) -> u32 {
    match proto {
        IP => 0x21,
        IP6 => 0x57,
        0x6003 => 0x27,
        ATALK => 0x29,
        0x600 => 0x25,
        SAP_ISO => 0x23,
        SAP_STP => 0x31,
        SAP_IPX => 0x2b,
        0x8847 => 0x281,
        other => other,
    }
}
/// Find where the protocol of PPP starts and ends: the two ends may have settled to leave out the
/// address and the control field, and the first byte of the protocol (RFC 1661, 6.5 and 6.6).
fn serial_start(inside: bool) -> Tree {
    let put = |k, place| Tree::Do(vec![Op::A(Source::Number(k)), Op::Keep(place)]);
    let after = |more| {
        Tree::Do(vec![
            Op::A(Source::Place(NUMBER)),
            Op::Sum(ADD, With::Number(more)),
            Op::Keep(INSIDE),
        ])
    };
    let number = Spot {
        place: Some(NUMBER),
        k: 0,
    };
    let long = test(Spot::at(0), Size::Half, 0, Is::Equal, 0xff03);
    let single = test(number, Size::Byte, 0, Is::Shares, 1);
    let mut start = vec![
        put(0, NUMBER),
        long.and(put(2, NUMBER)).or(Tree::Always(true)),
    ];
    if inside {
        start.push(after(2));
        start.push(single.and(after(1)).or(Tree::Always(true)));
    }
    Tree::All(start)
}

fn test_from(base: Base, size: Size, more: u32, is: Is, k: u32) -> Tree {
    Tree::Test(load(base, size, more), is, With::Number(k))
}
fn test(spot: Spot, size: Size, more: u32, is: Is, k: u32) -> Tree {
    test_from(Base::At(spot), size, more, is, k)
}
/// The bits of the mask are these.
fn masked_from(base: Base, size: Size, more: u32, mask: u32, k: u32) -> Tree {
    match (mask, k) {
        (0, _) => Tree::Always(true),
        (u32::MAX, _) => test_from(base, size, more, Is::Equal, k),
        (_, 0) => test_from(base, size, more, Is::Shares, mask).not(),
        _ => {
            let mut ops = load(base, size, more);
            ops.push(Op::Sum(AND, With::Number(mask)));
            Tree::Test(ops, Is::Equal, With::Number(k))
        }
    }
}
fn masked(spot: Spot, size: Size, more: u32, mask: u32, k: u32) -> Tree {
    masked_from(Base::At(spot), size, more, mask, k)
}

fn uses(tree: &Tree, place: u8) -> bool {
    match tree {
        Tree::Always(_) => false,
        Tree::Not(t) => uses(t, place),
        Tree::All(list) | Tree::Any(list) => list.iter().any(|t| uses(t, place)),
        Tree::Test(ops, ..) | Tree::Do(ops) | Tree::Loop(ops, _) => ops.iter().any(|op| match op {
            Op::A(Source::Place(n)) | Op::X(Source::Place(n)) => *n == place,
            _ => false,
        }),
    }
}

const SUBTYPES: &[(u32, &str, u32)] = &[
    (0, "assoc-req", 0x00),
    (0, "assocreq", 0x00),
    (0, "assoc-resp", 0x10),
    (0, "assocresp", 0x10),
    (0, "reassoc-req", 0x20),
    (0, "reassocreq", 0x20),
    (0, "reassoc-resp", 0x30),
    (0, "reassocresp", 0x30),
    (0, "probe-req", 0x40),
    (0, "probereq", 0x40),
    (0, "probe-resp", 0x50),
    (0, "proberesp", 0x50),
    (0, "beacon", 0x80),
    (0, "atim", 0x90),
    (0, "disassoc", 0xa0),
    (0, "disassociation", 0xa0),
    (0, "auth", 0xb0),
    (0, "authentication", 0xb0),
    (0, "deauth", 0xc0),
    (0, "deauthentication", 0xc0),
    (4, "ps-poll", 0xa0),
    (4, "rts", 0xb0),
    (4, "cts", 0xc0),
    (4, "ack", 0xd0),
    (4, "cf-end", 0xe0),
    (4, "cf-end-ack", 0xf0),
    (8, "data", 0x00),
    (8, "data-cf-ack", 0x10),
    (8, "data-cf-poll", 0x20),
    (8, "data-cf-ack-poll", 0x30),
    (8, "null", 0x40),
    (8, "cf-ack", 0x50),
    (8, "cf-poll", 0x60),
    (8, "cf-ack-poll", 0x70),
    (8, "qos-data", 0x80),
    (8, "qos-data-cf-ack", 0x90),
    (8, "qos-data-cf-poll", 0xa0),
    (8, "qos-data-cf-ack-poll", 0xb0),
    (8, "qos", 0xc0),
    (8, "qos-cf-poll", 0xe0),
    (8, "qos-cf-ack-poll", 0xf0),
];

fn ether_type(name: &str) -> Option<u32> {
    Some(match name {
        "ip" => IP,
        "ip6" => IP6,
        "arp" => ARP,
        "rarp" => RARP,
        "atalk" => ATALK,
        "aarp" => AARP,
        "decnet" => 0x6003,
        "lat" => 0x6004,
        "sca" => 0x6007,
        "moprc" => 0x6002,
        "mopdl" => 0x6001,
        "loopback" => 0x9000,
        "iso" => SAP_ISO,
        "stp" => SAP_STP,
        "ipx" => SAP_IPX,
        "netbeui" => SAP_NETBEUI,
        _ => return None,
    })
}

fn prefix(bits: u32) -> u32 {
    u32::MAX.checked_shl(32 - bits.min(32)).unwrap_or(0)
}
/// An address with one to four of its numbers, and how many bits those are.
fn part(text: &str) -> Made<(u32, u32)> {
    let mut address = 0;
    let mut bits = 0;
    for part in text.split('.') {
        let byte: u8 = part
            .parse()
            .map_err(|_| format!("invalid IPv4 address '{text}'"))?;
        address |= u32::from(byte) << (24 - bits);
        bits += 8;
    }
    Ok((address, bits))
}
/// A net may be given without the zeros at its end: `net 10` is 10.0.0.0/8.
fn grow(mut net: u32, mut mask: u32) -> (u32, u32) {
    while net != 0 && net & 0xff00_0000 == 0 {
        net <<= 8;
        mask <<= 8;
    }
    (net, mask)
}

fn quoted(dir: Dir) -> String {
    match dir {
        Dir::Address(n) => format!("'addr{n}' and 'address{n}' are"),
        Dir::Receiver => "'ra' is".into(),
        _ => "'ta' is".into(),
    }
}
fn not_for(dir: Dir, what: &str) -> String {
    match dir {
        Dir::Address(_) => format!("{} not valid qualifiers for {what}", quoted(dir)),
        _ => format!("{} not a valid qualifier for {what}", quoted(dir)),
    }
}

fn ports_only(q: Qualifier) -> Made<()> {
    if !matches!(q.proto, "" | "tcp" | "udp" | "sctp") {
        return Err("illegal qualifier of 'port'".into());
    }
    match q.dir {
        Dir::Address(_) | Dir::Receiver | Dir::Sender => Err(not_for(q.dir, "ports")),
        _ => Ok(()),
    }
}
/// A service of one protocol is not one of another.
fn agrees(q: Qualifier, name: &str, proto: Option<u32>) -> Made<()> {
    let is = match proto {
        Some(6) => "tcp",
        Some(17) => "udp",
        _ => return Ok(()),
    };
    if q.proto.is_empty() || q.proto == is {
        return Ok(());
    }
    let what = if q.kind == Kind::Port {
        "port"
    } else {
        "port in range"
    };
    Err(format!("{what} '{name}' is {is}"))
}
/// The port of a service, and its protocol unless it is there for both.
fn service(name: &str) -> Option<(u32, Option<u32>)> {
    let of = |proto: &[u8]| bu_inet::service(name.as_bytes(), proto).ok().map(u32::from);
    match (of(b"tcp"), of(b"udp")) {
        (Some(tcp), Some(udp)) if tcp == udp => Some((tcp, None)),
        (Some(tcp), _) => Some((tcp, Some(6))),
        (None, Some(udp)) => Some((udp, Some(17))),
        (None, None) => None,
    }
}
/// `LOW-HIGH`. A name may have a dash in it too.
fn range(text: &str) -> Made<(u32, u32, Option<u32>)> {
    let port = |text: &str| match text.parse::<u32>() {
        Ok(k) if k > 65535 => Err(format!("illegal port number {k} > 65535")),
        Ok(k) => Ok((k, None)),
        Err(_) => service(text).ok_or_else(|| format!("'{text}' is not a valid port")),
    };
    let cuts: Vec<usize> = text.match_indices('-').map(|(at, _)| at).collect();
    let mut problem = None;
    for at in cuts {
        match (port(&text[..at]), port(&text[at + 1..])) {
            (Ok(low), Ok(high)) => {
                return Ok((low.0, high.0, if low.1 == high.1 { low.1 } else { None }))
            }
            (Err(e), _) | (_, Err(e)) => problem = problem.or(Some(e)),
        }
    }
    match problem {
        Some(problem) => Err(problem),
        None => service(text)
            .map(|(k, proto)| (k, k, proto))
            .ok_or_else(|| format!("unknown port in range '{text}'")),
    }
}

/// The lines of a file of names, without comments, in words.
fn table(path: &str) -> Vec<Vec<String>> {
    let text = std::fs::read(path).unwrap_or_default();
    text.split(|b| *b == b'\n')
        .map(|line| {
            bu_inet::fields(line)
                .map(|word| String::from_utf8_lossy(word).into_owned())
                .collect()
        })
        .collect()
}
fn protocol(name: &str) -> Option<u32> {
    table("/etc/protocols")
        .iter()
        .filter(|words| words.len() > 1)
        .find(|words| words[0] == name || words[2..].iter().any(|other| other == name))
        .and_then(|words| words[1].parse().ok())
        .or(match name {
            // These have to work where there is no such file.
            "icmp" => Some(1),
            "igmp" => Some(2),
            "tcp" => Some(6),
            "udp" => Some(17),
            "esp" => Some(50),
            "ah" => Some(51),
            "ipv6-icmp" => Some(58),
            "pim" => Some(103),
            "vrrp" => Some(112),
            "sctp" => Some(132),
            _ => None,
        })
}
/// A net by its name in `/etc/networks`.
fn network(name: &str) -> Option<u32> {
    table("/etc/networks")
        .iter()
        .filter(|words| words.len() > 1)
        .find(|words| words[0] == name || words[2..].iter().any(|other| other == name))
        .and_then(|words| words[1].parse::<Ipv4Addr>().ok())
        .map(u32::from)
}
/// A machine by its name in `/etc/ethers`.
fn ether_host(name: &str) -> Option<[u8; 6]> {
    let table = table("/etc/ethers");
    let words = table
        .iter()
        .find(|words| words.len() > 1 && words[1] == name)?;
    let bytes: Option<Vec<u8>> = words[0]
        .split(':')
        .map(|part| u8::from_str_radix(part, 16).ok())
        .collect();
    bytes?.try_into().ok()
}
