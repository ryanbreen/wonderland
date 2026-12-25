//! The multicast addresses that interfaces listen to, from the kernel's
//! tables in proc(5): /proc/net/dev_mcast, /proc/net/igmp, and
//! /proc/net/igmp6. A line that is not one of a table's is passed over.
use crate::{fields, lines};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};

/// One address, in text.
#[derive(Debug, PartialEq, Eq)]
pub struct Group {
    /// `link`, `inet`, or `inet6`.
    pub family: &'static str,
    pub address: String,
    pub users: u32,
    /// Whether someone set it by hand.
    pub fixed: bool,
}
/// The groups of each interface, by its index and name, in table order.
pub type Groups = BTreeMap<(u32, Vec<u8>), Vec<Group>>;
/// A reader of one of the tables.
pub type Table = fn(&[u8], &mut Groups);
/// Each table's file under /proc/net, with its family and its reader.
pub const TABLES: [(&str, &str, Table); 3] = [
    ("link", "dev_mcast", link),
    ("inet", "igmp", inet),
    ("inet6", "igmp6", inet6),
];

fn decimal(word: &[u8]) -> Option<u32> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

/// Index, name, users, whether it is static, and the address in hexadecimal.
fn link(text: &[u8], groups: &mut Groups) {
    for line in lines(text) {
        let words: Vec<_> = fields(line).collect();
        let [index, name, users, fixed, address, ..] = words[..] else {
            continue;
        };
        let Some(((index, users), fixed)) = decimal(index).zip(decimal(users)).zip(decimal(fixed))
        else {
            continue;
        };
        let pairs: Vec<_> = address
            .chunks(2)
            .map(|pair| String::from_utf8_lossy(pair).to_ascii_lowercase())
            .collect();
        groups.entry((index, name.into())).or_default().push(Group {
            family: "link",
            address: pairs.join(":"),
            users,
            fixed: fixed != 0,
        })
    }
}
/// An interface's line, `index name : count querier`, then its groups, each
/// indented: a 32-bit word in the kernel's byte order, and the users.
fn inet(text: &[u8], groups: &mut Groups) {
    let mut current = None;
    for line in text.split(|&b| b == b'\n').skip(1) {
        let words: Vec<_> = fields(line).collect();
        if words.is_empty() {
            continue;
        }
        if !line.first().is_some_and(u8::is_ascii_whitespace) {
            let index = words.first().and_then(|w| decimal(w));
            current = index.zip(words.get(1).map(|n| {
                // The colon touches a long name.
                n.strip_suffix(b":").unwrap_or(n).to_vec()
            }));
            continue;
        }
        let (Some(key), [group, users, ..]) = (&current, &words[..]) else {
            continue;
        };
        let Ok(word) = crate::hex(group) else {
            continue;
        };
        groups.entry(key.clone()).or_default().push(Group {
            family: "inet",
            address: Ipv4Addr::from(word.to_ne_bytes()).to_string(),
            users: decimal(users).unwrap_or(0),
            fixed: false,
        })
    }
}
/// Index, name, address in 32 hexadecimal digits, and users.
fn inet6(text: &[u8], groups: &mut Groups) {
    for line in lines(text) {
        let words: Vec<_> = fields(line).collect();
        let [index, name, address, users, ..] = words[..] else {
            continue;
        };
        let address = std::str::from_utf8(address).ok().filter(|a| a.len() == 32);
        let address = address.and_then(|a| u128::from_str_radix(a, 16).ok());
        let Some((index, address)) = decimal(index).zip(address) else {
            continue;
        };
        groups.entry((index, name.into())).or_default().push(Group {
            family: "inet6",
            address: Ipv6Addr::from(address).to_string(),
            users: decimal(users).unwrap_or(0),
            fixed: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_touches_its_colon() {
        let table = b"Idx\tDevice    : Count Querier\tGroup    Users Timer\tReporter\n\
            1\tlo        :     1      V3\n\t\t\t\t010000E0     1 0:00000000\t\t0\n\
            7\tabcdefghijklmno:     1      V3\n\t\t\t\t090909EF     3 0:00000000\t\t0\n";
        let mut groups = Groups::new();
        inet(table, &mut groups);
        let names: Vec<_> = groups.keys().map(|k| (k.0, &k.1[..])).collect();
        assert_eq!(names, [(1, &b"lo"[..]), (7, b"abcdefghijklmno")]);
        let group = &groups[&(7, b"abcdefghijklmno".to_vec())][0];
        assert_eq!(group.users, 3);
        #[cfg(target_endian = "little")]
        assert_eq!(group.address, "239.9.9.9");
    }
}
