use super::*;
use std::{
    cell::RefCell,
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
};

/// Read local names without converting non-UTF-8 aliases to replacement characters.
pub fn local_name(data: &[u8], ip: Ip) -> Option<&[u8]> {
    lines(data).find_map(|l| {
        let mut f = bu_inet::fields(l);
        (ipv4(f.next()?).ok()? == ip).then(|| f.next()).flatten()
    })
}

/// Asks for the name of an address, in ways other than the hosts(5) file, and
/// remembers it as long as it sees fit.
pub type Ask = Box<dyn FnMut(IpAddr) -> Option<Vec<u8>>>;
/// The names of hosts and networks.
#[derive(Default)]
pub struct Names {
    hosts: HashMap<IpAddr, Vec<u8>>,
    networks: Vec<(Ip, Vec<u8>)>,
    ask: RefCell<Option<Ask>>,
    /// Without names, nothing is looked up and no address has a word.
    pub numeric: bool,
}
impl Names {
    pub fn numeric() -> Self {
        Self {
            numeric: true,
            ..Self::default()
        }
    }
    pub fn load(n: &Net, ask: impl FnMut(IpAddr) -> Option<Vec<u8>> + 'static) -> Result<Self> {
        let mut hosts = HashMap::new();
        for line in lines(&optional(n.root.join("etc/hosts"))?) {
            let mut f = bu_inet::fields(line);
            if let (Some(ip), Some(name)) = (f.next().and_then(bu_inet::parse_ip), f.next()) {
                hosts.entry(ip).or_insert_with(|| name.to_vec());
            }
        }
        // networks(5): a name, and a number whose last zeros may be missing.
        let network = |line: &[u8]| {
            let mut f = bu_inet::fields(line);
            let name = f.next()?.to_vec();
            let mut ip = [0; 4];
            for (i, part) in f.next()?.split(|&b| b == b'.').enumerate() {
                *ip.get_mut(i)? = num(part).ok()?;
            }
            Some((Ip::from(ip), name))
        };
        Ok(Self {
            hosts,
            networks: lines(&optional(n.root.join("etc/networks"))?)
                .filter_map(network)
                .collect(),
            ask: RefCell::new((!n.fixture()).then(|| Box::new(ask) as Ask)),
            numeric: false,
        })
    }
    pub fn host(&self, ip: IpAddr) -> Option<Vec<u8>> {
        if self.numeric {
            return None;
        }
        let known = self.hosts.get(&ip).cloned();
        known.or_else(|| self.ask.borrow_mut().as_mut()?(ip))
    }
    /// The number of a network that networks(5) names.
    pub fn address(&self, name: &[u8]) -> Option<Ip> {
        let found = self.networks.iter().find(|(_, other)| other == name);
        found.map(|(ip, _)| *ip)
    }
    fn network(&self, ip: Ip) -> Option<Vec<u8>> {
        let found = self.networks.iter().find(|(other, _)| *other == ip);
        found.map(|(_, name)| name.clone())
    }
    /// An address as netstat(8) and route(8) print it: its name, or else its
    /// number, with brackets around `::` when names are wanted.
    pub fn show(&self, ip: IpAddr) -> Vec<u8> {
        let ip = ip.to_canonical();
        match ip {
            IpAddr::V4(v4) if v4.is_unspecified() => b"0.0.0.0".to_vec(),
            IpAddr::V6(v6) if v6.is_unspecified() && !self.numeric => b"[::]".to_vec(),
            IpAddr::V6(v6) if v6.is_unspecified() => b"::".to_vec(),
            _ => self
                .host(ip)
                .unwrap_or_else(|| bu_inet::presentation(ip).to_string().into()),
        }
    }
}

/// The columns after a route's flags.
#[derive(Clone, Copy, PartialEq)]
pub enum Columns {
    /// The packet size, the window, and the round trip.
    Sizes,
    /// The metric and the uses.
    Metric,
    /// All of them.
    Both,
}
/// Which routes a listing has, and in which form.
pub struct Routing<'a> {
    pub names: &'a Names,
    pub columns: Columns,
    /// inet, inet6, or both, in the order that they are shown.
    pub families: &'a [&'static str],
    /// The routes, and the cache of them that Linux once had.
    pub table: bool,
    pub cache: bool,
}
impl Routing<'_> {
    /// Print them, up to the first table that cannot be read. The result is
    /// whether there was none.
    pub fn print(&self, n: &Net, w: &mut dyn Write) -> Result<bool> {
        for (family, cache) in self
            .families
            .iter()
            .flat_map(|f| [(*f, false), (*f, true)])
            .filter(|(_, cache)| if *cache { self.cache } else { self.table })
        {
            let six = family == "inet6";
            let (file, name) = match (six, cache) {
                (false, false) => ("route", "INET (IPv4)"),
                (false, true) => ("rt_cache", "INET (IPv4)"),
                (true, _) => ("ipv6_route", "INET6 (IPv6)"),
            };
            let show = |data: &[u8], w: &mut dyn Write| match (six, cache) {
                (true, _) => self.inet6(data, cache, w),
                (false, false) => self.inet(data, w),
                (false, true) => self.old_cache(w),
            };
            match n.table(file) {
                Ok(data) if show(&data, w)? => (),
                Ok(_) => return Ok(false),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    writeln!(w, "{name} not configured in this system.")?;
                    w.flush()?;
                    let text = format!("/proc/net/{file}: No such file or directory\n");
                    bu_sys::messages().write_all(text.as_bytes())?;
                    return Ok(false);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }
    fn heading(&self) -> &'static str {
        match self.columns {
            Columns::Sizes => "  MSS Window  irtt Iface",
            Columns::Metric => "Metric Ref    Use Iface",
            Columns::Both => "Metric Ref    Use Iface    MSS   Window irtt",
        }
    }
    /// Linux keeps the cache's file, and nothing in it.
    fn old_cache(&self, w: &mut dyn Write) -> Result<bool> {
        let more = if self.columns == Columns::Both {
            "  TOS HHRef HHUptod     SpecDst"
        } else {
            ""
        };
        let columns = self.heading();
        writeln!(w, "Kernel IP routing cache\nSource          Destination     Gateway         Flags {columns}{more}")?;
        Ok(true)
    }
    fn inet(&self, data: &[u8], w: &mut dyn Write) -> Result<bool> {
        writeln!(
            w,
            "Kernel IP routing table\nDestination     Gateway         Genmask         Flags {}",
            self.heading()
        )?;
        for row in lines(data).skip(1) {
            let r = Route::parse(row)?;
            if r.flags & 1 == 0 {
                continue;
            }
            let to = match r.dest.address() {
                IpAddr::V4(to) => to,
                IpAddr::V6(_) => return Err(invalid()),
            };
            let name = match () {
                _ if self.names.numeric => None,
                _ if r.dest.prefix_len() == 0 => Some(b"default".to_vec()),
                _ if to.is_unspecified() => None,
                _ if r.flags & 4 != 0 => self.names.host(to.into()),
                _ => self.names.network(to),
            };
            column(w, &name.unwrap_or_else(|| to.to_string().into()))?;
            let reject = r.flags & 0x200 != 0;
            let gateway = match reject {
                true => b"-".to_vec(),
                false => self.names.show(r.gateway.into()),
            };
            w.write_all(b" ")?;
            column(w, &gateway)?;
            let first = if reject { '!' } else { 'U' };
            const LETTERS: [(u32, char); 9] = [
                (0x2, 'G'),
                (0x4, 'H'),
                (0x8, 'R'),
                (0x10, 'D'),
                (0x20, 'M'),
                (0x40, 'u'),
                (0x80, 'w'),
                (0x100, 'i'),
                (0x400, 'n'),
            ];
            let mut flags = String::from(first);
            flags.extend(
                LETTERS
                    .iter()
                    .filter(|(bit, _)| r.flags & bit != 0)
                    .map(|(_, c)| c),
            );
            write!(w, " {:<15} {flags:<5} ", r.dest.netmask())?;
            // A route that sends nothing has no device and no sizes.
            let or = |value: String| if reject { "-".into() } else { value };
            let [mtu, window, irtt] = [r.mtu, r.window, r.irtt].map(|v| or(v.to_string()));
            let dev: &[u8] = if reject { b"-" } else { r.dev };
            if self.columns != Columns::Sizes {
                write!(
                    w,
                    "{:<6} {:<6} {:3} ",
                    r.metric,
                    or(r.refs.to_string()),
                    r.uses
                )?;
            }
            match self.columns {
                Columns::Sizes => write!(w, "{mtu:>5} {window:<6} {irtt:>5} ")?,
                Columns::Metric => (),
                Columns::Both => {
                    padded(w, &dev[..dev.len().min(6)], 6)?;
                    writeln!(w, "   {mtu:<5} {window:<6} {irtt}")?;
                    continue;
                }
            }
            w.write_all(dev)?;
            w.write_all(b"\n")?;
        }
        // The kernel leaves out even the heading before the first address.
        Ok(!data.is_empty())
    }
    fn inet6(&self, data: &[u8], cached: bool, w: &mut dyn Write) -> Result<bool> {
        let kind = if cached { "cache" } else { "table" };
        writeln!(w, "Kernel IPv6 routing {kind}\nDestination                    Next Hop                   Flag Met Ref  Use If")?;
        for row in lines(data) {
            let mut f = fields(row);
            let mut next = || f.next().ok_or_else(invalid);
            let to = ipv6(next()?)?;
            let length = hex(next()?)?;
            let _source = (next()?, next()?);
            let gateway = ipv6(next()?)?;
            // The kernel's numbers are signed here: a default that refuses
            // has the metric -1.
            let mut number = || Ok::<_, io::Error>(hex(next()?)? as i32);
            let (metric, refs, uses, bits) = (number()?, number()?, number()?, number()? as u32);
            let dev = name(next()?)?;
            if cached != (bits & 1 << 24 != 0) {
                continue;
            }
            const LETTERS: [(u32, char); 12] = [
                (0x1, 'U'),
                (0x200, '!'),
                (0x2, 'G'),
                (0x4, 'H'),
                (1 << 16, 'D'),
                (1 << 18, 'A'),
                (1 << 24, 'C'),
                (1 << 17, 'a'),
                (1 << 22, 'e'),
                (1 << 5, 'm'),
                (1 << 21, 'n'),
                (1 << 25, 'f'),
            ];
            let flags: String = LETTERS
                .iter()
                .filter(|(bit, _)| bits & bit != 0)
                .map(|(_, c)| c)
                .collect();
            let to = [
                &self.names.show(to.into())[..],
                format!("/{length}").as_bytes(),
            ]
            .concat();
            padded(w, &to, 30)?;
            w.write_all(b" ")?;
            padded(w, &self.names.show(gateway.into()), 26)?;
            write!(w, " {flags:<4} {metric:<3} {refs} {uses:>6} ")?;
            w.write_all(dev)?;
            w.write_all(b"\n")?;
        }
        Ok(true)
    }
}
/// An IPv4 address, or as much of its name as the column holds.
fn column(w: &mut dyn Write, text: &[u8]) -> Result<()> {
    padded(w, &text[..text.len().min(15)], 15)
}
/// The 32 hexadecimal digits of the kernel's IPv6 tables.
pub fn ipv6(word: &[u8]) -> Result<Ipv6Addr> {
    std::str::from_utf8(word)
        .ok()
        .filter(|w| w.len() == 32)
        .and_then(|w| u128::from_str_radix(w, 16).ok())
        .map(Ipv6Addr::from)
        .ok_or_else(invalid)
}
