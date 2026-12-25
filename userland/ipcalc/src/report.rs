//! The fields of one network, in the three ways to show them.
use crate::space;
use bu_inet::{presentation, Cidr};
use std::{
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

/// 2 to a power of up to 128.
pub fn power(n: u8) -> String {
    match 1u128.checked_shl(n.into()) {
        Some(value) => value.to_string(),
        None => "340282366920938463463374607431768211456".into(),
    }
}
/// How many hosts a network can have. An IPv4 one has two other addresses,
/// unless it is a link between two hosts (RFC 3021) or a host.
pub fn hosts(net: Cidr) -> String {
    match (net.address(), net.prefix_len()) {
        (IpAddr::V4(_), 0) => u32::MAX.to_string(),
        (IpAddr::V4(_), bits @ 1..=30) => ((1u64 << (32 - bits)) - 2).to_string(),
        (IpAddr::V4(_), bits) => power(32 - bits),
        (IpAddr::V6(_), bits) => power(128 - bits),
    }
}

/// The name of a network in the reverse DNS (RFC 1035 and RFC 3596). An IPv4
/// one between two bytes has the range of the first number (RFC 2317). There
/// is none for less than a byte of IPv4, or between two digits of IPv6.
pub fn reverse_dns(net: Cidr) -> Option<String> {
    let bits = net.prefix_len();
    match net.network() {
        IpAddr::V4(start) => {
            let whole = usize::from(bits / 8);
            let bytes = start.octets();
            let mut name = String::new();
            if whole == 0 {
                return None;
            }
            if bits % 8 != 0 {
                let last = bytes[whole] | 0xff >> (bits % 8);
                name = format!("{}-{last}.", bytes[whole]);
            }
            for byte in bytes[..whole].iter().rev() {
                name += &format!("{byte}.");
            }
            Some(name + "in-addr.arpa.")
        }
        IpAddr::V6(start) if bits.is_multiple_of(4) => {
            let digits = start.to_bits() >> (128 - u32::from(bits)).min(127);
            let digits = (0..bits / 4).map(|at| digits >> (4 * at) & 15);
            let name: String = digits.map(|digit| format!("{digit:x}.")).collect();
            Some(name + "ip6.arpa.")
        }
        IpAddr::V6(_) => None,
    }
}

pub struct Report {
    pub net: Cidr,
    /// The name of the address, if it was asked for.
    pub host: Option<String>,
    /// All that there is, and not only what most want to know.
    pub all: bool,
}
impl Report {
    fn single(&self) -> bool {
        let width = if self.net.address().is_ipv4() {
            32
        } else {
            128
        };
        self.net.prefix_len() == width
    }
    /// Whether the address is one in the network, and not that of the network.
    fn has_address(&self) -> bool {
        self.single() || self.net.address() != self.net.network()
    }
    fn full(&self, ip: IpAddr) -> Option<String> {
        match ip {
            IpAddr::V4(_) => None,
            IpAddr::V6(ip) => Some(ip.segments().map(|part| format!("{part:04x}")).join(":")),
        }
    }
    /// The one of a link between two hosts is that of all networks.
    fn broadcast(&self) -> Option<Ipv4Addr> {
        let high = self.net.broadcast()?;
        Some(if self.net.prefix_len() == 31 {
            Ipv4Addr::BROADCAST
        } else {
            high
        })
    }
    /// The lowest and the highest address that a host can have.
    fn ends(&self) -> (IpAddr, IpAddr) {
        match self.net.network() {
            IpAddr::V4(low) => {
                let high = self.net.broadcast().unwrap_or(low);
                let other = u32::from(self.net.prefix_len() < 31);
                let ends = [low.to_bits() + other, high.to_bits() - other];
                let [low, high] = ends.map(|bits| Ipv4Addr::from_bits(bits).into());
                (low, high)
            }
            IpAddr::V6(low) => {
                let rest = u128::MAX.checked_shr(self.net.prefix_len().into());
                let high = low.to_bits() | rest.unwrap_or(0);
                (low.into(), Ipv6Addr::from_bits(high).into())
            }
        }
    }
    fn class(&self) -> Option<String> {
        match self.net.network() {
            IpAddr::V4(ip) => Some(format!("Class {}", space::class(ip).0)),
            IpAddr::V6(_) => None,
        }
    }
    /// The value of the option with this name, if the network has one.
    pub fn field(&self, option: &str) -> Option<String> {
        Some(match option {
            "address" => presentation(self.net.address()),
            "netmask" => presentation(self.net.netmask()),
            "prefix" => self.net.prefix_len().to_string(),
            "broadcast" => self.broadcast()?.to_string(),
            "network" => presentation(self.net.network()),
            "reverse-dns" => reverse_dns(self.net)?,
            "minaddr" => presentation(self.ends().0),
            "maxaddr" => presentation(self.ends().1),
            "addrspace" => space::space(self.net).to_string(),
            "addresses" => hosts(self.net),
            "hostname" => self.host.clone()?,
            _ => return None,
        })
    }
    /// A line for each field, with a label.
    pub fn labels(&self, out: &mut impl Write) -> io::Result<()> {
        let mut line = |label: &str, value: Option<String>| match value {
            Some(value) => writeln!(out, "{label}:\t{value}"),
            None => Ok(()),
        };
        let bits = self.net.prefix_len();
        if self.has_address() {
            line("Full Address", self.full(self.net.address()))?;
            line("Address", self.field("address"))?;
        }
        let single = self.single();
        if single {
            line("Hostname", self.host.clone())?;
        } else {
            let sized = |ip: String| format!("{ip}/{bits}");
            line("Full Network", self.full(self.net.network()).map(sized))?;
            line("Network", self.field("network").map(sized))?;
            let mask = self.field("netmask").map(|mask| format!("{mask} = {bits}"));
            line("Netmask", mask)?;
            line("Broadcast", self.field("broadcast"))?;
        }
        if self.all {
            line("Reverse DNS", self.field("reverse-dns"))?;
        }
        let gap = if single { "" } else { "\n" };
        line(&format!("{gap}Address space"), self.field("addrspace"))?;
        if self.all {
            line("Address class", self.class())?;
        }
        if single {
            return Ok(());
        }
        line("HostMin", self.field("minaddr"))?;
        line("HostMax", self.field("maxaddr"))?;
        let mut hosts = hosts(self.net);
        let free = 128 - bits;
        if self.net.address().is_ipv6() && free > 16 {
            hosts = format!("2^({free}) = {hosts}");
        }
        line("Hosts/Net", Some(hosts))
    }
    pub fn json(&self, out: &mut impl Write) -> io::Result<()> {
        let of_address = |value| self.has_address().then_some(value).flatten();
        let detail = |value| self.all.then_some(value).flatten();
        let host = self.host.clone().filter(|_| self.single());
        let fields = [
            ("FULLADDRESS", of_address(self.full(self.net.address()))),
            ("ADDRESS", of_address(self.field("address"))),
            ("HOSTNAME", host),
            ("FULLNETWORK", self.full(self.net.network())),
            ("NETWORK", self.field("network")),
            ("NETMASK", self.field("netmask")),
            ("PREFIX", self.field("prefix")),
            ("BROADCAST", self.field("broadcast")),
            ("REVERSEDNS", detail(self.field("reverse-dns"))),
            ("ADDRSPACE", self.field("addrspace")),
            ("ADDRCLASS", detail(self.class())),
            ("MINADDR", self.field("minaddr")),
            ("MAXADDR", self.field("maxaddr")),
            ("ADDRESSES", self.field("addresses")),
        ];
        let mut start = "{\n";
        for (key, value) in fields {
            // No value has a character that JSON would quote.
            if let Some(value) = value {
                write!(out, "{start}  \"{key}\":\"{value}\"")?;
                start = ",\n";
            }
        }
        writeln!(out, "\n}}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The reference gives 76-255 for the /31, and crashes where there is no
    // name.
    #[test]
    fn reverse_names_stay_in_the_network() {
        for (net, wanted) in [
            ("172.21.93.77/31", Some("76-77.93.21.172.in-addr.arpa.")),
            ("172.21.93.77/7", None),
            ("2001:db8::/31", None),
            ("::/0", Some("ip6.arpa.")),
        ] {
            let name = reverse_dns(Cidr::parse(net.as_bytes()).unwrap());
            assert_eq!(name.as_deref(), wanted, "{net}");
        }
    }
}
