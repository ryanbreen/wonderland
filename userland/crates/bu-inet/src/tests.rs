use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

// Use the documentation ranges from RFC 5737 and RFC 3849.
const V4: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 173);
const PREFIX: &str = "2001:db8";

#[test]
fn address_text_uses_the_longest_leftmost_zero_run() {
    let dotted = format!("192.0.2.{}", V4.octets()[3]);
    assert_eq!(parse_ip(dotted.as_bytes()), Some(IpAddr::V4(V4)));
    for (input, canonical) in [
        ("0000:0000:0:0:0:0", "::"),
        ("0:0:FF:0:0:1", "::ff:0:0:1"),
        ("0:0:F:0:0:0", ":0:0:f::"),
        ("A::B:C:D:E", ":a:0:b:c:d:e"),
    ] {
        let text = format!("2001:0DB8:{input}");
        let ip = parse_ip(text.as_bytes()).unwrap();
        assert_eq!(ip.to_string(), format!("{PREFIX}{canonical}"));
    }
    let mixed = format!("::FFFF:{V4}");
    let mapped = parse_ip(mixed.as_bytes()).unwrap();
    assert_eq!(mapped, IpAddr::V6(V4.to_ipv6_mapped()));
    assert_eq!(mapped.to_string(), format!("::ffff:{V4}"));
}

#[test]
fn cidr_preserves_host_bits_and_checks_dotted_masks() {
    let text = format!("{V4}/27");
    let cidr = Cidr::parse(text.as_bytes()).unwrap();
    assert_eq!(cidr.to_string(), text);
    assert_eq!(cidr.address(), IpAddr::V4(V4));
    assert_eq!(cidr.prefix_len(), 27);
    assert_eq!(cidr.network(), IpAddr::from([192, 0, 2, 160]));
    assert_eq!(cidr.broadcast(), Some(Ipv4Addr::new(192, 0, 2, 191)));
    let mask = Ipv4Addr::new(255, 255, 255, 224);
    assert_eq!(cidr.netmask(), IpAddr::V4(mask));
    assert_eq!(Cidr::from_netmask(V4, mask), Some(cidr));
    assert!(Cidr::from_netmask(V4, Ipv4Addr::new(255, 0, 255, 0)).is_none());
}

#[test]
fn ipv6_prefix_can_split_a_hextet() {
    let cidr = Cidr::parse(format!("{PREFIX}:abcd:123f::1/60").as_bytes()).unwrap();
    let network = Ipv6Addr::new(0x2001, 0xdb8, 0xabcd, 0x1230, 0, 0, 0, 0);
    assert_eq!(cidr.network(), IpAddr::V6(network));
    assert_eq!(cidr.broadcast(), None);
    assert_eq!(cidr.to_string(), format!("{PREFIX}:abcd:123f::1/60"));
}

#[test]
fn zero_and_full_width_prefixes() {
    for (ip, width, zero) in [
        (IpAddr::V4(V4), 32, IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        (
            IpAddr::V6(V4.to_ipv6_mapped()),
            128,
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        ),
    ] {
        let all = Cidr::new(ip, 0).unwrap();
        assert_eq!(all.network(), zero);
        assert_eq!(all.netmask(), zero);
        assert_eq!(Cidr::new(ip, width).unwrap().network(), ip);
        assert!(Cidr::new(ip, width + 1).is_none());
    }
    for (bits, last) in [(0, Ipv4Addr::BROADCAST), (31, V4), (32, V4)] {
        let cidr = Cidr::new(V4.into(), bits).unwrap();
        assert_eq!(cidr.broadcast(), Some(last));
    }
}

#[test]
fn numeric_socket_addresses_round_trip() {
    let ip = V4.to_ipv6_mapped();
    for (text, expected) in [
        (format!("{V4}:0"), SocketAddr::new(V4.into(), 0)),
        (format!("[{ip}]:65535"), SocketAddr::new(ip.into(), 65535)),
    ] {
        let socket = parse_socket(text.as_bytes()).unwrap();
        assert_eq!(socket, expected);
        assert_eq!(socket.to_string(), text);
    }
    let port = [0x12, 0x34];
    assert_eq!(
        socket_from_octets(&V4.octets(), port),
        Some(SocketAddr::new(V4.into(), 0x1234))
    );
    assert_eq!(
        socket_from_octets(&ip.octets(), port),
        Some(SocketAddr::new(ip.into(), 0x1234))
    );
    assert!(socket_from_octets(&[0; 5], port).is_none());
    assert!(parse_socket(format!("{ip}:80").as_bytes()).is_none());
    assert!(parse_socket(format!("{V4}:65536").as_bytes()).is_none());
}

#[test]
fn a_numeric_address_can_name_its_interface() {
    let found = |text: &str| numeric(text.as_bytes(), 53).map(|a| a.to_string());
    assert_eq!(found(&V4.to_string()), Some(format!("{V4}:53")));
    assert_eq!(found("::1"), Some("[::1]:53".into()));
    assert_eq!(found("fe80::1%3"), Some("[fe80::1%3]:53".into()));
    for bad in [
        "fe80::1%",
        "fe80::1%no such one",
        "%3",
        "name%3",
        "127.0.0.1%3",
    ] {
        assert_eq!(found(bad), None, "{bad}");
    }
    let loopback = ["lo", "lo0"].map(|name| found(&format!("fe80::1%{name}")));
    assert!(loopback
        .iter()
        .flatten()
        .any(|a| a.starts_with("[fe80::1%")));
}

/// As Debian's C library reads a hosts file for a program that wants IPv4 alone.
#[test]
fn a_line_of_the_hosts_file_for_ipv4() {
    let four = |ip: &str| super::endpoint::four(ip.parse().unwrap()).to_string();
    assert_eq!(four("127.0.0.2"), "127.0.0.2");
    assert_eq!(four("::1"), "127.0.0.1");
    assert_eq!(four("::ffff:192.0.2.1"), "192.0.2.1");
    assert_eq!(four("2001:db8::1"), "2001:db8::1");
}

#[test]
fn a_family_leaves_only_its_own_addresses() {
    let found = |host: &str, family| match endpoints_of(host.as_bytes(), 1, family) {
        Ok(found) => found.iter().map(|a| a.to_string()).collect(),
        Err(error) => vec![lookup_reason(&error).to_string()],
    };
    let other = ["Address family for hostname not supported"];
    assert_eq!(found("127.0.0.1", Family::V4), ["127.0.0.1:1"]);
    assert_eq!(found("127.0.0.1", Family::V6), other);
    assert_eq!(found("::1", Family::V4), other);
    assert_eq!(found("::1", Family::First4), ["[::1]:1"]);
    // The hosts file has this one, often with IPv4 on the first line.
    assert_eq!(found("localhost", Family::V4), ["127.0.0.1:1"]);
    let both = found("localhost", Family::Any);
    assert!(both.len() == 1 || both[0] == "[::1]:1", "{both:?}");
}

#[test]
fn rejects_malformed_addresses_and_prefixes_without_lossy_decoding() {
    for input in [
        b"1.2.3".as_slice(),
        b"256.0.0.0",
        b"01.2.3.4",
        b"1::2::3",
        b"::\xff",
        b"1:2:3:4:5:6:7:8:9",
    ] {
        assert!(parse_ip(input).is_none(), "{input:?}");
    }
    for suffix in ["", "/", "/+2", "/-1", "/33", "/256", "/2/3", "/1 "] {
        assert!(
            Cidr::parse(format!("{V4}{suffix}").as_bytes()).is_none(),
            "{suffix}"
        );
    }
    assert!(Cidr::parse(format!("{PREFIX}::/129").as_bytes()).is_none());
}

#[test]
fn addresses_parse_as_inet_aton_parses_them() {
    assert_eq!(inet_aton(b"127.1"), Some(Ipv4Addr::new(127, 0, 0, 1)));
    assert_eq!(inet_aton(b"127.1.258"), Some(Ipv4Addr::new(127, 1, 1, 2)));
    assert_eq!(
        inet_aton(b"0x7F.010.0.1"),
        Some(Ipv4Addr::new(127, 8, 0, 1))
    );
    assert_eq!(inet_aton(b"127.0.0.256"), None);
    assert_eq!(inet_aton(b"127.0.0.1.5"), None);
    for bad in [
        "", "host", "0x", "0X", "1.0x", "0x.1", "0x+1", "+1", "1.", ".1", "1..2", "08",
    ] {
        assert_eq!(inet_aton(bad.as_bytes()), None, "{bad}");
    }
}
