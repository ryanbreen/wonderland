//! ip tunnel: ip-tunnel(8), the older way to make a tunnel. It asks for the
//! same links as `ip link` does, over rtnetlink(7).
use crate::args::*;
use crate::link::{self, counter, Link};
use crate::tunnel::{self, flag_bits, INNER_CLASS, INNER_LABEL, LOCAL_REMOTE, NO_LIMIT, TAKE_DSCP};
use crate::wrap::{self, Mode};
use crate::{Ip, Json};
use bu_netcfg::kernel::{Attrs, Message, Request, CREATE, EXCLUSIVE};
use bu_netcfg::{refuse, Result};

const HELP: &str = "Usage: ip tunnel [show [[name] NAME]]
       ip tunnel {add | change} [name] NAME [mode MODE] [SETTING]...
       ip tunnel del [name] NAME
       ip tunnel 6rd dev NAME {6rd-prefix PREFIX | 6rd-relay_prefix PREFIX |
          6rd-reset}...

  MODE     ipip | gre | sit | isatap | vti, or over IPv6
           ip6ip6 | ipip6 | any | ip6gre | vti6
  SETTING  remote ADDRESS | local ADDRESS | dev NAME | ttl NUMBER | tos TOS |
           [i|o]key KEY | [i|o]seq | [i|o]csum | [no]pmtudisc |
           [no]ignore-df | encaplimit NUMBER | flowlabel NUMBER |
           [no]allow-localremote
";
/// Each mode, by its names, and whether it runs over IPv6.
const MODES: [(&[&str], bool, Mode); 11] = [
    (
        &["ipip", "ip/ip", "ipv4/ipv4"],
        false,
        Mode::of(b"ipip", Some(4)),
    ),
    (&["gre", "gre/ip"], false, Mode::of(b"gre", None)),
    (
        &["sit", "ipv6/ip", "ip6ip"],
        false,
        Mode::of(b"sit", Some(41)),
    ),
    (
        &["isatap"],
        false,
        Mode {
            isatap: true,
            ..Mode::of(b"sit", Some(41))
        },
    ),
    (&["vti"], false, Mode::of(b"vti", None)),
    (&["any/ip"], false, Mode::of(b"ipip", Some(0))),
    (
        &["ip6ip6", "ipv6/ipv6"],
        true,
        Mode::of(b"ip6tnl", Some(41)),
    ),
    (
        &["ipip6", "ip4ip6", "ip/ipv6", "ipv4/ipv6"],
        true,
        Mode::of(b"ip6tnl", Some(4)),
    ),
    (&["any", "any/ipv6"], true, Mode::of(b"ip6tnl", Some(0))),
    (&["ip6gre", "gre/ipv6"], true, Mode::of(b"ip6gre", None)),
    (&["vti6"], true, Mode::of(b"vti6", None)),
];
/// The settings that have a value after them.
const VALUED: [&str; 19] = [
    "remote",
    "local",
    "dev",
    "key",
    "ikey",
    "okey",
    "ttl",
    "hoplimit",
    "hlim",
    "tos",
    "tclass",
    "dsfield",
    "encaplimit",
    "flowlabel",
    "dscp",
    "fwmark",
    "6rd-prefix",
    "6rd-relay_prefix",
    "encap",
];
const ALONE: [&str; 21] = [
    "seq",
    "iseq",
    "oseq",
    "noseq",
    "noiseq",
    "nooseq",
    "csum",
    "icsum",
    "ocsum",
    "nocsum",
    "noicsum",
    "noocsum",
    "nokey",
    "noikey",
    "nookey",
    "pmtudisc",
    "nopmtudisc",
    "ignore-df",
    "noignore-df",
    "allow-localremote",
    "noallow-localremote",
];

/// The words of a command: the name, the mode, and the settings.
#[derive(Default)]
struct Wanted<'a> {
    name: Option<&'a [u8]>,
    mode: Option<Mode<'a>>,
    settings: Vec<&'a [u8]>,
}
impl<'a> Wanted<'a> {
    fn read(words: &mut Words<'a>, family: u8) -> Result<Self> {
        let mut w = Self::default();
        while let Some(key) = words.next() {
            let among = |list: &[&str]| list.iter().any(|s| s.as_bytes() == key);
            if key == b"mode" {
                let word = words.value()?;
                let right = |six: bool| family == 0 || (family == INET6) == six;
                let named = |m: &&(&[&str], bool, Mode)| {
                    right(m.1) && m.0.iter().any(|n| n.as_bytes() == word)
                };
                let unknown = || say(&[b"Unknown tunnel mode \"", word, b"\""], 255);
                w.mode = Some(MODES.iter().find(named).ok_or_else(unknown)?.2)
            } else if among(&VALUED) {
                w.settings.extend([key, words.value()?])
            } else if among(&ALONE) {
                w.settings.push(key)
            } else {
                let name = if key == b"name" { words.value()? } else { key };
                if w.name.is_some() {
                    return Err(garbage("name", name));
                }
                w.name = Some(interface(name, "\"name\"", LONGEST)?)
            }
        }
        Ok(w)
    }
}
/// What a list of tunnels is narrowed to.
enum Filter {
    Remote(Vec<u8>),
    Local(Vec<u8>),
    Over(u32),
}
impl Filter {
    fn holds(&self, a: &Attrs, n: &tunnel::Numbers) -> bool {
        match self {
            Self::Remote(bytes) => a.get(n.remote) == Some(bytes),
            Self::Local(bytes) => a.get(n.local) == Some(bytes),
            Self::Over(link) => a.u32(n.link) == Some(*link),
        }
    }
}
fn missing(what: &str, name: &[u8]) -> std::io::Error {
    say(
        &[
            what.as_bytes(),
            b" tunnel \"",
            name,
            b"\" failed: No such device",
        ],
        1,
    )
}

impl Ip<'_> {
    pub fn tunnel(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let usage = || refuse(HELP, 255);
        match whole(
            command,
            &["add", "change", "delete", "show", "list", "help"],
        ) {
            b"add" => {
                let w = Wanted::read(&mut words, self.opt.family)?;
                let text = b"cannot determine tunnel mode (ipip, gre, vti or sit)";
                let mode = w.mode.ok_or_else(|| say(&[text], 1))?;
                let data = wrap::tunnel(self, &mode, &w.settings, None)?;
                if !self.net.netlink() {
                    return Err(unsupported());
                }
                let mut r = Request::new(link::NEW, CREATE | EXCLUSIVE, &link::header(0, 0, 0, 0));
                if let Some(name) = w.name {
                    r.name(link::NAME, name);
                }
                self.tunnel_change(r, mode.kind, data)
            }
            b"change" => {
                let w = Wanted::read(&mut words, self.opt.family)?;
                let name = w.name.ok_or_else(|| required("name"))?;
                self.tunnel_set(name, w.mode, &w.settings)
            }
            b"6rd" => {
                let (mut dev, mut settings) = (None, vec![]);
                while let Some(key) = words.next() {
                    match key {
                        b"dev" => dev = Some(words.value()?),
                        b"6rd-prefix" | b"6rd-relay_prefix" => {
                            settings.extend([key, words.value()?])
                        }
                        b"6rd-reset" => settings.push(key),
                        _ => return Err(say(&[b"Invalid 6RD parameter \"", key, b"\""], 255)),
                    }
                }
                let dev = dev.ok_or_else(|| say(&[b"Must specify device"], 255))?;
                self.tunnel_set(dev, Some(Mode::of(b"sit", None)), &settings)
            }
            b"delete" => {
                let w = Wanted::read(&mut words, self.opt.family)?;
                let name = w.name.ok_or_else(|| required("name"))?;
                let found = self.find(name)?.ok_or_else(|| missing("delete", name))?;
                let l = Link::parse(&found)?;
                let kind = kind_of(&l)?;
                let right = |m: &Mode| wrap::alike(kind, m.kind);
                if !wrap::known(kind) || !w.mode.as_ref().is_none_or(right) {
                    return Err(no_tunnel(name));
                }
                self.ask(Request::new(
                    link::NEW + 1,
                    0,
                    &link::header(0, l.index, 0, 0),
                ))
                .map(drop)
            }
            b"show" | b"list" | b"lst" => self.tunnel_show(&mut words),
            b"prl" => Err(match words.next() {
                None => say(&[b"Must specify device"], 255),
                Some(_) => say(&[b"ip: the list of ISATAP routers is not supported"], 1),
            }),
            b"help" => Err(usage()),
            _ => {
                let text: [&[u8]; 3] = [
                    b"Command \"",
                    command,
                    b"\" is unknown, try \"ip tunnel help\"",
                ];
                Err(say(&text, 255))
            }
        }
    }
    fn tunnel_set(&mut self, name: &[u8], mode: Option<Mode>, settings: &[&[u8]]) -> Result<()> {
        let found = self.find(name)?.ok_or_else(|| missing("get", name))?;
        let l = Link::parse(&found)?;
        let kind = kind_of(&l)?;
        let mode = match mode {
            Some(m) if wrap::alike(kind, m.kind) => Mode { kind, ..m },
            None if wrap::known(kind) => Mode::of(kind, None),
            _ => return Err(no_tunnel(name)),
        };
        let info = l.attrs.nest(link::INFO)?;
        let data = wrap::tunnel(self, &mode, settings, Some(&info.nest(link::DATA)?))?;
        let r = Request::new(link::NEW, 0, &link::header(0, l.index, 0, 0));
        self.tunnel_change(r, kind, data)
    }
    fn tunnel_change(
        &mut self,
        mut r: Request,
        kind: &[u8],
        data: crate::kinds::Data,
    ) -> Result<()> {
        r.nest(link::INFO, true, |r| {
            r.name(link::KIND, kind);
            r.nest(link::DATA, true, |r| {
                for (attr, value) in &data {
                    r.attr(*attr, value);
                }
            });
        });
        self.ask(r).map(drop)
    }

    fn tunnel_show(&mut self, words: &mut Words) -> Result<()> {
        let w = Wanted::read(words, self.opt.family)?;
        let six = match &w.mode {
            Some(m) => tunnel::numbers(m.kind).is_some_and(|n| n.six),
            None => self.opt.family == INET6,
        };
        let filters = self.tunnel_filters(&w.settings, if six { INET6 } else { INET })?;
        let mut shown = 0;
        for m in self.links_matching(&link::Filter::default())? {
            let l = Link::parse(&m)?;
            let info = l.attrs.nest(link::INFO)?;
            let kind = info.text(link::KIND).unwrap_or_default();
            // The links that carry Ethernet frames are left to ip link.
            let listed: [&[u8]; 7] = [
                b"ipip", b"gre", b"sit", b"vti", b"ip6tnl", b"ip6gre", b"vti6",
            ];
            let Some(n) = tunnel::numbers(kind).filter(|n| listed.contains(&kind) && n.six == six)
            else {
                continue;
            };
            let a = info.nest(link::DATA)?;
            let right = w.name.is_none_or(|name| name == l.name())
                && w.mode.as_ref().is_none_or(|m| m.kind == kind)
                && filters.iter().all(|f| f.holds(&a, &n));
            if right {
                shown += 1;
                self.tunnel_row(&m)?
            }
        }
        match w.name {
            Some(name) if shown == 0 && (six || w.mode.is_some()) => Err(missing("get", name)),
            _ => self.out.close(self.w),
        }
    }
    fn tunnel_filters(&mut self, words: &[&[u8]], family: u8) -> Result<Vec<Filter>> {
        let mut words = Words(words);
        let mut list = vec![];
        while let Some(key) = words.next() {
            list.push(match key {
                b"remote" | b"local" => {
                    let bytes = Prefix::address(words.value()?, family)?.bytes;
                    if key == b"local" {
                        Filter::Local(bytes)
                    } else {
                        Filter::Remote(bytes)
                    }
                }
                b"dev" => {
                    let name = words.value()?;
                    let found = self.find(name)?.ok_or_else(|| missing("get", name))?;
                    Filter::Over(Link::parse(&found)?.index)
                }
                _ => return Err(say(&[b"ip: tunnels are not listed by \"", key, b"\""], 1)),
            })
        }
        Ok(list)
    }
    fn tunnel_row(&mut self, m: &Message) -> Result<()> {
        let l = Link::parse(m)?;
        let info = l.attrs.nest(link::INFO)?;
        let kind = info.text(link::KIND).unwrap_or_default();
        let Some(n) = tunnel::numbers(kind) else {
            return Ok(());
        };
        let a = info.nest(link::DATA)?;
        let gre = n.limit == 11;
        let plain = n.ttl == 0;
        let outer = if n.six { "ipv6" } else { "ip" };
        let inner = match (kind, a.u8(9)) {
            _ if gre => "gre",
            (b"vti" | b"vti6", _) => "vti",
            (_, Some(4)) => "ip",
            (_, Some(41)) => "ipv6",
            (_, Some(137)) => "mpls",
            _ => "any",
        };
        let mode = format!("{inner}/{outer}");
        let mut row = self.out.row();
        row.put("ifname", l.name());
        row.put("mode", &mode[..]);
        row.text([l.name(), b": ", mode.as_bytes()].concat());
        for (attr, name) in [(n.remote, "remote"), (n.local, "local")] {
            let bytes = a.get(attr).filter(|b| b.iter().any(|&b| b != 0));
            let (text, value): (Vec<u8>, _) = match bytes {
                Some(b) => (self.address_text(b), None),
                None if n.six => (b"::".into(), None),
                None => (b"any".into(), Some(b"0.0.0.0".to_vec())),
            };
            row.text([b" ", name.as_bytes(), b" ", &text].concat());
            row.put(name, value.unwrap_or(text))
        }
        if let Some(link) = a.u32(n.link).filter(|&link| link != 0) {
            let name = self.link_name(link)?;
            row.text([b" dev ", &name[..]].concat());
            row.put("dev", name)
        }
        let flags = flag_bits(&a, n.flags);
        if n.six && !plain {
            six_shown(&mut row, &a, &n, flags)
        } else if !plain {
            let ttl = a.u8(n.ttl).unwrap_or(0);
            row.text(match ttl {
                0 => " ttl inherit".into(),
                _ => format!(" ttl {ttl}"),
            });
            if ttl != 0 {
                row.put("ttl", u32::from(ttl))
            }
            let tos = a.u8(if gre { 9 } else { 5 }).unwrap_or(0);
            let text = match (tos & 1 != 0, tos & !1) {
                (false, 0) => String::new(),
                (true, 0) => "inherit".into(),
                (true, rest) => format!("inherit/{rest:#x}"),
                (false, rest) => format!("{rest:#x}"),
            };
            if !text.is_empty() {
                row.text(format!(" tos {text}"));
                row.put("tos", text)
            }
            if a.u8(10).is_none_or(|on| on == 0) {
                row.text(" nopmtudisc");
                row.put("nopmtudisc", Json::Null)
            }
            if !gre && flags & 1 != 0 {
                row.text(" isatap");
                row.put("isatap", Json::Null)
            }
        }
        let header = |attr| match (gre, a.get(attr)) {
            (true, Some(&[high, low])) => u16::from_be_bytes([high, low]),
            _ => 0,
        };
        let header = [header(2), header(3)];
        let keys = n
            .keys
            .map(|attr| a.get(attr).and_then(|b| <[u8; 4]>::try_from(b).ok()));
        let used = |way: usize| match gre {
            true => header[way] & 0x2000 != 0,
            false => plain && keys[way] != Some([0; 4]),
        };
        let keys = [0, 1].map(|way| keys[way].filter(|_| used(way)).map(u32::from_be_bytes));
        let mut key = |name: &'static str, n: Option<u32>| {
            if let Some(n) = n {
                row.text(format!(" {name} {n}"));
                row.put(name, n)
            }
        };
        if keys[0].is_some() && keys[0] == keys[1] {
            key("key", keys[0])
        } else {
            key("ikey", keys[0]);
            key("okey", keys[1])
        }
        let mut list = vec![];
        for (way, bit, name, line) in [
            (0, 0x1000, "iseq", "Drop packets out of sequence."),
            (
                0,
                0x8000,
                "icsum",
                "Checksum in received packet is required.",
            ),
            (1, 0x1000, "oseq", "Sequence packets on output."),
            (1, 0x8000, "ocsum", "Checksum output packets."),
        ] {
            if header[way] & bit != 0 {
                row.text(format!("\n  {line}"));
                list.push(name)
            }
        }
        row.put("flags", Json::words(list));
        if let Some(data) = l.attrs.get(link::STATS).filter(|_| self.opt.stats > 0) {
            let at = |i| counter(data, i);
            let list = [at(0), at(2), at(4), at(12), at(14), at(8)];
            row.text("\nRX: Packets    Bytes        Errors CsumErrs OutOfSeq Mcasts\n");
            let [a, b, c, d, e, f] = list;
            row.text(format!("    {a:<10} {b:<12} {c:<6} {d:<8} {e:<8} {f:<8}\n"));
            row.text("TX: Packets    Bytes        Errors DeadLoop NoRoute  NoBufs\n");
            let [a, b, c, d, e, f] = [at(1), at(3), at(5), at(9), at(17), at(7)];
            row.text(format!("    {a:<10} {b:<12} {c:<6} {d:<8} {e:<8} {f:<6}"))
        }
        self.out.emit(self.w, row)
    }
}
/// The fields of the IPv6 header around the packets.
fn six_shown(row: &mut crate::out::Row, a: &Attrs, n: &tunnel::Numbers, flags: u32) {
    let limit = match flags & NO_LIMIT != 0 {
        true => "none".into(),
        false => a.u8(n.limit).unwrap_or(0).to_string(),
    };
    let ttl = match a.u8(n.ttl).unwrap_or(0) {
        0 => "inherit".into(),
        ttl => ttl.to_string(),
    };
    let flow = a
        .get(n.flow)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_be_bytes);
    let class = match flags & INNER_CLASS != 0 {
        true => "inherit".into(),
        false => format!("0x{:02x}", flow >> 20 & 0xff),
    };
    let label = match flags & INNER_LABEL != 0 {
        true => "inherit".into(),
        false => format!("0x{:05x}", flow & 0xfffff),
    };
    for (name, text) in [
        ("encaplimit", limit),
        ("hoplimit", ttl),
        ("tclass", class),
        ("flowlabel", label),
    ] {
        row.text(format!(" {name} {text}"));
        row.put(name, text)
    }
    row.text(format!(" (flowinfo 0x{flow:08x})"));
    for (bit, name) in [
        (TAKE_DSCP, "dscp inherit"),
        (LOCAL_REMOTE, "allow-localremote"),
    ] {
        if flags & bit != 0 {
            row.text(format!(" {name}"));
            row.put(name, true)
        }
    }
}
fn kind_of<'a>(l: &Link<'a>) -> Result<&'a [u8]> {
    Ok(l.attrs
        .nest(link::INFO)?
        .text(link::KIND)
        .unwrap_or_default())
}
fn no_tunnel(name: &[u8]) -> std::io::Error {
    say(&[b"ip: \"", name, b"\" is no tunnel of that mode"], 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_goes_by_its_family() {
        let read = |text: &str, family| {
            let list: Vec<&[u8]> = text.split(' ').map(str::as_bytes).collect();
            let w = Wanted::read(&mut Words(&list), family)?;
            Ok::<_, std::io::Error>((
                w.name.map(<[u8]>::to_vec),
                w.mode.map(|m| m.kind.to_vec()),
                w.settings.len(),
            ))
        };
        let want = (Some(b"mode".to_vec()), Some(b"sit".to_vec()), 2);
        assert_eq!(read("name mode mode isatap dev name", 0).unwrap(), want);
        assert!(read("t0 mode gre", INET6).is_err());
        assert!(read("t0 mode ip6gre", INET).is_err());
        assert!(read("t0 t1 mode gre", 0).is_err());
        for (names, _, mode) in &MODES {
            assert!(wrap::known(mode.kind), "{names:?}");
        }
    }
}
