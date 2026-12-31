//! The arguments of a link that carries packets inside other packets:
//! ip-link(8), the words after `type gre`, `ipip`, `sit`, and their kin. The
//! numbers of the attributes are in `tunnel`, which shows them.
use crate::args::*;
use crate::kinds::{port_number, unknown_word, wide, Data, Once};
use crate::link::Link;
use crate::names::Set;
use crate::out::{Fields, Row};
use crate::tunnel::{
    flag_bits, numbers, Numbers, INNER_CLASS, INNER_LABEL, INNER_MARK, LOCAL_REMOTE, NO_LIMIT,
    TAKE_DSCP,
};
use crate::Ip;
use bu_netcfg::kernel::Attrs;
use bu_netcfg::Result;

/// The header flags of GRE (RFC 2890), in host order.
const CHECKSUM: u16 = 0x8000;
const KEY: u16 = 0x2000;
const SEQUENCE: u16 = 0x1000;
/// SIT_ISATAP: only addresses of ISATAP (RFC 5214) go through.
const ISATAP: u32 = 1;
/// The flags of FOU and GUE: TUNNEL_ENCAP_FLAG_*.
const AROUND_FLAGS: [(u16, &str); 3] = [
    (1, "encap-csum"),
    (2, "encap-udp6-csum"),
    (4, "encap-remcsum"),
];
/// IP protocol numbers.
const IPV4: u8 = 4;
const IPV6: u8 = 41;
const MPLS_IN_IP: u8 = 137;

/// The settings of one tunnel: those of the link that is there, or the usual
/// ones for a new link, and then what the words say.
#[derive(Default)]
struct Wrap {
    external: bool,
    keys: [u32; 2],
    /// What is in the header of the packets that come in, and go out.
    header: [u16; 2],
    ends: [Vec<u8>; 2],
    link: u32,
    ttl: u8,
    tos: u8,
    discover: bool,
    ignore_df: Option<bool>,
    limit: u8,
    /// The traffic class and the flow label, as in an IPv6 header.
    flow: u32,
    flags: u32,
    mark: u32,
    protocol: u8,
    /// ERSPAN's version, index, direction, and hardware number.
    mirror: (u8, u32, u8, u16),
    /// The type, the flags, and the two ports of FOU or GUE.
    around: [u16; 4],
    /// The networks of 6rd: the site's prefix, and the relays'.
    rapid: Option<[(Vec<u8>, u16); 2]>,
    /// Whether the words are those of ip-tunnel(8), which has another `tos`.
    older: bool,
}

/// What a kind of tunnel has.
#[derive(Clone, Copy)]
struct Kind<'a> {
    name: &'a [u8],
    six: bool,
    gre: bool,
    /// Whether it has ERSPAN's settings.
    mirrors: bool,
    n: Numbers,
}
impl<'a> Kind<'a> {
    fn of(name: &'a [u8]) -> Option<Self> {
        let n = numbers(name)?;
        let gre = n.limit == 11;
        let mirrors = name == b"erspan" || gre && n.six;
        Some(Self {
            name,
            six: n.six,
            gre,
            mirrors,
            n,
        })
    }
    /// Whether it is vti, which has two ends, two keys, and nothing else.
    fn plain(&self) -> bool {
        self.n.ttl == 0
    }
    fn family(&self) -> u8 {
        if self.six {
            INET6
        } else {
            INET
        }
    }
}

/// Whether a link of this kind is made here.
pub fn known(kind: &[u8]) -> bool {
    numbers(kind).is_some()
}

/// Whether the settings of one kind are read like those of another.
pub fn alike(one: &[u8], other: &[u8]) -> bool {
    match (Kind::of(one), Kind::of(other)) {
        (Some(a), Some(b)) => one == other || a.gre && b.gre && a.six == b.six,
        _ => false,
    }
}
/// What the word after `mode` stands for in ip-tunnel(8).
#[derive(Clone, Copy)]
pub struct Mode<'a> {
    pub kind: &'a [u8],
    /// The protocol inside, where the kind takes more than one.
    pub protocol: Option<u8>,
    pub isatap: bool,
}
impl<'a> Mode<'a> {
    pub const fn of(kind: &'a [u8], protocol: Option<u8>) -> Self {
        Self {
            kind,
            protocol,
            isatap: false,
        }
    }
}
/// The settings of ip-tunnel(8).
pub fn tunnel(ip: &mut Ip, mode: &Mode, words: &[&[u8]], there: Option<&Attrs>) -> Result<Data> {
    let kind = Kind::of(mode.kind).ok_or_else(bu_netcfg::invalid)?;
    let mut wrap = match there {
        Some(a) => Wrap::there(&kind, a),
        None => Wrap::usual(&kind),
    };
    wrap.older = true;
    let mut words = Words(words);
    while let Some(key) = words.next() {
        if !wrap.take(ip, &kind, key, &mut words)? {
            let text: [&[u8]; 5] = [
                b"ip: a tunnel of mode ",
                mode.kind,
                b" has no \"",
                key,
                b"\"",
            ];
            return Err(say(&text, 1));
        }
    }
    if let Some(n) = mode.protocol {
        wrap.protocol = n
    }
    if mode.isatap {
        wrap.flags |= ISATAP
    }
    if !kind.six && !kind.plain() && wrap.ttl != 0 && !wrap.discover {
        return Err(say(&[b"ttl != 0 and nopmtudisc are incompatible"], 1));
    }
    wrap.settle(&kind)?;
    Ok(wrap.data(&kind))
}

/// Read the arguments of a tunnel. `there` holds the settings of the link that
/// they change.
pub fn read(ip: &mut Ip, name: &[u8], words: &mut Words, there: Option<&Attrs>) -> Result<Data> {
    let Some(kind) = Kind::of(name).filter(|_| words.peek().is_some()) else {
        return Ok(vec![]);
    };
    let mut wrap = match there {
        Some(a) => Wrap::there(&kind, a),
        None => Wrap::usual(&kind),
    };
    while let Some(key) = words.next() {
        if !wrap.take(ip, &kind, key, words)? {
            return Err(unknown_word(name, "option", key));
        }
    }
    wrap.settle(&kind)?;
    Ok(wrap.data(&kind))
}

/// Whether `key` starts with `no`, and what it says without that.
fn switch(key: &[u8]) -> (&[u8], bool) {
    match key.strip_prefix(b"no") {
        Some(name) => (name, false),
        None => (key, true),
    }
}
/// A key of GRE: a number, or four octets like an IPv4 address.
fn key_number(option: &[u8], word: &[u8]) -> Result<u32> {
    if word.contains(&b'.') {
        let bytes = Prefix::parse(word, INET)?.bytes;
        return bytes
            .try_into()
            .map(u32::from_be_bytes)
            .map_err(|_| bu_netcfg::invalid());
    }
    let text: [&[u8]; 5] = [
        b"invalid value for \"",
        option,
        b"\": \"",
        word,
        b"\"; it should be an unsigned integer",
    ];
    number(word).ok_or_else(|| say(&text, 255))
}
fn port(word: &[u8], which: &str) -> Result<u16> {
    let n = number(word).and_then(|n| u16::try_from(n).ok());
    n.ok_or_else(|| wrong(word, &format!("Invalid {which} port.")))
}
/// A number of one byte.
fn small(word: &[u8], why: &str) -> Result<u8> {
    let n = number(word).and_then(|n| u8::try_from(n).ok());
    n.ok_or_else(|| wrong(word, why))
}

impl Wrap {
    fn usual(kind: &Kind) -> Self {
        Self {
            discover: true,
            limit: 4,
            ttl: if kind.six { 64 } else { 0 },
            protocol: match kind.name {
                b"ipip" => IPV4,
                _ => IPV6,
            },
            mirror: (1, 0, 0, 0),
            // GRE's checksum over IPv6 is that of UDP, unless it is turned off.
            around: [0, if kind.six { 2 } else { 0 }, 0, 0],
            ..Self::default()
        }
    }
    /// The settings of a link that is there.
    fn there(kind: &Kind, a: &Attrs) -> Self {
        let n = &kind.n;
        let two = |attr| {
            a.get(attr)
                .and_then(|b| b.try_into().ok())
                .map_or(0, u16::from_be_bytes)
        };
        let four = |attr| {
            a.get(attr)
                .and_then(|b| b.try_into().ok())
                .map_or(0, u32::from_be_bytes)
        };
        let network = |prefix, length| {
            (
                a.get(prefix).unwrap_or_default().to_vec(),
                a.u16(length).unwrap_or(0),
            )
        };
        let [around, flags, source, target] = n.encap;
        Self {
            external: n.external != 0 && a.get(n.external).is_some(),
            keys: n.keys.map(four),
            header: if kind.gre { [two(2), two(3)] } else { [0; 2] },
            ends: [n.local, n.remote].map(|attr| {
                let end = a.get(attr).filter(|b| b.iter().any(|&b| b != 0));
                end.unwrap_or_default().to_vec()
            }),
            link: a.u32(n.link).unwrap_or(0),
            ttl: a.u8(n.ttl).unwrap_or(0),
            tos: a.u8(if kind.gre { 9 } else { 5 }).unwrap_or(0),
            discover: a.u8(10).unwrap_or(0) != 0,
            ignore_df: a.u8(19).filter(|&on| kind.gre && on != 0).map(|_| true),
            limit: a.u8(n.limit).unwrap_or(0),
            flow: four(n.flow),
            flags: if kind.gre && !kind.six {
                0
            } else {
                flag_bits(a, n.flags)
            },
            mark: a.u32(n.mark).unwrap_or(0),
            protocol: a.u8(9).unwrap_or(0),
            mirror: (
                a.u8(22).unwrap_or(1),
                a.u32(21).unwrap_or(0),
                a.u8(23).unwrap_or(0),
                a.u16(24).unwrap_or(0),
            ),
            around: [
                a.u16(around).unwrap_or(0),
                a.u16(flags).unwrap_or(0),
                port_number(a.get(source).unwrap_or_default()) as u16,
                port_number(a.get(target).unwrap_or_default()) as u16,
            ],
            rapid: (kind.name == b"sit" && a.get(11).is_some())
                .then(|| [network(11, 13), network(12, 14)]),
            older: false,
        }
    }

    /// Read one word, and what follows it. Whether a tunnel of this kind has
    /// such a word.
    fn take(&mut self, ip: &mut Ip, kind: &Kind, key: &[u8], words: &mut Words) -> Result<bool> {
        match key {
            b"local" | b"remote" => {
                let word = words.value()?;
                let end = match word {
                    b"any" | b"all" | b"default" => vec![],
                    _ => match Prefix::address(word, kind.family()) {
                        Err(_) if self.older && Prefix::address(word, 0).is_err() => {
                            let text: [&[u8]; 3] = [
                                b"Error: an IP address is expected rather than \"",
                                word,
                                b"\"",
                            ];
                            return Err(say(&text, 1));
                        }
                        read => read?.bytes,
                    },
                };
                let end = Some(end).filter(|b| b.iter().any(|&b| b != 0));
                self.ends[usize::from(key == b"remote")] = end.unwrap_or_default()
            }
            b"dev" => {
                let word = words.value()?;
                let status = if self.older { 1 } else { 255 };
                let missing = || say(&[b"Cannot find device \"", word, b"\""], status);
                self.link = Link::parse(&ip.find(word)?.ok_or_else(missing)?)?.index
            }
            b"fwmark" => {
                let word = words.value()?;
                self.flags &= !INNER_MARK;
                if kind.six && !kind.plain() && word == b"inherit" {
                    self.flags |= INNER_MARK;
                    self.mark = 0
                } else {
                    self.mark = number(word).ok_or_else(|| wrong(word, "invalid fwmark\n"))?
                }
            }
            b"key" | b"ikey" | b"okey" if kind.gre || kind.plain() => {
                let value = key_number(key, words.value()?)?;
                self.each(key, |wrap, way| {
                    wrap.keys[way] = value;
                    wrap.header[way] |= KEY
                })
            }
            _ if kind.plain() => return Ok(false),
            b"external" => self.external = true,
            _ => {
                let found = kind.gre && self.header_word(key)
                    || self.around_word(key, words)?
                    || if kind.six {
                        self.six_word(ip, key, words)?
                    } else {
                        self.four_word(ip, kind, key, words)?
                    }
                    || !kind.gre && self.mode_word(kind, key, words)?
                    || kind.mirrors && self.mirror_word(key, words)?;
                return Ok(found);
            }
        }
        Ok(true)
    }
    /// Do something for the packets that come in, go out, or both, as the
    /// letter before a word says.
    fn each(&mut self, key: &[u8], mut act: impl FnMut(&mut Self, usize)) {
        let only = match key.first() {
            Some(b'i') => Some(0),
            Some(b'o') => Some(1),
            _ => None,
        };
        for way in 0..2 {
            if only.is_none_or(|only| only == way) {
                act(self, way)
            }
        }
    }
    /// What GRE's own header has.
    fn header_word(&mut self, key: &[u8]) -> bool {
        let (name, on) = switch(key);
        let bit = match name {
            b"seq" | b"iseq" | b"oseq" => SEQUENCE,
            b"csum" | b"icsum" | b"ocsum" => CHECKSUM,
            b"key" | b"ikey" | b"okey" if !on => KEY,
            _ => return false,
        };
        self.each(name, |wrap, way| {
            wrap.header[way] = if on {
                wrap.header[way] | bit
            } else {
                wrap.header[way] & !bit
            };
            if bit == KEY {
                wrap.keys[way] = 0
            }
        });
        true
    }
    /// The words of FOU and GUE.
    fn around_word(&mut self, key: &[u8], words: &mut Words) -> Result<bool> {
        match key {
            b"noencap" => self.around[0] = 0,
            b"encap" => {
                let word = words.value()?;
                self.around[0] = match word {
                    b"fou" => 1,
                    b"gue" => 2,
                    b"none" => 0,
                    _ => return Err(wrong(word, "Invalid encap type.")),
                }
            }
            b"encap-sport" => {
                self.around[2] = match words.value()? {
                    b"auto" => 0,
                    word => port(word, "source")?,
                }
            }
            b"encap-dport" => self.around[3] = port(words.value()?, "destination")?,
            _ => {
                // ip-link(8) has a shorter name for the checksum over IPv6.
                let (name, on) = match switch(key) {
                    (b"encap-csum6", on) => (&b"encap-udp6-csum"[..], on),
                    other => other,
                };
                let Some((bit, _)) = AROUND_FLAGS.iter().find(|f| f.1.as_bytes() == name) else {
                    return Ok(false);
                };
                self.around[1] = if on {
                    self.around[1] | bit
                } else {
                    self.around[1] & !bit
                }
            }
        }
        Ok(true)
    }
    fn four_word(
        &mut self,
        ip: &mut Ip,
        kind: &Kind,
        key: &[u8],
        words: &mut Words,
    ) -> Result<bool> {
        match key {
            b"ttl" | b"hoplimit" | b"hlim" => {
                self.ttl = match words.value()? {
                    b"inherit" => 0,
                    word => small(word, "invalid TTL\n")?,
                }
            }
            b"tos" | b"tclass" | b"dsfield" => {
                self.tos = match words.value()? {
                    b"inherit" => 1,
                    // The rest is for packets that have no such field.
                    word if self.older && word.starts_with(b"inherit/") => {
                        1 | ip.byte(Set::Field, &word[8..], "bad TOS value")?
                    }
                    word => ip.byte(Set::Field, word, "bad TOS value")?,
                }
            }
            b"pmtudisc" | b"nopmtudisc" => self.discover = key == b"pmtudisc",
            b"ignore-df" | b"noignore-df" if kind.gre => self.ignore_df = Some(key == b"ignore-df"),
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn six_word(&mut self, _ip: &mut Ip, key: &[u8], words: &mut Words) -> Result<bool> {
        /// The bits of an IPv6 header's first word after its version.
        const LABEL: u32 = 0xfffff;
        const CLASS: u32 = 0xff00000;
        match key {
            b"ttl" | b"hoplimit" | b"hlim" => self.ttl = small(words.value()?, "invalid HLIM\n")?,
            b"encaplimit" => {
                self.flags &= !NO_LIMIT;
                match words.value()? {
                    b"none" => self.flags |= NO_LIMIT,
                    word => self.limit = small(word, "invalid ELIM")?,
                }
            }
            b"tos" | b"tclass" | b"dsfield" => {
                self.flow &= !CLASS;
                self.flags &= !INNER_CLASS;
                match words.value()? {
                    b"inherit" => self.flags |= INNER_CLASS,
                    word => self.flow |= u32::from(small(word, "invalid TClass")?) << 20,
                }
            }
            b"flowlabel" => {
                self.flow &= !LABEL;
                self.flags &= !INNER_LABEL;
                match words.value()? {
                    b"inherit" => self.flags |= INNER_LABEL,
                    word => {
                        let n = number(word).filter(|&n| n <= LABEL);
                        self.flow |= n.ok_or_else(|| wrong(word, "invalid Flowlabel"))?
                    }
                }
            }
            b"dscp" => match words.value()? {
                b"inherit" => self.flags |= TAKE_DSCP,
                word => return Err(wrong(word, "not inherit")),
            },
            b"allow-localremote" => self.flags |= LOCAL_REMOTE,
            b"noallow-localremote" => self.flags &= !LOCAL_REMOTE,
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// The words of the tunnels whose packets have no header but IP's.
    fn mode_word(&mut self, kind: &Kind, key: &[u8], words: &mut Words) -> Result<bool> {
        let sit = kind.name == b"sit";
        match key {
            b"mode" => {
                let word = words.value()?;
                self.protocol = match (word, kind.name) {
                    (b"any" | b"any/ipv4", b"ipip" | b"sit")
                    | (b"any" | b"any/ipv6", b"ip6tnl") => 0,
                    (b"ipip" | b"ip4ip4" | b"ipv4/ipv4", b"ipip" | b"sit") => IPV4,
                    (b"mplsip" | b"mpls/ipv4", b"ipip" | b"sit") => MPLS_IN_IP,
                    (b"ip6ip" | b"ipv6/ipv4", b"sit") => IPV6,
                    (b"ipip6" | b"ip4ip6" | b"ip/ipv6" | b"ipv4/ipv6", b"ip6tnl") => IPV4,
                    (b"ip6ip6" | b"ipv6/ipv6", b"ip6tnl") => IPV6,
                    _ => return Err(wrong(word, "Cannot guess tunnel mode.")),
                }
            }
            b"isatap" if sit => self.flags |= ISATAP,
            b"6rd-prefix" if sit => {
                let word = words.value()?;
                let p = Prefix::parse(word, INET6)?;
                self.networks()[0] = (p.bytes, p.len.into())
            }
            b"6rd-relay_prefix" if sit => {
                let p = Prefix::parse(words.value()?, INET)?;
                self.networks()[1] = (p.bytes, p.len.into())
            }
            b"6rd-reset" if sit => self.rapid = Some(Self::six_to_four()),
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// The networks of 6to4 (RFC 3056), which a new link has.
    fn six_to_four() -> [(Vec<u8>, u16); 2] {
        let mut prefix = vec![0x20, 0x02];
        prefix.resize(16, 0);
        [(prefix, 16), (vec![0; 4], 0)]
    }
    fn networks(&mut self) -> &mut [(Vec<u8>, u16); 2] {
        self.rapid.get_or_insert_with(Self::six_to_four)
    }
    /// The words of ERSPAN.
    fn mirror_word(&mut self, key: &[u8], words: &mut Words) -> Result<bool> {
        match key {
            b"erspan_ver" => {
                let word = words.value()?;
                let n = number(word).filter(|&n| n <= 2);
                self.mirror.0 =
                    n.ok_or_else(|| wrong(word, "erspan version must be 0/1/2\n"))? as u8
            }
            b"erspan" => {
                let word = words.value()?;
                let n = number(word).filter(|n| (1..1 << 20).contains(n));
                let why = "erspan index must be > 0 and <= 20-bit\n";
                self.mirror.1 = n.ok_or_else(|| wrong(word, why))?
            }
            b"erspan_dir" => {
                let word = words.value()?;
                self.mirror.2 = match whole(word, &["ingress", "egress"]) {
                    b"ingress" => 0,
                    b"egress" => 1,
                    _ => return Err(wrong(word, "Invalid erspan direction.")),
                }
            }
            b"erspan_hwid" => {
                let word = words.value()?;
                let n = number(word).and_then(|n| u16::try_from(n).ok());
                self.mirror.3 = n.ok_or_else(|| wrong(word, "invalid erspan hwid\n"))?
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// What a tunnel to a group needs: an address to send from, and a key,
    /// which is the group when none is given.
    fn settle(&mut self, kind: &Kind) -> Result<()> {
        let group = address(&self.ends[1]).filter(|a| a.is_ipv4() && a.is_multicast());
        if group.is_none() || self.external {
            return Ok(());
        }
        if kind.gre {
            let key = self.ends[1][..].try_into().map_or(0, u32::from_be_bytes);
            for way in 0..2 {
                if self.header[way] & KEY == 0 {
                    self.keys[way] = key;
                    self.header[way] |= KEY
                }
            }
        }
        if self.ends[0].is_empty() {
            return Err(say(&[b"A broadcast tunnel requires a source address."], 1));
        }
        Ok(())
    }

    /// The attributes. Those of GRE are in the order of the reference.
    fn data(&self, kind: &Kind) -> Data {
        let n = &kind.n;
        let mut data: Data = vec![];
        if self.external {
            data.push((n.external, vec![]));
            // A link of ipip, sit, or ip6tnl takes one protocol or all.
            if !kind.gre {
                data.push((9, vec![self.protocol]))
            }
            return data;
        }
        if kind.gre || kind.plain() {
            for (attr, key) in n.keys.into_iter().zip(self.keys) {
                data.push((attr, key.to_be_bytes().into()))
            }
        }
        if kind.gre {
            for (attr, header) in [2, 3].into_iter().zip(self.header) {
                data.push((attr, header.to_be_bytes().into()))
            }
        }
        for (attr, end) in [n.local, n.remote].into_iter().zip(&self.ends) {
            if !end.is_empty() {
                data.push((attr, end.clone()))
            }
        }
        let link = (self.link != 0).then(|| (n.link, self.link.to_ne_bytes().to_vec()));
        if kind.plain() {
            data.extend(link);
            data.push((n.mark, self.mark.to_ne_bytes().into()));
            return data;
        }
        if kind.six {
            data.extend(link);
            data.push((n.ttl, vec![self.ttl]));
            data.push((n.limit, vec![self.limit]));
            data.push((n.flow, self.flow.to_be_bytes().into()));
            data.push((n.flags, self.flags.to_ne_bytes().into()))
        } else {
            data.push((10, vec![self.discover.into()]));
            if let Some(on) = self.ignore_df {
                data.push((19, vec![on.into()]))
            }
            data.push((if kind.gre { 9 } else { 5 }, vec![self.tos]));
            data.extend(link);
            data.push((n.ttl, vec![self.ttl]))
        }
        data.push((n.mark, self.mark.to_ne_bytes().into()));
        if !kind.gre {
            data.push((9, vec![self.protocol]));
            if kind.name == b"sit" {
                data.push((n.flags, (self.flags as u16).to_ne_bytes().into()))
            }
            for ((prefix, length), network) in [(11, 13), (12, 14)]
                .into_iter()
                .zip(self.rapid.iter().flatten())
            {
                data.push((prefix, network.0.clone()));
                data.push((length, network.1.to_ne_bytes().into()))
            }
        }
        if kind.mirrors {
            let (version, index, direction, id) = self.mirror;
            data.push((22, vec![version]));
            match version {
                1 if index != 0 => data.push((21, index.to_ne_bytes().into())),
                2 => {
                    data.push((23, vec![direction]));
                    data.push((24, id.to_ne_bytes().into()))
                }
                _ => {}
            }
        }
        let [around, flags, source, target] = self.around;
        let ports = [source, target].map(u16::to_be_bytes);
        let values = [
            around.to_ne_bytes(),
            flags.to_ne_bytes(),
            ports[0],
            ports[1],
        ];
        data.extend(n.encap.into_iter().zip(values.map(Vec::from)));
        data
    }
}

/// How to give the arguments of a tunnel.
pub fn help(kind: &[u8]) -> Option<String> {
    let kind = Kind::of(kind)?;
    let mut text =
        String::from("\n  remote {ADDRESS | any}\n  local {ADDRESS | any}\n  dev IFACE\n");
    let mut add = |line: &str| {
        text.push_str("  ");
        text.push_str(line);
        text.push('\n')
    };
    if kind.gre || kind.plain() {
        add("{key | ikey | okey} {NUMBER | A.B.C.D}")
    }
    if kind.gre {
        add("nokey, noikey, nookey");
        add("[no]seq, [no]iseq, [no]oseq, [no]csum, [no]icsum, [no]ocsum")
    }
    if kind.plain() {
        add("fwmark NUMBER");
        return Some(text);
    }
    if kind.six {
        add("fwmark {NUMBER | inherit}");
        add("hoplimit NUMBER");
        add("encaplimit {NUMBER | none}");
        add("tclass {NUMBER | inherit}");
        add("flowlabel {NUMBER | inherit}");
        add("dscp inherit");
        add("[no]allow-localremote")
    } else {
        add("fwmark NUMBER");
        add("ttl {NUMBER | inherit}");
        add("tos {TOS | inherit}");
        add("[no]pmtudisc")
    }
    match kind.name {
        b"ipip" => add("mode {ipip | mplsip | any}"),
        b"ip6tnl" => add("mode {ip6ip6 | ipip6 | any}"),
        b"sit" => {
            add("mode {ip6ip | ipip | mplsip | any}");
            add("isatap");
            add("6rd-prefix PREFIX");
            add("6rd-relay_prefix PREFIX");
            add("6rd-reset")
        }
        _ if !kind.six => add("[no]ignore-df"),
        _ => {}
    }
    if kind.mirrors {
        add("erspan_ver {0 | 1 | 2}");
        add("erspan NUMBER");
        add("erspan_dir {ingress | egress}");
        add("erspan_hwid NUMBER")
    }
    add("external");
    add("noencap");
    add("encap {fou | gue | none}");
    add("encap-sport {PORT | auto}");
    add("encap-dport PORT");
    add("[no]encap-csum, [no]encap-csum6, [no]encap-remcsum");
    Some(text)
}

/// IFLA_GTP_*: the tables of a phone network's packets (3GPP TS 29.281).
pub fn gtp(words: &mut Words) -> Result<Data> {
    const TABLE: u16 = 3;
    const ROLE: u16 = 4;
    const SOCKETS: u16 = 5;
    const RESTARTS: u16 = 6;
    const MOST: u32 = 131071;
    let mut data: Data = vec![];
    let mut seen = Once::default();
    if words.peek().is_none() {
        return Ok(data);
    }
    while let Some(key) = words.next() {
        match key {
            b"role" => {
                let word = seen.value(words, "role")?;
                let n = ["ggsn", "sgsn"].iter().position(|r| r.as_bytes() == word);
                let n = n.ok_or_else(|| wrong(word, "invalid role, use sgsn or ggsn"))? as u32;
                // The kernel opens the sockets, for a link without a daemon.
                data.push((SOCKETS, vec![1]));
                data.push((ROLE, n.to_ne_bytes().into()))
            }
            b"hsize" => {
                let word = seen.value(words, "hsize")?;
                let n = number(word).ok_or_else(|| wrong(word, "invalid PDP hash size"))?;
                if n > MOST {
                    return Err(wrong(word, "PDP hash size too big"));
                }
                data.push((TABLE, n.to_ne_bytes().into()))
            }
            b"restart_count" => {
                let word = seen.value(words, "restart_count")?;
                data.push((RESTARTS, vec![small(word, "invalid restart_count")?]))
            }
            _ => return Err(unknown_word(b"gtp", "command", key)),
        }
    }
    if !seen.has("role") {
        return Err(say(&[b"gtp: role of the gtp device was not specified"], 1));
    }
    if !seen.has("hsize") {
        data.push((TABLE, 1024u32.to_ne_bytes().into()))
    }
    Ok(data)
}

/// The protocols of Ethernet frames that have a name, as IEEE and the
/// kernel's published if_ether.h number them.
const ETHERTYPES: [(u16, &str); 17] = [
    (0x0800, "ipv4"),
    (0x0800, "ip"),
    (0x86dd, "ipv6"),
    (0x8847, "mpls_uc"),
    (0x8848, "mpls_mc"),
    (0x0806, "arp"),
    (0x8035, "rarp"),
    (0x8100, "802.1Q"),
    (0x88a8, "802.1ad"),
    (0x0003, "all"),
    (0x0060, "loop"),
    (0x809b, "atalk"),
    (0x80f3, "aarp"),
    (0x8137, "ipx"),
    (0x8863, "ppp_disc"),
    (0x8864, "ppp_ses"),
    (0x88cc, "lldp"),
];
fn ethertype(word: &[u8]) -> Option<u16> {
    let found = ETHERTYPES
        .iter()
        .find(|e| e.1.as_bytes().eq_ignore_ascii_case(word));
    found
        .map(|e| e.0)
        .or_else(|| u16::try_from(number(word)?).ok())
}
fn ethertype_name(n: u16) -> String {
    let found = ETHERTYPES.iter().find(|e| e.0 == n);
    found.map_or(format!("[{n}]"), |e| e.1.to_owned())
}

/// IFLA_BAREUDP_*: packets of one protocol in UDP.
pub fn bareudp(words: &mut Words) -> Result<Data> {
    let mut seen = Once::default();
    let (mut target, mut protocol, mut least, mut many) = (None, None, None, false);
    if words.peek().is_none() {
        return Ok(vec![]);
    }
    while let Some(key) = words.next() {
        let short = |word: &[u8], why| {
            let n = wide(word).and_then(|n| u16::try_from(n).ok());
            n.ok_or_else(|| wrong(word, why))
        };
        match key {
            b"dstport" => target = Some(short(seen.value(words, "dstport")?, "dstport")?),
            b"srcportmin" => least = Some(short(seen.value(words, "srcportmin")?, "srcportmin")?),
            b"ethertype" => {
                let word = seen.value(words, "ethertype")?;
                protocol = Some(ethertype(word).ok_or_else(|| wrong(word, "ethertype"))?)
            }
            b"multiproto" | b"nomultiproto" => {
                seen.add("multiproto", "multiproto", key)?;
                many = key == b"multiproto"
            }
            _ => return Err(unknown_word(b"bareudp", "command", key)),
        }
    }
    let target = target.ok_or_else(|| required("dstport"))?;
    let protocol = protocol.ok_or_else(|| required("ethertype"))?;
    let mut data: Data = vec![
        (1, target.to_be_bytes().into()),
        (2, protocol.to_be_bytes().into()),
    ];
    data.extend(least.map(|n| (3, n.to_ne_bytes().to_vec())));
    data.extend(many.then_some((4, vec![])));
    Ok(data)
}

/// IFLA_AMT_*: groups through a network that has none (RFC 7450).
const AMT_MODES: [&str; 2] = ["gateway", "relay"];
pub fn amt(ip: &mut Ip, words: &mut Words) -> Result<Data> {
    let mut data: Data = vec![];
    while let Some(key) = words.next() {
        let mut number_of = |why: &str| -> Result<(u32, &[u8])> {
            let word = words.value()?;
            Ok((number(word).ok_or_else(|| wrong(word, why))?, word))
        };
        match key {
            b"mode" => {
                let word = words.value()?;
                let n = AMT_MODES.iter().position(|m| m.as_bytes() == word);
                let list = "either \"gateway\" or \"relay\"";
                let n = n.ok_or_else(|| must("mode", list, word))? as u32;
                data.push((1, n.to_ne_bytes().into()))
            }
            b"relay_port" | b"gateway_port" => {
                let (attr, why) = match key {
                    b"relay_port" => (2, "relay_port"),
                    _ => (3, "gateway_port"),
                };
                let (n, word) = number_of(why)?;
                let n = u16::try_from(n).map_err(|_| wrong(word, why))?;
                data.push((attr, n.to_be_bytes().into()))
            }
            b"max_tunnels" => data.push((8, number_of("max_tunnels")?.0.to_ne_bytes().into())),
            b"dev" => {
                let word = words.value()?;
                let missing = || say(&[b"Cannot find device \"", word, b"\""], 255);
                let link = Link::parse(&ip.find(word)?.ok_or_else(missing)?)?.index;
                data.push((4, link.to_ne_bytes().into()))
            }
            b"local" => data.push((5, Prefix::address(words.value()?, 0)?.bytes)),
            b"discovery" => data.push((7, Prefix::address(words.value()?, 0)?.bytes)),
            _ => return Err(unknown_word(b"amt", "command", key)),
        }
    }
    Ok(data)
}

/// What -details prints for the three kinds above.
pub fn shown(ip: &mut Ip, row: &mut Row, kind: &[u8], a: &Attrs) -> Result<Option<Fields>> {
    use crate::kinds::put;
    let mut json = vec![];
    let count = |row: &mut Row, json: &mut Fields, key: &'static str, n: Option<u32>| {
        if let Some(n) = n {
            put(row, json, key, &format!("{key} {n}"), n)
        }
    };
    match kind {
        b"gtp" => {
            if let Some(n) = a.u32(4) {
                let name = if n == 1 { "sgsn" } else { "ggsn" };
                put(row, &mut json, "role", &format!("role {name}"), name)
            }
            count(row, &mut json, "hsize", a.u32(3));
            count(row, &mut json, "restart_count", a.u8(6).map(u32::from))
        }
        b"bareudp" => {
            count(row, &mut json, "dstport", a.get(1).map(port_number));
            if let Some(n) = a.get(2).map(port_number) {
                let name = ethertype_name(n as u16);
                put(
                    row,
                    &mut json,
                    "ethertype",
                    &format!("ethertype {name}"),
                    name,
                )
            }
            count(row, &mut json, "srcportmin", a.u16(3).map(u32::from));
            let many = a.get(4).is_some();
            let no = if many { "" } else { "no" };
            put(
                row,
                &mut json,
                "multiproto",
                &format!("{no}multiproto"),
                many,
            )
        }
        b"amt" => {
            if let Some(n) = a.u32(1) {
                let name = AMT_MODES.get(n as usize).copied().unwrap_or("unknown");
                put(row, &mut json, "mode", name, name)
            }
            count(row, &mut json, "gateway_port", a.get(3).map(port_number));
            count(row, &mut json, "relay_port", a.get(2).map(port_number));
            for (attr, name) in [(5, "local"), (7, "discovery")] {
                if let Some(end) = a.get(attr).filter(|b| address(b).is_some()) {
                    let text = ip.address_text(end);
                    row.text([name.as_bytes(), b" ", &text, b" "].concat());
                    json.push((name, text.into()))
                }
            }
            if let Some(link) = a.u32(4).filter(|&link| link != 0) {
                let name = ip.link_name(link)?;
                row.text([b"dev ", &name[..], b" "].concat());
                json.push(("link", name.into()))
            }
            count(row, &mut json, "max_tunnels", a.u32(8))
        }
        _ => return Ok(None),
    }
    Ok(Some(json))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(kind: &str, words: &str, there: Option<&Data>) -> Result<Data> {
        let kind = Kind::of(kind.as_bytes()).unwrap();
        let list: Vec<&[u8]> = words.split(' ').map(str::as_bytes).collect();
        let mut words = Words(&list);
        let packed = there.map(|d| crate::kinds::pack(d.clone()));
        let mut wrap = match &packed {
            Some(b) => Wrap::there(&kind, &Attrs::parse(b)?),
            None => Wrap::usual(&kind),
        };
        let mut net = bu_netcfg::Net::open()?;
        let mut sink = vec![];
        let mut ip = Ip::new(&mut net, Default::default(), &mut sink, None);
        while let Some(key) = words.next() {
            if !wrap.take(&mut ip, &kind, key, &mut words)? {
                return Err(unknown_word(kind.name, "option", key));
            }
        }
        wrap.settle(&kind)?;
        Ok(wrap.data(&kind))
    }
    fn get(data: &Data, attr: u16) -> Option<&[u8]> {
        data.iter().find(|d| d.0 == attr).map(|d| &d.1[..])
    }

    #[test]
    fn each_mode_has_its_protocol() {
        for (kind, mode, protocol) in [
            ("ipip", "ipip", 4),
            ("ipip", "any", 0),
            ("ipip", "mplsip", 137),
            ("sit", "ip6ip", 41),
            ("sit", "ipip", 4),
            ("ip6tnl", "ipip6", 4),
            ("ip6tnl", "ip6ip6", 41),
            ("ip6tnl", "any", 0),
        ] {
            let got = data(kind, &format!("mode {mode}"), None).unwrap();
            assert_eq!(get(&got, 9), Some(&[protocol][..]), "{kind} {mode}");
        }
        assert!(data("ipip", "mode ip6ip", None).is_err());
        assert!(data("gre", "mode ipip", None).is_err());
    }

    #[test]
    fn a_change_keeps_what_it_does_not_name() {
        let made = "local 127.0.0.1 remote 127.0.0.2 ttl 9 tos 10 encap gue encap-sport 7 encap-dport 5555 \
                    6rd-prefix 2001:db8::/32 6rd-relay_prefix 10.0.0.0/8 isatap";
        let first = data("sit", made, None).unwrap();
        let mut want = first.clone();
        want.iter_mut().find(|d| d.0 == 4).unwrap().1 = vec![5];
        assert_eq!(data("sit", "ttl 5", Some(&first)).unwrap(), want);
        assert_eq!(get(&first, 11).unwrap()[..4], [0x20, 1, 0xd, 0xb8]);
        assert_eq!(get(&first, 13), Some(&32u16.to_ne_bytes()[..]));
        assert_eq!(get(&first, 17), Some(&[0, 7][..]));

        let vti = data(
            "vti",
            "local 127.0.0.1 remote 127.0.0.2 ikey 5 okey 1.2.3.4",
            None,
        )
        .unwrap();
        assert_eq!(get(&vti, 3), Some(&[1, 2, 3, 4][..]));
        assert_eq!(data("vti", "fwmark 0", Some(&vti)).unwrap(), vti);
    }

    #[test]
    fn a_group_is_the_key_of_its_own_tunnel() {
        let got = data("gretap", "remote 224.0.0.5 local 127.0.0.1", None).unwrap();
        assert_eq!(get(&got, 4), Some(&[224, 0, 0, 5][..]));
        assert!(data("ipip", "remote 224.0.0.5", None).is_err());
        assert!(data("vti6", "remote ff02::1 ttl 5", None).is_err());
    }
}
