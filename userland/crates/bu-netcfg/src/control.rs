use super::*;
use bu_inet::Family;
/// What these commands say about a host that is not there.
pub const UNKNOWN_HOST: &str = "Unknown host";
use std::{
    net::{IpAddr, Ipv6Addr},
    path::PathBuf,
    sync::Mutex,
};

pub struct Link {
    pub index: u32,
    pub flags: u32,
    pub kind: u16,
    pub mtu: u32,
    pub mac: Vec<u8>,
    /// The first bytes of the hardware address, as many as a request holds.
    pub hardware: [u8; 14],
    pub address: Option<Cidr>,
    /// The broadcast address, and the address at the other end of the link.
    pub broadcast: Option<Ip>,
    pub destination: Option<Ip>,
    pub queue: u32,
    pub resources: Resources,
}
/// What a device occupies: struct ifmap of netdevice(7).
#[derive(Default)]
pub struct Resources {
    pub memory: (u64, u64),
    pub base: u16,
    pub irq: u8,
    pub dma: u8,
}
pub struct Net {
    pub root: PathBuf,
    pub(crate) replay: Option<Replay>,
    /// Whether FreeBSD's own tables are in the place of Linux's.
    pub(crate) host_tables: bool,
}
pub(crate) struct Replay {
    links: Vec<u8>,
    requests: Vec<u8>,
    netlink: Vec<u8>,
    pub(crate) kernel: Option<Mutex<kernel::Transcript>>,
}
impl Net {
    pub fn open() -> Result<Self> {
        let fixture = std::env::var_os("BU_NETCFG_ROOT");
        let root = fixture
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| "/".into());
        let replay = if fixture.is_some() {
            Some(Replay {
                links: optional(root.join("ioctl"))?,
                requests: optional(root.join("requests"))?,
                netlink: optional(root.join("netlink"))?,
                kernel: kernel::Transcript::open(root.join("kernel"))?.map(Mutex::new),
            })
        } else {
            None
        };
        Ok(Self {
            root,
            replay,
            host_tables: false,
        })
    }
    /// Take FreeBSD's own tables of interfaces, routes, and counters for those of
    /// proc_pid_net(5). They do not tell enough of an interface to configure one.
    pub fn take_host_tables(&mut self) {
        self.host_tables = cfg!(target_os = "freebsd") && !self.fixture()
    }
    pub fn fixture(&self) -> bool {
        self.replay.is_some()
    }
    /// The addresses of a host name: the hosts(5) file's, or else the ones a
    /// name server gives.
    pub fn host_addresses(&self, name: &[u8]) -> Vec<IpAddr> {
        self.look_up(name, Family::Any).unwrap_or_default()
    }
    /// Those of one family, or why there is none: servers that say that no such
    /// host is there are not servers that cannot tell.
    pub fn look_up(
        &self,
        name: &[u8],
        family: Family,
    ) -> std::result::Result<Vec<IpAddr>, &'static str> {
        const FAILED: &str = "Host name lookup failure";
        let data = optional(self.root.join("etc/hosts")).unwrap_or_default();
        let list: Vec<_> = lines(&data)
            .filter_map(|line| {
                let mut f = bu_inet::fields(line);
                let ip = bu_inet::parse_ip(f.next()?)?;
                let own = family.has(&(ip, 0).into());
                (own && f.any(|n| n.eq_ignore_ascii_case(name))).then_some(ip)
            })
            .collect();
        match list.is_empty() {
            false => return Ok(list),
            true if self.fixture() => return Err(FAILED),
            true => {}
        }
        let found = bu_inet::endpoints_of(name, 0, family);
        let found = found.map_err(|e| match bu_inet::lookup_reason(&e) {
            bu_inet::NO_HOST => UNKNOWN_HOST,
            bu_inet::NO_ADDRESS => "No address associated with name",
            _ => FAILED,
        })?;
        Ok(found.into_iter().map(|a| a.ip()).collect())
    }
    /// The first IPv4 address of a host: a number, or a name.
    pub fn host_v4(&self, word: &[u8]) -> std::result::Result<Ip, &'static str> {
        if let Some(ip) = bu_inet::inet_aton(word) {
            return Ok(ip);
        }
        // No name is made of digits and dots alone, begins with a dash, or has
        // a slash.
        let number = word.iter().all(|b| b.is_ascii_digit() || *b == b'.');
        if number || word.starts_with(b"-") || word.iter().any(|b| b"/#".contains(b)) {
            return Err(UNKNOWN_HOST);
        }
        let v4 = |ip: IpAddr| match ip {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        };
        let found = self.look_up(word, Family::V4)?;
        found.into_iter().find_map(v4).ok_or(UNKNOWN_HOST)
    }
    /// Empty the kernel's cache of IPv4 routes, as ip-sysctl's route/flush does.
    pub fn flush_route_cache(&self) -> Result<()> {
        const FLUSH: &str = "proc/sys/net/ipv4/route/flush";
        if !self.fixture() {
            live()?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .open(self.root.join(FLUSH))
            .and_then(|mut f| f.write_all(b"1\n"))
            .map_err(|e| {
                let why = kernel::strerror(e.raw_os_error().unwrap_or(0));
                refuse(format!("Cannot open \"/{FLUSH}\": {why}\n"), 1)
            })
    }
    pub fn finish(&self) -> Result<()> {
        if self.replay.as_ref().is_some_and(|r| {
            !r.requests.is_empty()
                || !r.netlink.is_empty()
                || r.kernel
                    .as_ref()
                    .is_some_and(|k| !k.lock().unwrap().complete())
        }) {
            return Err(io::Error::other("missing network operation"));
        }
        Ok(())
    }
    pub fn table(&self, file: &str) -> Result<Vec<u8>> {
        if !self.fixture() {
            #[cfg(target_os = "freebsd")]
            if self.host_tables {
                return crate::freebsd::table(file);
            }
            live()?;
        }
        read(self.root.join("proc/net").join(file))
    }
    /// The IPv6 addresses of an interface, each with the length of its
    /// prefix, its scope, and its flags.
    pub fn v6(&self, dev: &[u8]) -> Result<Vec<(Ipv6Addr, u32, u32, u32)>> {
        let mut out = vec![];
        for row in lines(&optional(self.root.join("proc/net/if_inet6"))?) {
            let f: Vec<_> = fields(row).take(6).collect();
            if f.len() != 6 {
                return Err(invalid());
            }
            if f[5] == dev {
                let a = u128::from_str_radix(std::str::from_utf8(f[0]).map_err(|_| invalid())?, 16)
                    .map_err(|_| invalid())?;
                out.push((Ipv6Addr::from(a), hex(f[2])?, hex(f[3])?, hex(f[4])?));
            }
        }
        Ok(out)
    }
    pub fn link(&self, dev: &[u8]) -> Result<Link> {
        name(dev)?;
        #[cfg(target_os = "freebsd")]
        if self.host_tables {
            return crate::freebsd::link(dev);
        }
        if let Some(r) = self.replay.as_ref().filter(|r| !r.recorded()) {
            for row in lines(&r.links) {
                let f: Vec<_> = fields(row).take(10).collect();
                if f.len() != 9 {
                    return Err(invalid());
                }
                if f[0] != dev {
                    continue;
                }
                let address = if f[6] == b"-" {
                    None
                } else {
                    Some(
                        Cidr::from_netmask(Ip::from(hex(f[6])?), Ip::from(hex(f[7])?))
                            .ok_or_else(invalid)?,
                    )
                };
                let mut hardware = [0; 14];
                for (b, digits) in hardware.iter_mut().zip(f[5].split(|&b| b == b':')) {
                    *b = hex(digits)? as u8
                }
                return Ok(Link {
                    hardware,
                    broadcast: address.and_then(Cidr::broadcast),
                    destination: None,
                    resources: Resources::default(),
                    index: num(f[1])?,
                    flags: hex(f[2])?,
                    kind: num(f[3])?,
                    mtu: num(f[4])?,
                    mac: f[5].to_vec(),
                    address,
                    queue: num(f[8])?,
                });
            }
            return Err(io::Error::from_raw_os_error(19));
        }
        let get = |op| -> Result<[u8; 40]> {
            let mut buf = ifreq(dev)?;
            self.request(op, &mut buf)?;
            Ok(buf)
        };
        let int =
            |op| -> Result<u32> { Ok(u32::from_ne_bytes(get(op)?[16..20].try_into().unwrap())) };
        let hw = get(0x8927)?;
        let mac = hw[18..24]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(":")
            .into_bytes();
        let ip = |v: [u8; 40]| Ip::new(v[20], v[21], v[22], v[23]);
        let address = match get(0x8915) {
            Ok(a) => Some(Cidr::from_netmask(ip(a), ip(get(0x891b)?)).ok_or_else(invalid)?),
            Err(e) if e.raw_os_error() == Some(99) => None,
            Err(e) => return Err(e),
        };
        // A kernel can lack the requests below, and Breenix does.
        let other = |op, spare: Option<Ip>| address.and(get(op).ok().map(ip).or(spare));
        let resources = get(0x8970).map(|v| Resources {
            memory: (
                u64::from_ne_bytes(v[16..24].try_into().unwrap()),
                u64::from_ne_bytes(v[24..32].try_into().unwrap()),
            ),
            base: u16::from_ne_bytes([v[32], v[33]]),
            irq: v[34],
            dma: v[35],
        });
        Ok(Link {
            hardware: hw[18..32].try_into().unwrap(),
            broadcast: other(0x8919, address.and_then(Cidr::broadcast)),
            destination: other(0x8917, None),
            resources: resources.unwrap_or_default(),
            index: int(0x8933)?,
            flags: int(0x8913)? & 65535,
            kind: u16::from_ne_bytes([hw[16], hw[17]]),
            mtu: int(0x8921)?,
            mac,
            address,
            queue: int(0x8942)?,
        })
    }
    /// The names that have an IPv4 address, aliases such as eth0:1 among them.
    /// A list that cannot be read is an error, for a label that is missing from
    /// it would be taken for a free one.
    pub fn addressed(&self) -> Result<Vec<Vec<u8>>> {
        // That table has every interface.
        if self.host_tables {
            return Ok(vec![]);
        }
        let whole = |r: &[u8]| r.split(|&b| b == 0).next().unwrap_or_default().to_vec();
        if let Some(r) = &self.replay {
            if let Some(kernel) = r.kernel.as_ref().filter(|_| r.recorded()) {
                let names = kernel.lock().unwrap().answer(kernel::ADDRESSED, &[0])?;
                if let Ok(errno) = <[u8; 4]>::try_from(&names[..]) {
                    return Err(unlisted(i32::from_le_bytes(errno)));
                }
                return Ok(names.chunks(16).map(whole).collect());
            }
            let rows = lines(&r.links).map(|row| fields(row).collect::<Vec<_>>());
            return Ok(rows
                .filter(|f| f.get(6).is_some_and(|&a| a != b"-"))
                .map(|f| f[0].to_vec())
                .collect());
        }
        live()?;
        let list = match bu_sys::netcfg::addressed() {
            Ok(list) => list,
            Err(e) => {
                let errno = e.raw_os_error().ok_or(e)?;
                kernel::note(kernel::ADDRESSED, &[0], &errno.to_le_bytes())?;
                return Err(unlisted(errno));
            }
        };
        kernel::note(kernel::ADDRESSED, &[0], &list.concat())?;
        Ok(list.iter().map(|r| whole(r)).collect())
    }
    /// Make one request about an interface. What it asks for, or the change
    /// that it makes, is in the ifreq after the name.
    fn request(&self, op: u32, buf: &mut [u8; 40]) -> Result<()> {
        self.exchange(op, buf, |b| bu_sys::netcfg::interface(op, b))
    }
    /// Take the answer from the transcript, or from the kernel through `call`.
    /// The error number of a refusal stands for the answer.
    fn exchange<const N: usize>(
        &self,
        op: u32,
        buf: &mut [u8; N],
        call: impl FnOnce(&mut [u8; N]) -> Result<()>,
    ) -> Result<()> {
        let asked = *buf;
        if let Some(r) = &self.replay {
            let kernel = r.kernel.as_ref().ok_or_else(invalid)?;
            let answer = kernel.lock().unwrap().answer(op, &asked)?;
            if let Ok(errno) = <[u8; 4]>::try_from(&answer[..]) {
                return Err(io::Error::from_raw_os_error(i32::from_le_bytes(errno)));
            }
            *buf = answer.try_into().map_err(|_| invalid())?;
            return Ok(());
        }
        live()?;
        let result = call(buf);
        let answer = match &result {
            Ok(()) => buf.to_vec(),
            Err(e) => e.raw_os_error().unwrap_or(0).to_le_bytes().to_vec(),
        };
        kernel::note(op, &asked, &answer)?;
        result
    }
    /// Replay one request, or make it live through `call`.
    fn send<const N: usize>(
        &mut self,
        op: u32,
        buf: &mut [u8; N],
        call: impl FnOnce(&mut [u8; N]) -> Result<()>,
    ) -> Result<()> {
        if self.replay.as_ref().is_none_or(Replay::recorded) {
            return self.exchange(op, buf, call);
        }
        if let Some(r) = &mut self.replay {
            let mut expected = op.to_le_bytes().to_vec();
            expected.extend((N as u32).to_le_bytes());
            expected.extend_from_slice(buf);
            let rest = r
                .requests
                .strip_prefix(&expected[..])
                .ok_or_else(|| io::Error::other("unexpected network request"))?;
            let errno = i32::from_le_bytes(rest.get(..4).ok_or_else(invalid)?.try_into().unwrap());
            r.requests.drain(..expected.len() + 4);
            if errno != 0 {
                return Err(io::Error::from_raw_os_error(errno));
            }
        }
        Ok(())
    }
    /// Make one request of SIOCETHTOOL about a network port. A transcript has
    /// the name, of 16 bytes, before the record. Its answer is the record, or the
    /// number of an error, with the record behind it if the kernel changed that.
    pub fn port(&mut self, dev: &[u8], record: &mut [u8]) -> Result<()> {
        const SIOCETHTOOL: u32 = 0x8946;
        let mut device = [0; 16];
        device[..existing(dev)?.len()].copy_from_slice(dev);
        let asked = [&device[..], record].concat();
        if let Some(r) = &self.replay {
            let kernel = r.kernel.as_ref().ok_or_else(invalid)?;
            let answer = kernel.lock().unwrap().answer(SIOCETHTOOL, &asked)?;
            if let Ok(errno) = <[u8; 4]>::try_from(&answer[..]) {
                return Err(io::Error::from_raw_os_error(i32::from_le_bytes(errno)));
            }
            if answer.len() == record.len() + 4 {
                let (errno, changed) = answer.split_at(4);
                record.copy_from_slice(changed);
                let errno = i32::from_le_bytes(errno.try_into().unwrap());
                return Err(io::Error::from_raw_os_error(errno));
            }
            let n = answer.len().min(record.len());
            record[..n].copy_from_slice(&answer[..n]);
            return Ok(());
        }
        live()?;
        let result = bu_sys::netcfg::port(&device, record);
        let answer = match &result {
            Ok(()) => record.to_vec(),
            Err(e) => {
                let errno = e.raw_os_error().unwrap_or(0).to_le_bytes();
                let changed = asked[16..] != *record;
                [&errno[..], if changed { &record[..] } else { b"" }].concat()
            }
        };
        kernel::note(SIOCETHTOOL, &asked, &answer)?;
        result
    }
    fn interface(&mut self, op: u32, buf: &mut [u8; 40]) -> Result<()> {
        self.send(op, buf, |b| bu_sys::netcfg::interface(op, b))
    }
    /// The flags of an interface, as its requests carry them.
    pub fn flags(&self, dev: &[u8]) -> Result<u16> {
        if self.replay.as_ref().is_some_and(|r| !r.recorded()) {
            return Ok(self.link(dev)?.flags as u16);
        }
        let mut buf = ifreq(dev)?;
        self.request(0x8913, &mut buf)?;
        Ok(u16::from_ne_bytes([buf[16], buf[17]]))
    }
    pub fn set_flags(&mut self, dev: &[u8], flags: u16) -> Result<()> {
        let mut buf = ifreq(dev)?;
        buf[16..18].copy_from_slice(&flags.to_ne_bytes());
        self.interface(0x8914, &mut buf)
    }
    /// SIOCADDMULTI and SIOCDELMULTI: listen to an address of the link layer,
    /// or stop.
    pub fn set_group(&mut self, dev: &[u8], add: bool, mac: &[u8; 6]) -> Result<()> {
        let mut buf = ifreq(dev)?;
        buf[18..24].copy_from_slice(mac);
        self.interface(if add { 0x8931 } else { 0x8932 }, &mut buf)
    }
    /// SIOCSIFTXQLEN: the most packets that wait to leave.
    pub fn set_queue(&mut self, dev: &[u8], length: u32) -> Result<()> {
        let mut buf = ifreq(dev)?;
        buf[16..20].copy_from_slice(&length.to_ne_bytes());
        self.interface(0x8943, &mut buf)
    }
    /// SIOCSIFHWADDR, for the Ethernet type.
    pub fn set_hardware(&mut self, dev: &[u8], mac: [u8; 6]) -> Result<()> {
        let mut buf = ifreq(dev)?;
        buf[16..18].copy_from_slice(&1u16.to_ne_bytes());
        buf[18..24].copy_from_slice(&mac);
        self.interface(0x8924, &mut buf)
    }
    pub fn rename(&mut self, dev: &[u8], new: &[u8]) -> Result<()> {
        let mut buf = ifreq(dev)?;
        buf[16..16 + name(new)?.len()].copy_from_slice(new);
        self.interface(0x8923, &mut buf)
    }
    /// SIOCSIFBRDADDR.
    pub fn set_broadcast(&mut self, dev: &[u8], ip: Ip) -> Result<()> {
        self.interface(0x891a, &mut addressing(dev, ip)?)
    }
    /// SIOCSIFDSTADDR: the address at the other end of the link.
    pub fn set_destination(&mut self, dev: &[u8], ip: Ip) -> Result<()> {
        self.interface(0x8918, &mut addressing(dev, ip)?)
    }
    /// Add or delete an IPv6 address: ipv6(7)'s in6_ifreq.
    pub fn address6(&mut self, dev: &[u8], add: bool, ip: Ipv6Addr, length: u8) -> Result<()> {
        let index = self.index(dev)?;
        let mut record = [0; bu_sys::netcfg::IN6_IFREQ];
        record[..16].copy_from_slice(&ip.octets());
        record[16..20].copy_from_slice(&u32::from(length).to_ne_bytes());
        record[20..].copy_from_slice(&index.to_ne_bytes());
        let op = if add { 0x8916 } else { 0x8936 };
        self.exchange(op, &mut record, |r| bu_sys::netcfg::address6(add, r))
    }
    pub fn up(&mut self, dev: &[u8], on: bool) -> Result<()> {
        let flags = (self.flags(dev)? & !1) | u16::from(on);
        self.set_flags(dev, flags)
    }
    pub fn mtu(&mut self, dev: &[u8], mtu: u32) -> Result<()> {
        let mut buf = ifreq(dev)?;
        buf[16..20].copy_from_slice(&mtu.to_ne_bytes());
        self.interface(0x8922, &mut buf)
    }
    pub fn set_address(&mut self, dev: &[u8], ip: Ip, mask: Option<Ip>) -> Result<()> {
        self.interface(0x8916, &mut addressing(dev, ip)?)?;
        if let Some(m) = mask {
            self.set_mask(dev, m)?;
        }
        Ok(())
    }
    pub fn set_mask(&mut self, dev: &[u8], mask: Ip) -> Result<()> {
        self.interface(0x891c, &mut addressing(dev, mask)?)
    }
    pub fn dhcp(&mut self, dev: &[u8], renew: bool) -> Result<()> {
        // Breenix's device-private requests must never go to another OS. bu-sys
        // refuses them elsewhere too.
        if !cfg!(target_os = "breenix") && !self.fixture() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.interface(if renew { 0x89f1 } else { 0x89f0 }, &mut ifreq(dev)?)
    }
    /// SIOCSARP.
    pub fn set_neighbor(&mut self, request: &NeighborRequest) -> Result<()> {
        self.send(0x8955, &mut request.record()?, |r| {
            bu_sys::netcfg::neighbor(true, r)
        })
    }
    /// SIOCDARP.
    pub fn delete_neighbor(&mut self, request: &NeighborRequest) -> Result<()> {
        self.send(0x8953, &mut request.record()?, |r| {
            bu_sys::netcfg::neighbor(false, r)
        })
    }
    /// SIOCGIFHWADDR: the hardware type of an interface, and its address.
    pub fn hardware(&self, dev: &[u8]) -> Result<(u16, [u8; 14])> {
        let mut buf = ifreq(existing(dev)?)?;
        self.request(0x8927, &mut buf)?;
        let kind = u16::from_ne_bytes([buf[16], buf[17]]);
        Ok((kind, buf[18..32].try_into().unwrap()))
    }
    pub fn route(
        &mut self,
        add: bool,
        dest: Cidr,
        gateway: Option<Ip>,
        dev: Option<&[u8]>,
        metric: Option<u32>,
    ) -> Result<()> {
        if dest.network() != dest.address()
            || !dest.address().is_ipv4()
            || (add && gateway.is_none() && dev.is_none())
        {
            return Err(invalid());
        }
        let index = dev.map(|d| self.link(d).map(|l| l.index)).transpose()?;
        if self
            .replay
            .as_ref()
            .map_or(cfg!(target_os = "breenix"), |r| r.netlink.is_empty())
        {
            let (IpAddr::V4(to), IpAddr::V4(mask)) = (dest.address(), dest.netmask()) else {
                return Err(invalid());
            };
            let flags = u16::from(dest.prefix_len() == 32) << 2;
            let entry = wire::route_entry(to, mask, gateway, flags, metric)?;
            return self.route_entry(add, entry, dev);
        }
        let req = wire::route(add, dest, gateway, index, metric)?;
        if let Some(r) = &mut self.replay {
            let reply = r
                .netlink
                .strip_prefix(&req[..])
                .ok_or_else(|| io::Error::other("unexpected route request"))?;
            let end = wire::length(reply)?;
            ack(&reply[..end])?;
            r.netlink.drain(..req.len() + end);
            return Ok(());
        }
        live()?;
        let reply = bu_sys::netcfg::rtnetlink(&req)?;
        ack(&reply[..wire::length(&reply)?])
    }
}
impl Net {
    /// SIOCADDRT and SIOCDELRT, for IPv4.
    pub fn route_entry(
        &mut self,
        add: bool,
        mut entry: [u8; 120],
        dev: Option<&[u8]>,
    ) -> Result<()> {
        let op = if add { 0x890b } else { 0x890c };
        let Some(d) = dev else {
            return self.send(op, &mut entry, |e| bu_sys::netcfg::route(add, e, None));
        };
        // bu-sys sets the rtentry's device pointer for a live call, so a
        // record holds zero there and carries the device's name after the
        // rtentry instead.
        let mut record = [0u8; 120 + 16];
        record[..120].copy_from_slice(&entry);
        record[120..120 + name(d)?.len()].copy_from_slice(d);
        self.send(op, &mut record, |_| {
            bu_sys::netcfg::route(add, &mut entry, dev)
        })
    }
    /// The same for IPv6: ipv6(7)'s in6_rtmsg.
    pub fn route6(&mut self, add: bool, route: &Route6) -> Result<()> {
        let mut record = [0; bu_sys::netcfg::IN6_RTMSG];
        record[..16].copy_from_slice(&route.to.octets());
        let gateway = route.gateway.unwrap_or(Ipv6Addr::UNSPECIFIED);
        record[32..48].copy_from_slice(&gateway.octets());
        record[52..54].copy_from_slice(&u16::from(route.length).to_ne_bytes());
        record[56..60].copy_from_slice(&route.metric.to_ne_bytes());
        // Up, through a gateway, and to one host.
        let flags = 1
            | u32::from(route.gateway.is_some()) << 1
            | u32::from(route.length == 128) << 2
            | u32::from(route.flags);
        record[72..76].copy_from_slice(&flags.to_ne_bytes());
        record[76..].copy_from_slice(&route.index.to_ne_bytes());
        let op = if add { 0x890b } else { 0x890c };
        self.send(op, &mut record, |r| bu_sys::netcfg::route6(add, r))
    }
    /// SIOCGIFINDEX.
    pub fn index(&self, dev: &[u8]) -> Result<u32> {
        let mut buf = ifreq(dev)?;
        self.request(0x8933, &mut buf)?;
        Ok(u32::from_ne_bytes([buf[16], buf[17], buf[18], buf[19]]))
    }
}
/// What an entry of the neighbor cache is to be: arp(7).
pub struct NeighborRequest<'a> {
    pub ip: Ip,
    /// The hardware type, and the address.
    pub kind: u16,
    pub hardware: [u8; 14],
    pub flags: u32,
    pub mask: Option<Ip>,
    pub device: Option<&'a [u8]>,
}
impl NeighborRequest<'_> {
    /// A request about an address, with nothing else said.
    pub fn new(ip: Ip, kind: u16) -> Self {
        Self {
            ip,
            kind,
            hardware: [0; 14],
            flags: 0,
            mask: None,
            device: None,
        }
    }
    /// struct arpreq: three socket addresses, the flags after the second, and
    /// the device.
    fn record(&self) -> Result<[u8; bu_sys::netcfg::ARPREQ]> {
        const NETMASK: u32 = 0x20;
        let mut buf = [0; bu_sys::netcfg::ARPREQ];
        buf[..2].copy_from_slice(&2u16.to_ne_bytes());
        buf[4..8].copy_from_slice(&self.ip.octets());
        buf[16..18].copy_from_slice(&self.kind.to_ne_bytes());
        buf[18..32].copy_from_slice(&self.hardware);
        let mut flags = self.flags;
        // The kernel refuses the flag for a mask that leaves one address.
        if let Some(mask) = self.mask.filter(|m| *m != Ip::BROADCAST) {
            flags |= NETMASK;
            buf[36..38].copy_from_slice(&2u16.to_ne_bytes());
            buf[40..44].copy_from_slice(&mask.octets())
        }
        buf[32..36].copy_from_slice(&flags.to_ne_bytes());
        if let Some(d) = self.device {
            buf[52..52 + existing(d)?.len()].copy_from_slice(d)
        }
        Ok(buf)
    }
}
/// No device has a name that is not valid.
fn existing(dev: &[u8]) -> Result<&[u8]> {
    name(dev).map_err(|_| io::Error::from_raw_os_error(19))
}
/// A route to an IPv6 network. No device has the index 0.
pub struct Route6 {
    pub to: Ipv6Addr,
    pub length: u8,
    pub gateway: Option<Ipv6Addr>,
    pub metric: u32,
    pub index: u32,
    /// More flags of route(7), such as RTF_DYNAMIC.
    pub flags: u16,
}
/// Refuse live network work on a host whose kernel takes none of these
/// requests and publishes no proc(5) network tables.
pub(crate) fn live() -> Result<()> {
    if bu_sys::netcfg::supported() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "network configuration is not supported on this host",
        ))
    }
}
impl Replay {
    /// Whether the transcript holds the interface requests too: a fixture that
    /// bcapture filled has no decoded files for them.
    fn recorded(&self) -> bool {
        self.kernel.is_some() && self.links.is_empty() && self.requests.is_empty()
    }
}
/// The kernel's refusal to list the names that have an address.
fn unlisted(errno: i32) -> io::Error {
    refuse(format!("SIOCGIFCONF: {}\n", kernel::strerror(errno)), 1)
}
/// An ifreq that holds an IPv4 address.
fn addressing(dev: &[u8], ip: Ip) -> Result<[u8; 40]> {
    let mut buf = ifreq(dev)?;
    buf[16..18].copy_from_slice(&2u16.to_ne_bytes());
    buf[20..24].copy_from_slice(&ip.octets());
    Ok(buf)
}
fn ifreq(dev: &[u8]) -> Result<[u8; 40]> {
    let mut v = [0; 40];
    v[..name(dev)?.len()].copy_from_slice(dev);
    Ok(v)
}
