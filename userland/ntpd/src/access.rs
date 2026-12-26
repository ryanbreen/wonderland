//! Who may ask what: the restrict list of ntp.conf(5), and the list of the
//! hosts that asked last (MRU), which also holds each host's rate.
use crate::stamp::Stamp;
use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

pub(super) const NTPPORT: u16 = 1;
pub(super) const INTERFACE: u16 = 1 << 1;
pub(super) const SOURCE: u16 = 1 << 2;
pub(super) const IGNORE: u16 = 1 << 3;
pub(super) const NOSERVE: u16 = 1 << 4;
pub(super) const NOTRUST: u16 = 1 << 5;
pub(super) const NOQUERY: u16 = 1 << 6;
pub(super) const NOMODIFY: u16 = 1 << 7;
pub(super) const NOMRULIST: u16 = 1 << 8;
pub(super) const FLAKE: u16 = 1 << 9;
pub(super) const KOD: u16 = 1 << 10;
pub(super) const LIMITED: u16 = 1 << 11;
pub(super) const VERSION: u16 = 1 << 12;
/// The words of a restrict line, in the order in which ntpq lists them.
pub(super) const FLAGS: [(&str, u16); 13] = [
    ("ntpport", NTPPORT),
    ("interface", INTERFACE),
    ("source", SOURCE),
    ("ignore", IGNORE),
    ("noserve", NOSERVE),
    ("notrust", NOTRUST),
    ("noquery", NOQUERY),
    ("nomodify", NOMODIFY),
    ("nomrulist", NOMRULIST),
    ("flake", FLAKE),
    ("kod", KOD),
    ("limited", LIMITED),
    ("version", VERSION),
];
/// These two say which packets a rule is for, and not what they may do.
const MATCH: u16 = NTPPORT;

pub(super) fn words(flags: u16) -> String {
    let set = FLAGS.iter().filter(|(_, bit)| flags & bit != 0);
    set.map(|(name, _)| *name).collect::<Vec<_>>().join(" ")
}

pub(super) struct Rule {
    pub address: IpAddr,
    pub mask: IpAddr,
    pub flags: u16,
    pub hits: u64,
}

fn masked(address: IpAddr, mask: IpAddr) -> Option<IpAddr> {
    match (address, mask) {
        (IpAddr::V4(a), IpAddr::V4(m)) => Some((a & m).into()),
        (IpAddr::V6(a), IpAddr::V6(m)) => Some((a & m).into()),
        _ => None,
    }
}
/// An IPv4 host that reaches an IPv6 socket is the same host.
fn plain(address: IpAddr) -> IpAddr {
    address.to_canonical()
}
pub(super) fn host_mask(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => Ipv4Addr::BROADCAST.into(),
        IpAddr::V6(_) => Ipv6Addr::from_bits(u128::MAX).into(),
    }
}

pub(super) struct Access {
    /// The first rule that fits decides, so each kind of address goes from
    /// the last address and the longest mask to the default at its end.
    pub rules: Vec<Rule>,
    /// The flags for the servers in use, from `restrict source`.
    pub source: Option<u16>,
}

impl Default for Access {
    /// ntp.conf(5): anyone may ask for the time, not too often, and nobody
    /// may ask about this daemon.
    fn default() -> Self {
        let mut access = Self { rules: Vec::new(), source: None };
        for any in [IpAddr::V4(Ipv4Addr::UNSPECIFIED), Ipv6Addr::UNSPECIFIED.into()] {
            access.add(any, any, NOQUERY | LIMITED);
        }
        access
    }
}

impl Access {
    fn position(&self, address: IpAddr, mask: IpAddr, flags: u16) -> Result<usize, usize> {
        let key = |a: IpAddr, m: IpAddr, f: u16| (a.is_ipv4(), a, m, f & MATCH);
        let wanted = key(address, mask, flags);
        self.rules
            .binary_search_by(|r| wanted.cmp(&key(r.address, r.mask, r.flags)))
    }
    /// Restrict a network. Flags add to those of an earlier line for it.
    pub fn add(&mut self, address: IpAddr, mask: IpAddr, flags: u16) {
        let Some(address) = masked(address, mask) else { return };
        match self.position(address, mask, flags) {
            Ok(at) => self.rules[at].flags |= flags,
            Err(at) => self.rules.insert(at, Rule { address, mask, flags, hits: 0 }),
        }
    }
    /// Take flags from a network's rule, or the whole rule when none is
    /// named. The default rules stay.
    pub fn relax(&mut self, address: IpAddr, mask: IpAddr, flags: u16) {
        let Some(address) = masked(address, mask) else { return };
        let Ok(at) = self.position(address, mask, flags) else { return };
        if flags & !MATCH != 0 {
            self.rules[at].flags &= !flags | MATCH;
        } else if !mask.is_unspecified() {
            self.rules.remove(at);
        }
    }
    /// A server that is used gets a rule of its own from `restrict source`,
    /// unless a line names it.
    pub fn admit(&mut self, address: IpAddr) {
        if let Some(flags) = self.source {
            let mask = host_mask(address);
            if self.position(address, mask, 0).is_err() {
                self.add(address, mask, flags | SOURCE);
            }
        }
    }
    pub fn dismiss(&mut self, address: IpAddr) {
        self.rules.retain(|r| {
            r.flags & SOURCE == 0 || r.address != address || r.mask != host_mask(address)
        });
    }
    /// Replace the rules that keep this host from answering itself.
    pub fn own(&mut self, addresses: impl Iterator<Item = IpAddr>) {
        self.rules.retain(|r| r.flags & INTERFACE == 0);
        for address in addresses {
            self.add(address, host_mask(address), NTPPORT | INTERFACE | IGNORE);
        }
    }
    pub fn flags(&mut self, address: IpAddr, port: u16) -> u16 {
        let address = plain(address);
        let rule = self.rules.iter_mut().find(|r| {
            (r.flags & NTPPORT == 0 || port == 123) && masked(address, r.mask) == Some(r.address)
        });
        // Each kind of address ends in a rule that fits all of them.
        let rule = rule.expect("the default rule");
        rule.hits += 1;
        rule.flags
    }
}

/// The parameters of the `limit` line, in packets a second and packets.
pub(super) struct Limit {
    pub average: f64,
    pub burst: f64,
    pub kod: f64,
}
impl Default for Limit {
    fn default() -> Self {
        Self { average: 1.0, burst: 20.0, kod: 0.5 }
    }
}
/// The parameters of the `mru` line.
pub(super) struct Room {
    pub most: usize,
    pub least: usize,
    pub oldest: f64,
    pub youngest: f64,
}
/// What one entry takes of the memory that the `mru` line speaks of.
pub(super) const ENTRY: usize = 96;
impl Default for Room {
    fn default() -> Self {
        Self { most: 1024 * 1024 / ENTRY, least: 600, oldest: 3600.0, youngest: 64.0 }
    }
}

pub(super) struct Host {
    pub first: Stamp,
    pub last: Stamp,
    /// The same on the clock that nothing sets.
    seen: f64,
    pub count: u64,
    pub score: f64,
    kissed: f64,
    pub dropped: u64,
    pub flags: u16,
    /// The version and the mode of the last packet, as in its first byte.
    pub kind: u8,
    pub port: u16,
    /// The address here to which its last packet came.
    pub local: IpAddr,
    pub order: u64,
}

#[derive(Default)]
pub(super) struct Recent {
    pub hosts: HashMap<IpAddr, Host>,
    /// The hosts from the one that has been silent the longest.
    pub order: BTreeMap<u64, IpAddr>,
    next: u64,
    pub limit: Limit,
    pub room: Room,
    pub counts: Seen,
}
#[derive(Default)]
pub(super) struct Seen {
    pub deepest: usize,
    pub known: u64,
    pub new: u64,
    pub recycled: u64,
    pub pushed: u64,
    pub refused: u64,
}

#[derive(Debug, PartialEq)]
pub(super) enum Rate {
    Within,
    /// Too often, and no answer.
    Over,
    /// Too often, and the host hears it.
    Kiss,
}

impl Recent {
    /// Note a packet. A score is a rate in packets a second: each packet adds
    /// a part of the burst, and the score fades with the burst's length.
    pub fn note(
        &mut self,
        from: (IpAddr, u16),
        local: IpAddr,
        kind: u8,
        flags: u16,
        now: f64,
    ) -> Rate {
        let address = plain(from.0);
        let stamp = Stamp::now();
        self.next += 1;
        if let Some(host) = self.hosts.get(&address) {
            self.order.remove(&host.order);
            self.counts.known += 1;
        } else {
            if !self.make_room(now) {
                self.counts.refused += 1;
                // Without a place there is no telling how often it asked.
                return Rate::Within;
            }
            self.counts.new += 1;
        }
        self.order.insert(self.next, address);
        self.counts.deepest = self.counts.deepest.max(self.order.len());
        let host = self.hosts.entry(address).or_insert(Host {
            first: stamp,
            last: stamp,
            seen: now,
            count: 0,
            score: 0.0,
            kissed: 0.0,
            dropped: 0,
            flags: 0,
            kind,
            port: from.1,
            local,
            order: 0,
        });
        let fade = (-(now - host.seen).max(0.0) / self.limit.burst).exp();
        host.score = host.score * fade + 1.0 / self.limit.burst;
        host.kissed *= fade;
        host.seen = now;
        host.last = stamp;
        host.count += 1;
        host.flags = flags & (LIMITED | KOD);
        host.kind = kind;
        host.port = from.1;
        host.local = local;
        host.order = self.next;
        if flags & LIMITED == 0 || host.score <= self.limit.average {
            host.flags = 0;
            return Rate::Within;
        }
        host.dropped += 1;
        if flags & KOD != 0 && host.kissed + 1.0 / self.limit.burst <= self.limit.kod {
            host.kissed += 1.0 / self.limit.burst;
            return Rate::Kiss;
        }
        Rate::Over
    }
    /// The oldest host gives way when it has been silent for long, or when
    /// the list is full and it is not one of the last minute.
    fn make_room(&mut self, now: f64) -> bool {
        if self.hosts.len() < self.room.least.min(self.room.most) {
            return true;
        }
        let oldest = self.order.first_key_value().map(|(order, host)| (*order, *host));
        let age = oldest.map_or(0.0, |(_, host)| now - self.hosts[&host].seen);
        let full = self.hosts.len() >= self.room.most;
        if let Some((order, host)) = oldest {
            if age > self.room.oldest || full && age > self.room.youngest {
                self.order.remove(&order);
                self.hosts.remove(&host);
                *(if full { &mut self.counts.pushed } else { &mut self.counts.recycled }) += 1;
                return true;
            }
        }
        !full
    }
    pub fn oldest_age(&self, now: f64) -> f64 {
        let first = self.order.first_key_value();
        first.map_or(0.0, |(_, host)| now - self.hosts[host].seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn the_closest_rule_decides() {
        let mut access = Access::default();
        assert_eq!(access.flags(ip("192.0.2.1"), 99), NOQUERY | LIMITED);
        access.add(ip("192.0.2.9"), ip("255.255.255.0"), NOSERVE);
        access.add(ip("192.0.2.4"), ip("255.255.255.254"), 0);
        access.add(ip("192.0.2.5"), ip("255.255.255.255"), IGNORE | NTPPORT);
        // The flags of two lines for one network add up.
        access.add(ip("192.0.2.0"), ip("255.255.255.0"), KOD);
        access.add(ip("2001:db8::"), ip("ffff:ffff::"), NOTRUST);
        for (address, port, wanted) in [
            ("192.0.2.1", 99, NOSERVE | KOD),
            ("192.0.2.4", 123, 0),
            ("192.0.2.5", 99, 0),
            ("192.0.2.5", 123, IGNORE | NTPPORT),
            ("192.0.3.5", 123, NOQUERY | LIMITED),
            ("2001:db8::7", 1, NOTRUST),
            ("::1", 1, NOQUERY | LIMITED),
            ("::ffff:192.0.2.1", 1, NOSERVE | KOD),
        ] {
            assert_eq!(access.flags(ip(address), port), wanted, "{address} {port}");
        }
        access.relax(ip("192.0.2.0"), ip("255.255.255.0"), NOSERVE);
        assert_eq!(access.flags(ip("192.0.2.1"), 1), KOD);
        access.relax(ip("192.0.2.4"), ip("255.255.255.254"), 0);
        assert_eq!(access.flags(ip("192.0.2.4"), 1), KOD);
        access.relax(ip("0.0.0.0"), ip("0.0.0.0"), 0);
        assert_eq!(access.flags(ip("198.51.100.1"), 1), NOQUERY | LIMITED);
        access.relax(ip("0.0.0.0"), ip("0.0.0.0"), NOQUERY);
        assert_eq!(access.flags(ip("198.51.100.1"), 1), LIMITED);
    }

    #[test]
    fn a_server_in_use_gets_the_rule_for_sources() {
        let mut access = Access::default();
        access.add(ip("0.0.0.0"), ip("0.0.0.0"), IGNORE);
        access.admit(ip("192.0.2.1"));
        assert_ne!(access.flags(ip("192.0.2.1"), 123) & IGNORE, 0);
        access.source = Some(NOQUERY);
        access.add(ip("192.0.2.2"), ip("255.255.255.255"), NOTRUST);
        access.admit(ip("192.0.2.1"));
        access.admit(ip("192.0.2.2"));
        assert_eq!(access.flags(ip("192.0.2.1"), 123), NOQUERY | SOURCE);
        assert_eq!(access.flags(ip("192.0.2.2"), 123), NOTRUST);
        access.dismiss(ip("192.0.2.1"));
        access.dismiss(ip("192.0.2.2"));
        assert_ne!(access.flags(ip("192.0.2.1"), 123) & IGNORE, 0);
        assert_eq!(access.flags(ip("192.0.2.2"), 123), NOTRUST);
    }

    #[test]
    fn a_burst_passes_and_a_flood_gets_a_few_kisses() {
        let mut recent = Recent::default();
        let from = (ip("192.0.2.1"), 5000);
        let mut answers = [0; 3];
        for i in 0..60 {
            let rate = recent.note(from, HERE, 0x23, LIMITED | KOD, f64::from(i) * 0.05);
            answers[rate as usize] += 1;
        }
        // Debian's ntpd sent ten kisses to such a flood, and answered the
        // first of it (16 there, where the host had asked before).
        assert_eq!(answers, [20, 30, 10]);
        // A little less than a packet a second can go on for ever. (Of 140
        // that came once a second, Debian's ntpd drops the last four.)
        let from = (ip("192.0.2.2"), 5000);
        for i in 0..300 {
            let now = 100.0 + 1.05 * f64::from(i);
            assert_eq!(recent.note(from, HERE, 0x23, LIMITED, now), Rate::Within);
        }
        assert_eq!(recent.hosts[&from.0].count, 300);
    }

    #[test]
    fn the_list_of_hosts_ends() {
        let mut recent = Recent { room: Room { most: 3, least: 2, oldest: 100.0, youngest: 10.0 }, ..Recent::default() };
        let mut note = |last: u8, now: f64| {
            recent.note((IpAddr::from([192, 0, 2, last]), 1), HERE, 0x23, 0, now);
            let mut hosts: Vec<_> = recent.order.values().map(|ip| ip.to_string()[8..].to_owned()).collect();
            assert_eq!(hosts.len(), recent.hosts.len());
            hosts.sort();
            hosts.concat()
        };
        assert_eq!(note(1, 0.0), "1");
        assert_eq!(note(2, 1.0), "12");
        assert_eq!(note(3, 2.0), "123");
        // Full of hosts of the last seconds, so the new one gets no place.
        assert_eq!(note(4, 5.0), "123");
        assert_eq!(note(1, 12.0), "123");
        assert_eq!(note(4, 12.5), "134");
        assert_eq!(note(5, 200.0), "145");
    }
}
