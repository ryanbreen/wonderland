//! What FreeBSD's kernel tells of the network, as the tables of proc_pid_net(5): the interfaces,
//! the routes of route(4), and the counters that Linux has too. The rest is refused.
use super::*;
use std::net::{IpAddr, Ipv6Addr};

/// The flags of a route in route(4), and those of the same meaning on Linux.
const FLAGS: [(u32, u32); 7] = [
    (0x1, 0x1),
    (0x2, 0x2),
    (0x4, 0x4),
    // Rejected, or dropped without a word.
    (0x8, 0x200),
    (0x1000, 0x200),
    (0x10, 0x10),
    (0x20, 0x20),
];

pub(crate) fn table(file: &str) -> Result<Vec<u8>> {
    match file {
        "dev" => devices(),
        "route" => routes(false),
        "ipv6_route" => routes(true),
        "snmp" => counters(),
        // The counters that Linux alone has.
        "netstat" | "sctp/snmp" => Err(io::ErrorKind::NotFound.into()),
        _ => Err(crate::control::live().err().unwrap_or_else(invalid)),
    }
}

/// An interface without its addresses, which only the long form shows.
pub(crate) fn link(dev: &[u8]) -> Result<Link> {
    let all = bu_sys::interface_traffic()?;
    let found = all.into_iter().find(|i| i.name == dev);
    let i = found.ok_or_else(|| io::Error::from_raw_os_error(19))?;
    // The two systems share the first bits, but for these.
    let mut flags = i.flags & 0x3df;
    if i.flags & 0x8000 != 0 {
        flags |= 0x1000
    }
    Ok(Link {
        hardware: [0; 14],
        broadcast: None,
        destination: None,
        resources: Resources::default(),
        index: i.index,
        flags,
        kind: 0,
        mtu: i.mtu,
        mac: vec![],
        address: None,
        queue: 0,
    })
}

fn devices() -> Result<Vec<u8>> {
    let mut out = String::from("Inter-|\n face |\n").into_bytes();
    for i in bu_sys::interface_traffic()? {
        let [[bytes, packets, errors, drops], [sent, sent_packets, failed, sent_drops]] = i.moved;
        out.extend_from_slice(&i.name);
        out.extend_from_slice(
            format!(
                ": {bytes} {packets} {errors} {drops} 0 0 0 {} {sent} {sent_packets} {failed} {sent_drops} 0 {} 0 0\n",
                i.multicast, i.collisions
            )
            .as_bytes(),
        );
    }
    Ok(out)
}

/// One route of a dump.
#[derive(Debug, PartialEq)]
struct Entry {
    index: u32,
    flags: u32,
    mtu: u32,
    to: IpAddr,
    length: u32,
    /// None for a route to the wire itself.
    gateway: Option<IpAddr>,
}
/// The messages of route(4): struct rt_msghdr, and then the addresses whose bits it has.
fn entries(mut data: &[u8], six: bool) -> Result<Vec<Entry>> {
    const HEADER: usize = 152;
    const VERSION: u8 = 5;
    let mut out = vec![];
    while !data.is_empty() {
        let int = |at: usize| -> Result<u32> {
            let word = data.get(at..at + 4).ok_or_else(invalid)?;
            Ok(u32::from_ne_bytes(word.try_into().unwrap()))
        };
        let short = |at: usize| Ok::<_, io::Error>(int(at)?.to_ne_bytes()[..2].try_into().unwrap());
        let length = usize::from(u16::from_ne_bytes(short(0)?));
        if length < HEADER || length > data.len() || data[2] != VERSION {
            return Err(invalid());
        }
        let (index, flags, has) = (u16::from_ne_bytes(short(4)?), int(8)?, int(12)?);
        let mtu = u64::from_ne_bytes(data[48..56].try_into().unwrap()) as u32;
        // The destination, the gateway, and the mask are the first three of them.
        let mut rest = &data[HEADER..length];
        let mut found = [None; 3];
        for (bit, place) in found.iter_mut().enumerate() {
            if has & 1 << bit == 0 {
                continue;
            }
            let size = usize::from(*rest.first().ok_or_else(invalid)?);
            *place = Some(rest.get(..size).ok_or_else(invalid)?);
            // Each takes whole words of 8 bytes, and an empty one takes one word.
            let whole = size.max(1).next_multiple_of(8);
            rest = rest.get(whole..).ok_or_else(invalid)?;
        }
        data = &data[length..];
        let [to, gateway, mask] = found;
        let to = address(to.ok_or_else(invalid)?, six).ok_or_else(invalid)?;
        let whole = if six { 128 } else { 32 };
        let length = match mask {
            Some(mask) => match address(mask, six) {
                Some(IpAddr::V4(ip)) => u32::from(ip).leading_ones(),
                Some(IpAddr::V6(ip)) => u128::from(ip).leading_ones(),
                None => 0,
            },
            None => whole,
        };
        out.push(Entry {
            index: index.into(),
            flags,
            mtu,
            to,
            length,
            gateway: gateway.and_then(|g| match g.get(1) {
                // That of a link, which has no address of this family.
                Some(&LINK) => None,
                _ => address(g, six),
            }),
        });
    }
    Ok(out)
}
const LINK: u8 = 18;
/// The address of a sockaddr_in or a sockaddr_in6, whose last zeros may be missing.
fn address(raw: &[u8], six: bool) -> Option<IpAddr> {
    fn part<const N: usize>(raw: &[u8], at: usize) -> [u8; N] {
        std::array::from_fn(|i| raw.get(at + i).copied().unwrap_or(0))
    }
    match raw.get(1).copied() {
        None => None,
        Some(LINK) => None,
        Some(_) if six => Some(IpAddr::V6(Ipv6Addr::from(part::<16>(raw, 8)))),
        Some(_) => Some(IpAddr::V4(Ip::from(part::<4>(raw, 4)))),
    }
}

fn routes(six: bool) -> Result<Vec<u8>> {
    let names = bu_sys::interface_traffic()?;
    let mut out = match six {
        true => vec![],
        false => b"Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n".to_vec(),
    };
    for e in entries(&bu_sys::route_table(six)?, six)? {
        let Some(link) = names.iter().find(|i| i.index == e.index) else {
            continue;
        };
        let given = FLAGS.iter().filter(|(own, _)| e.flags & own != 0);
        let flags = given.fold(0, |all, (_, bit)| all | bit);
        out.extend_from_slice(&if six {
            let hex = |ip: Option<IpAddr>| match ip {
                Some(IpAddr::V6(ip)) => format!("{:032x}", u128::from(ip)),
                _ => "0".repeat(32),
            };
            let (to, gateway) = (hex(Some(e.to)), hex(e.gateway));
            let none = "0".repeat(32);
            let mut row =
                format!("{to} {:02x} {none} 00 {gateway} 00000000 00000000 00000000 {flags:08x} ", e.length)
                    .into_bytes();
            row.extend_from_slice(&link.name);
            row
        } else {
            let hex = |ip: Option<IpAddr>| match ip {
                Some(IpAddr::V4(ip)) => format!("{:08X}", u32::from_ne_bytes(ip.octets())),
                _ => "00000000".into(),
            };
            let mask = u32::MAX.checked_shl(32 - e.length).unwrap_or(0);
            let (to, gateway) = (hex(Some(e.to)), hex(e.gateway));
            let mask = hex(Some(IpAddr::V4(Ip::from(mask))));
            let mut row = link.name.clone();
            row.extend_from_slice(
                format!("\t{to}\t{gateway}\t{flags:04X}\t0\t0\t0\t{mask}\t{}\t0\t0", e.mtu).as_bytes(),
            );
            row
        });
        out.push(b'\n');
    }
    Ok(out)
}

/// The counters that both systems keep. Where FreeBSD has no number for one of Linux's, its name
/// is left out, and nothing is shown for it.
fn counters() -> Result<Vec<u8>> {
    let words = |name| -> Result<Vec<u64>> {
        let raw = bu_sys::network_counters(name)?;
        let word = |b: &[u8]| u64::from_ne_bytes(b.try_into().unwrap());
        Ok(raw.chunks_exact(8).map(word).collect())
    };
    let at = |list: &[u64], place: usize| list.get(place).copied().ok_or_else(invalid);
    let ip = words("net.inet.ip.stats")?;
    let icmp = words("net.inet.icmp.stats")?;
    let tcp = words("net.inet.tcp.stats")?;
    let udp = words("net.inet.udp.stats")?;
    let states = words("net.inet.tcp.states")?;
    // Counts of the messages of each type, from 0 to 40, those sent and those received.
    let (sent, received) = (icmp.get(3..44), icmp.get(49..90));
    let (sent, received) = (sent.ok_or_else(invalid)?, received.ok_or_else(invalid)?);
    let lost = at(&udp, 2)? + at(&udp, 7)?;
    let tables: [(&str, Vec<(&str, u64)>); 4] = [
        (
            "Ip",
            vec![
                ("InReceives", at(&ip, 0)?),
                ("InDelivers", at(&ip, 14)?),
                ("OutRequests", at(&ip, 15)?),
                ("ReasmReqds", at(&ip, 6)?),
                ("ReasmOKs", at(&ip, 17)?),
                ("FragOKs", at(&ip, 18)?),
                ("FragFails", at(&ip, 20)?),
                ("FragCreates", at(&ip, 19)?),
            ],
        ),
        (
            "Icmp",
            vec![
                ("InMsgs", received.iter().sum()),
                ("InDestUnreachs", received[3]),
                ("InTimeExcds", received[11]),
                ("InParmProbs", received[12]),
                ("InSrcQuenchs", received[4]),
                ("InRedirects", received[5]),
                ("InEchos", received[8]),
                ("InEchoReps", received[0]),
                ("InTimestamps", received[13]),
                ("InTimestampReps", received[14]),
                ("OutMsgs", sent.iter().sum()),
                ("OutDestUnreachs", sent[3]),
                ("OutTimeExcds", sent[11]),
                ("OutParmProbs", sent[12]),
                ("OutSrcQuenchs", sent[4]),
                ("OutRedirects", sent[5]),
                ("OutEchos", sent[8]),
                ("OutEchoReps", sent[0]),
                ("OutTimestamps", sent[13]),
                ("OutTimestampReps", sent[14]),
            ],
        ),
        (
            "Tcp",
            vec![
                ("ActiveOpens", at(&tcp, 0)?),
                ("PassiveOpens", at(&tcp, 1)?),
                ("AttemptFails", at(&tcp, 4)?),
                // Established, and closed by the other side alone.
                ("CurrEstab", at(&states, 4)? + at(&states, 5)?),
                ("InSegs", at(&tcp, 28)?),
                ("OutSegs", at(&tcp, 17)?),
                ("RetransSegs", at(&tcp, 20)?),
            ],
        ),
        (
            "Udp",
            vec![
                ("InDatagrams", at(&udp, 0)?.saturating_sub(at(&udp, 5)? + lost)),
                ("NoPorts", at(&udp, 5)?),
                ("InErrors", lost),
                ("OutDatagrams", at(&udp, 10)?),
                ("RcvbufErrors", at(&udp, 7)?),
            ],
        ),
    ];
    let mut out = String::new();
    for (protocol, list) in tables {
        let line = |words: Vec<String>| format!("{protocol}: {}\n", words.join(" "));
        out.push_str(&line(list.iter().map(|(name, _)| name.to_string()).collect()));
        out.push_str(&line(list.iter().map(|(_, value)| value.to_string()).collect()));
    }
    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One message as the kernel of FreeBSD 15.2 writes it.
    fn message(index: u16, flags: u32, has: u32, addresses: &[&[u8]]) -> Vec<u8> {
        let mut m = vec![0; 152];
        m[2..4].copy_from_slice(&[5, 4]);
        m[4..6].copy_from_slice(&index.to_ne_bytes());
        m[8..12].copy_from_slice(&flags.to_ne_bytes());
        m[12..16].copy_from_slice(&has.to_ne_bytes());
        m[48..56].copy_from_slice(&1500u64.to_ne_bytes());
        for a in addresses {
            m.extend_from_slice(a);
            m.resize(m.len().next_multiple_of(8), 0);
        }
        let length = m.len() as u16;
        m[..2].copy_from_slice(&length.to_ne_bytes());
        m
    }

    #[test]
    fn a_dump_is_read_and_a_cut_one_is_refused() {
        let v4 = |ip: [u8; 4]| [&[16, 2, 0, 0][..], &ip, &[0; 8]].concat();
        let link = [16, LINK, 1, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut dump = message(1, 3, 7, &[&v4([0; 4]), &v4([192, 0, 2, 2]), &v4([0; 4])]);
        dump.extend(message(1, 1, 7, &[&v4([192, 0, 2, 0]), &link, &v4([255, 255, 255, 0])]));
        dump.extend(message(2, 5, 3, &[&v4([127, 0, 0, 1]), &link]));
        let found = entries(&dump, false).unwrap();
        let short: Vec<_> = found
            .iter()
            .map(|e| (e.index, e.to.to_string(), e.length, e.gateway.map(|g| g.to_string())))
            .collect();
        assert_eq!(
            short,
            [
                (1, "0.0.0.0".into(), 0, Some("192.0.2.2".into())),
                (1, "192.0.2.0".into(), 24, None),
                (2, "127.0.0.1".into(), 32, None),
            ]
        );
        for end in 1..dump.len() {
            // A cut at the end of a message leaves whole ones.
            let whole = [208 - 8, 208].contains(&end);
            let cut = entries(&dump[..end], false);
            assert!(cut.is_err() || whole || cut.unwrap().len() < 3, "{end}");
        }
        let v6 = |ip: Ipv6Addr| [&[28, 28, 0, 0, 0, 0, 0, 0][..], &ip.octets(), &[0; 4]].concat();
        let (to, mask) = (v6("2001:db8::".parse().unwrap()), v6("ffff:ffff::".parse().unwrap()));
        let six = entries(&message(1, 1, 7, &[&to, &link, &mask]), true).unwrap();
        assert_eq!((six[0].to.to_string(), six[0].length), ("2001:db8::".into(), 32));
    }
}
