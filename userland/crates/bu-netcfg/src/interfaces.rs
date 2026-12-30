//! The interface listings that ifconfig(8) and netstat -i share.
use super::*;
use std::{cmp::Ordering, collections::HashMap};

/// Digits at the end of a name sort as a number, and an alias with a number
/// follows its device: d2, d2:9, d2:10, d10. Another alias is a name like any.
fn order(a: &[u8], b: &[u8]) -> Ordering {
    let split = |name: &[u8]| {
        let digits = name.iter().rev().take_while(|b| b.is_ascii_digit()).count();
        let (base, number) = name.split_at(name.len() - digits);
        (base.to_vec(), num::<u64>(number).ok())
    };
    let key = |name: &[u8]| match split(name) {
        (base, Some(alias)) if base.ends_with(b":") => {
            let (base, number) = split(&base[..base.len() - 1]);
            (base, number, Some(alias))
        }
        (base, number) => (base, number, None),
    };
    key(a).cmp(&key(b)).then(a.cmp(b))
}

type Counters = HashMap<Vec<u8>, [u64; 16]>;

/// Which interfaces a listing has, and in which form.
pub struct Listing<'a> {
    /// Only this one, up or not.
    pub only: Option<&'a [u8]>,
    /// Also the ones that are down.
    pub all: bool,
    /// The heading of the table with a line for each, or None for the long form.
    pub table: Option<&'a str>,
}
impl Listing<'_> {
    /// Print it. The result is whether the one interface exists.
    pub fn print(&self, n: &Net, w: &mut dyn Write) -> Result<bool> {
        let counters = match n.table("dev") {
            Ok(data) => sorted_devices(&data)?
                .iter()
                .map(|d| (d.dev.to_vec(), d.counters))
                .collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                w.flush()?;
                let text = "Warning: cannot open /proc/net/dev (No such file or directory). Limited output.\n";
                bu_sys::messages().write_all(text.as_bytes())?;
                Counters::new()
            }
            Err(e) => return Err(e),
        };
        let mut names: Vec<_> = match self.only {
            Some(name) => vec![name.to_vec()],
            None => counters.keys().cloned().chain(n.addressed()?).collect(),
        };
        names.sort_by(|a, b| order(a, b));
        names.dedup();
        let mut found = self.only.is_none();
        let mut rows = vec![];
        for name in names {
            let link = match n.link(&name) {
                Ok(link) => link,
                // It went away, or it is a label that names no interface.
                Err(e) if e.raw_os_error() == Some(19) => continue,
                Err(e) => return Err(e),
            };
            found = true;
            if !self.all && self.only.is_none() && link.flags & UP == 0 {
                continue;
            }
            let c = counters.get(&name);
            match self.table {
                Some(_) => row(&name, &link, c, &mut rows)?,
                None => details(n, &name, &link, c, &mut rows)?,
            }
        }
        if let Some(heading) = self.table {
            writeln!(w, "{heading}")?;
        }
        w.write_all(&rows)?;
        Ok(found)
    }
}

/// The bits of SIOCGIFFLAGS, in the order of the long form.
const FLAGS: [(u32, &str); 14] = [
    (UP, "UP"),
    (BROADCAST, "BROADCAST"),
    (0x4, "DEBUG"),
    (0x8, "LOOPBACK"),
    (POINTOPOINT, "POINTOPOINT"),
    (0x20, "NOTRAILERS"),
    (0x40, "RUNNING"),
    (0x80, "NOARP"),
    (0x100, "PROMISC"),
    (0x200, "ALLMULTI"),
    (0x800, "SLAVE"),
    (0x400, "MASTER"),
    (0x1000, "MULTICAST"),
    (0x8000, "DYNAMIC"),
];
/// The same bits, in the order of the table.
const LETTERS: [(u32, char); 14] = [
    (0x200, 'A'),
    (BROADCAST, 'B'),
    (0x4, 'D'),
    (0x8, 'L'),
    (0x1000, 'M'),
    (0x8000, 'd'),
    (0x100, 'P'),
    (0x20, 'N'),
    (0x80, 'O'),
    (POINTOPOINT, 'P'),
    (0x800, 's'),
    (0x400, 'm'),
    (0x40, 'R'),
    (UP, 'U'),
];
const UP: u32 = 1;
const BROADCAST: u32 = 2;
const POINTOPOINT: u32 = 0x10;

fn row(name: &[u8], link: &Link, counters: Option<&[u64; 16]>, w: &mut dyn Write) -> Result<()> {
    padded(w, name, 15)?;
    write!(w, "{:6} ", link.mtu)?;
    match counters {
        Some(c) => write!(
            w,
            "{:8} {:6} {:6} {:<7} {:7} {:6} {:6} {:6} ",
            c[1], c[2], c[3], c[4], c[9], c[10], c[11], c[12]
        )?,
        None => write!(w, "{:<56}", "     - no statistics available -")?,
    }
    let letters = LETTERS.iter().filter(|f| link.flags & f.0 != 0);
    let flags: String = letters.map(|f| f.1).collect();
    let flags = if link.flags == 0 {
        "[NO FLAGS]"
    } else {
        &flags
    };
    writeln!(w, "{flags}")
}

fn details(
    n: &Net,
    name: &[u8],
    link: &Link,
    counters: Option<&[u64; 16]>,
    w: &mut dyn Write,
) -> Result<()> {
    w.write_all(name)?;
    // The kernel's number for the flags is a signed one.
    write!(w, ": flags={}", link.flags as u16 as i16)?;
    let set = FLAGS.iter().filter(|f| link.flags & f.0 != 0);
    let words: Vec<_> = set.map(|f| f.1).collect();
    match (link.flags, words.is_empty()) {
        (0, _) => write!(w, "<")?,
        (_, true) => (),
        _ => write!(w, "<{}>", words.join(","))?,
    }
    writeln!(w, "  mtu {}", link.mtu)?;
    if let Some(c) = link.address {
        write!(w, "        inet {}  netmask {}", c.address(), c.netmask())?;
        if let (true, Some(ip)) = (link.flags & BROADCAST != 0, link.broadcast) {
            write!(w, "  broadcast {ip}")?
        }
        if let (true, Some(ip)) = (link.flags & POINTOPOINT != 0, link.destination) {
            write!(w, "  destination {ip}")?
        }
        writeln!(w)?;
    }
    for (ip, len, scope, _) in n.v6(name)? {
        let ip = bu_inet::presentation(ip.into());
        write!(w, "        inet6 {ip}  prefixlen {len}  scopeid {scope:#x}")?;
        let mut words: Vec<_> = [
            (0x80, "compat"),
            (0x20, "link"),
            (0x40, "site"),
            (0x10, "host"),
        ]
        .iter()
        .filter_map(|(bit, name)| (scope & bit != 0).then_some(*name))
        .collect();
        if scope & 0x7f == 0 {
            words.push("global")
        }
        if !words.is_empty() {
            write!(w, "<{}>", words.join(","))?
        }
        writeln!(w)?;
    }
    let (kind, address, title) = hardware(link.kind, &link.hardware);
    writeln!(
        w,
        "        {kind}{address}  txqueuelen {}  ({title})",
        link.queue
    )?;
    if let Some(c) = counters {
        writeln!(
            w,
            "        RX packets {}  bytes {} ({})",
            c[1],
            c[0],
            size(c[0])
        )?;
        writeln!(
            w,
            "        RX errors {}  dropped {}  overruns {}  frame {}",
            c[2], c[3], c[4], c[5]
        )?;
        writeln!(
            w,
            "        TX packets {}  bytes {} ({})",
            c[9],
            c[8],
            size(c[8])
        )?;
        writeln!(
            w,
            "        TX errors {}  dropped {} overruns {}  carrier {}  collisions {}",
            c[10], c[11], c[12], c[14], c[13]
        )?;
        resources(&link.resources, w)?;
    }
    writeln!(w)
}

fn resources(r: &Resources, w: &mut dyn Write) -> Result<()> {
    // A smaller number is no port of a device.
    let base = r.base >= 256;
    if r.irq == 0 && r.memory.0 == 0 && r.dma == 0 && !base {
        return Ok(());
    }
    write!(w, "        device ")?;
    if r.irq != 0 {
        write!(w, "interrupt {}  ", r.irq)?
    }
    if base {
        write!(w, "base {:#x}  ", r.base)?
    }
    if r.memory.0 != 0 {
        write!(w, "memory {:#x}-{:x}  ", r.memory.0, r.memory.1)?
    }
    if r.dma != 0 {
        write!(w, "  dma {:#x}", r.dma)?
    }
    writeln!(w)
}

/// The name, the address, and the title of a hardware type of netdevice(7).
fn hardware(kind: u16, address: &[u8; 14]) -> (&'static str, String, &'static str) {
    let join = |bytes: &[u8], mark: &str, upper: bool| {
        let digits = |b: &u8| {
            if upper {
                format!("{b:02X}")
            } else {
                format!("{b:02x}")
            }
        };
        let list: Vec<_> = bytes.iter().map(digits).collect();
        format!(" {}", list.join(mark))
    };
    let none = String::new;
    match kind {
        1 => ("ether", join(&address[..6], ":", false), "Ethernet"),
        7 => ("arcnet", join(&address[..1], "", true), "ARCnet"),
        15 => (
            "dlci",
            format!(" {}", u16::from_ne_bytes([address[0], address[1]])),
            "Frame Relay DLCI",
        ),
        27 => ("eui64", join(&address[..8], ":", true), "Generic EUI-64"),
        256 => ("slip", none(), "Serial Line IP"),
        257 => ("cslip", none(), "VJ Serial Line IP"),
        258 => ("slip6", none(), "6-bit Serial Line IP"),
        259 => ("cslip6", none(), "VJ 6-bit Serial Line IP"),
        264 => ("adaptive", none(), "Adaptive Serial Line IP"),
        512 => ("ppp", none(), "Point-to-Point Protocol"),
        513 => ("hdlc", none(), "(Cisco)-HDLC"),
        516 => ("lapb", none(), "LAPB"),
        768 => ("tunnel", " ".into(), "IPIP Tunnel"),
        770 => ("frad", none(), "Frame Relay Access Device"),
        772 => ("loop", none(), "Local Loopback"),
        774 => (
            "fddi",
            join(&address[..6], "-", true),
            "Fiber Distributed Data Interface",
        ),
        776 => ("sit", none(), "IPv6-in-IPv4"),
        780 => ("hippi", join(&address[..6], ":", true), "HIPPI"),
        _ => {
            // Only eight bytes of a longer address are given as such.
            let mut whole = [0; 16];
            whole[..8].copy_from_slice(&address[..8]);
            ("unspec", join(&whole, "-", true), "UNSPEC")
        }
    }
}

fn size(n: u64) -> String {
    let mut v = n as u128 * 10;
    let mut units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"].into_iter();
    let mut u = units.next().unwrap();
    while v >= 10240 {
        v /= 1024;
        u = units.next().unwrap()
    }
    format!("{}.{} {u}", v / 10, v % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_sort_by_value_and_aliases_follow() {
        // The order of the reference, ifconfig of net-tools.
        let want = "007 7 B1 a10b a9b d1 d2 d2:9 d2:10 d10 d10:a d10:b d10x eth0 eth01 eth1 eth10 eth0.9 eth0.10 lo lo:5 lo1 lo:a test9 test10 test9:b x";
        let mut names: Vec<_> = want.split(' ').map(str::as_bytes).collect();
        names.reverse();
        names.sort_by(|a, b| order(a, b));
        assert_eq!(names.join(&b' '), want.as_bytes());
    }

    #[test]
    fn flags_have_the_words_and_letters_of_the_reference() {
        let show = |flags| {
            let link = Link {
                index: 3,
                flags,
                kind: 772,
                mtu: 1500,
                mac: vec![],
                hardware: [0; 14],
                address: Cidr::parse(b"127.5.0.1/8"),
                broadcast: Some(Ip::LOCALHOST),
                destination: Some(Ip::LOCALHOST),
                queue: 1000,
                resources: Resources::default(),
            };
            let n = Net {
                root: "/nonexistent".into(),
                replay: None,
                host_tables: false,
            };
            let (mut long, mut short) = (vec![], vec![]);
            details(&n, b"d0", &link, None, &mut long).unwrap();
            row(b"d0", &link, None, &mut short).unwrap();
            let long = String::from_utf8(long).unwrap();
            let mut long = long.lines();
            (
                long.next().unwrap().to_owned(),
                long.next().unwrap().trim_start_matches(' ').to_owned(),
                String::from_utf8(short).unwrap()[78..]
                    .trim_end()
                    .to_owned(),
            )
        };
        let own = "inet 127.5.0.1  netmask 255.0.0.0";
        for (flags, long, address, short) in [
            (0, "0<", String::new(), "[NO FLAGS]"),
            (2, "2<BROADCAST>", "  broadcast 127.0.0.1".into(), "B"),
            (16, "16<POINTOPOINT>", "  destination 127.0.0.1".into(), "P"),
            (0x2000, "8192", String::new(), ""),
            (0x8000, "-32768<DYNAMIC>", String::new(), "d"),
            (
                0xffff,
                "-1<UP,BROADCAST,DEBUG,LOOPBACK,POINTOPOINT,NOTRAILERS,RUNNING,NOARP,\
                 PROMISC,ALLMULTI,SLAVE,MASTER,MULTICAST,DYNAMIC>",
                "  broadcast 127.0.0.1  destination 127.0.0.1".into(),
                "ABDLMdPNOPsmRU",
            ),
        ] {
            let want = (
                format!("d0: flags={long}  mtu 1500"),
                format!("{own}{address}"),
                short.to_owned(),
            );
            assert_eq!(show(flags), want);
        }
    }

    #[test]
    fn resources_and_hardware_have_the_words_of_the_reference() {
        let line = |memory, base, irq, dma| {
            let mut out = vec![];
            let r = Resources {
                memory,
                base,
                irq,
                dma,
            };
            resources(&r, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert_eq!(line((0, 0), 0x20, 0, 0), "");
        assert_eq!(
            line((0xf7c00000, 0xf7e00000), 0x320, 16, 2),
            "        device interrupt 16  base 0x320  memory 0xf7c00000-f7e00000    dma 0x2\n"
        );
        assert_eq!(line((0, 0), 0x300, 0, 0), "        device base 0x300  \n");
        assert_eq!(line((0, 0), 0, 0, 3), "        device   dma 0x3\n");
        let bytes = std::array::from_fn(|i| i as u8 + 0xa);
        let show = |kind| {
            let (name, address, title) = hardware(kind, &bytes);
            format!("{name}{address} {title}")
        };
        assert_eq!(show(1), "ether 0a:0b:0c:0d:0e:0f Ethernet");
        assert_eq!(
            show(774),
            "fddi 0A-0B-0C-0D-0E-0F Fiber Distributed Data Interface"
        );
        assert_eq!(
            show(32),
            "unspec 0A-0B-0C-0D-0E-0F-10-11-00-00-00-00-00-00-00-00 UNSPEC"
        );
        assert_eq!(show(768), "tunnel  IPIP Tunnel");
    }
}
