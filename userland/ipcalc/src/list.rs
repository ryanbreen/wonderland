//! Lists of networks: the parts of one, and those that a range is made of.
use crate::report::{hosts, power};
use bu_inet::{presentation, Cidr};
use std::{
    io::{self, Write},
    net::IpAddr,
};

/// How a list looks.
#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    Labels,
    Bare,
    Json,
}
/// Print the lines of a list. `more` has what comes after it.
fn show(
    out: &mut impl Write,
    style: Style,
    (key, title): (&str, &str),
    mut networks: impl Iterator<Item = Cidr>,
    more: &[(&str, &str, String)],
) -> io::Result<()> {
    let text = |net: Cidr| format!("{}/{}", presentation(net.address()), net.prefix_len());
    match style {
        Style::Bare => networks.try_for_each(|net| writeln!(out, "{}", text(net))),
        Style::Labels => {
            writeln!(out, "[{title}]")?;
            networks.try_for_each(|net| writeln!(out, "Network:\t{}", text(net)))?;
            if !more.is_empty() {
                writeln!(out)?;
            }
            more.iter()
                .try_for_each(|(_, label, value)| writeln!(out, "{label}\t{value}"))
        }
        Style::Json => {
            write!(out, "{{\n  \"{key}\":[")?;
            let mut comma = "";
            networks.try_for_each(|net| {
                write!(out, "{comma}\n    \"{}\"", text(net))?;
                comma = ",";
                Ok::<_, io::Error>(())
            })?;
            write!(out, "]")?;
            for (key, _, value) in more {
                write!(out, ",\n  \"{key}\":\"{value}\"")?;
            }
            writeln!(out, "\n}}")
        }
    }
}

/// The networks of `bits` in a network, which is not smaller than one.
pub fn split(out: &mut impl Write, net: Cidr, bits: u8, style: Style) -> io::Result<()> {
    let (first, width) = number(net.network());
    let last = first | ones(width - net.prefix_len());
    let mut next = Some(first);
    let networks = std::iter::from_fn(|| {
        let start = next?;
        // The last one can end where the numbers do.
        let end = start | ones(width - bits);
        next = (end != last).then(|| end + 1);
        Cidr::new(address(start, width), bits)
    });
    let part = Cidr::new(net.network(), bits).expect("a length that fits");
    let more = [
        ("NETS", "Total:  ", power(bits - net.prefix_len())),
        ("ADDRESSES", "Hosts/Net:", hosts(part)),
    ];
    show(
        out,
        style,
        ("SPLITNETWORK", "Split networks"),
        networks,
        &more,
    )
}

/// The fewest networks that hold just the addresses from `first` to `last`,
/// which is not a smaller one, and of the same kind.
pub fn deaggregate(
    out: &mut impl Write,
    first: IpAddr,
    last: IpAddr,
    style: Style,
) -> io::Result<()> {
    let ((first, width), (last, _)) = (number(first), number(last));
    let mut next = Some(first);
    let networks = std::iter::from_fn(|| {
        let start = next?;
        let free = (start.trailing_zeros() as u8).min(width);
        // The largest network that starts here and does not go too far.
        let size = (0..=free).rev().find(|n| start | ones(*n) <= last)?;
        let end = start | ones(size);
        next = (end != last).then(|| end + 1);
        Cidr::new(address(start, width), width - size)
    });
    show(
        out,
        style,
        ("DEAGGREGATEDNETWORK", "Deaggregated networks"),
        networks,
        &[],
    )
}

fn number(ip: IpAddr) -> (u128, u8) {
    match ip {
        IpAddr::V4(ip) => (ip.to_bits().into(), 32),
        IpAddr::V6(ip) => (ip.to_bits(), 128),
    }
}
fn address(bits: u128, width: u8) -> IpAddr {
    if width == 32 {
        std::net::Ipv4Addr::from_bits(bits as u32).into()
    } else {
        std::net::Ipv6Addr::from_bits(bits).into()
    }
}
/// A number whose last `count` bits are 1.
fn ones(count: u8) -> u128 {
    u128::MAX.checked_shr(128 - u32::from(count)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(first: &str, last: &str) -> String {
        let mut out = Vec::new();
        let ends = [first, last].map(|text| text.parse().unwrap());
        deaggregate(&mut out, ends[0], ends[1], Style::Bare).unwrap();
        String::from_utf8(out).unwrap()
    }

    // The reference does not end for a range up to the last IPv4 address, and
    // aborts for the large ones of IPv6.
    #[test]
    fn a_range_can_end_at_the_last_address() {
        assert_eq!(range("0.0.0.0", "255.255.255.255"), "0.0.0.0/0\n");
        assert_eq!(
            range("255.255.255.253", "255.255.255.255"),
            "255.255.255.253/32\n255.255.255.254/31\n"
        );
        let end = "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff";
        assert_eq!(range("::", end), "::/0\n");
        assert_eq!(range("8000::", end), "8000::/1\n");
        assert_eq!(range("::1", end).lines().count(), 128);
    }

    #[test]
    fn all_of_ipv6_has_two_halves() {
        let mut out = Vec::new();
        let net = Cidr::parse(b"::/0").unwrap();
        split(&mut out, net, 1, Style::Labels).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "[Split networks]\nNetwork:\t::/1\nNetwork:\t8000::/1\n\nTotal:  \t2\n\
             Hosts/Net:\t170141183460469231731687303715884105728\n"
        );
    }
}
