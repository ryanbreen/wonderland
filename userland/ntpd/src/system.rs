//! The system process (RFC 5905 section 11.2): which servers agree, which of
//! them are best, and what time they give together.
use crate::{
    clocks::Kind,
    peer::{flash, Peer},
};
use std::net::{IpAddr, SocketAddr};

/// The numbers of the tos line.
pub(super) struct Rules {
    pub minsane: usize,
    pub minclock: usize,
    pub maxclock: usize,
    pub floor: u8,
    pub ceiling: u8,
    pub max_distance: f64,
    pub min_distance: f64,
    /// The stratum of a host that has lost its servers, 16 for none, and the
    /// seconds until it takes it.
    pub orphan: u8,
    pub orphan_wait: f64,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            minsane: 1,
            minclock: 3,
            maxclock: 10,
            floor: 1,
            ceiling: 16,
            max_distance: 1.5,
            min_distance: 0.001,
            orphan: 16,
            orphan_wait: 300.0,
        }
    }
}

/// How ntpq shows what became of a server: the select field of RFC 9327.
pub(super) mod place {
    pub const REJECT: u8 = 0;
    pub const FALSETICK: u8 = 1;
    pub const OUTLIER: u8 = 3;
    pub const CANDIDATE: u8 = 4;
    pub const SYSTEM: u8 = 6;
    /// The same, whose seconds are those of a pulse.
    pub const PULSE: u8 = 7;
}

#[derive(Debug, PartialEq)]
pub(super) struct Choice {
    /// The index of the system peer.
    pub peer: usize,
    pub offset: f64,
    pub jitter: f64,
    /// The servers that announce a leap second, against those that do not.
    pub leap: u8,
}

/// The reference identifier that others see when they follow an address
/// (RFC 5905 section 7.3).
pub(super) fn identifier(address: IpAddr) -> [u8; 4] {
    match address.to_canonical() {
        IpAddr::V4(ip) => ip.octets(),
        IpAddr::V6(ip) => bu_mac::digest("md5", &[&ip.octets()])[..4].try_into().unwrap(),
    }
}

/// Mark the servers that cannot be followed. RFC 5905 appendix A.5.5.3
/// names the reasons.
fn acceptable(peer: &mut Peer, rules: &Rules, now: f64) -> bool {
    use flash::*;
    peer.flash &= !(STRATUM | DISTANCE | LOOP | UNREACH);
    let stratum = peer.last.stratum;
    // A reference clock has a stratum of 0, which a server cannot have.
    let low = stratum < rules.floor && peer.source.clock.is_none();
    if peer.last.leap == 3 || low || stratum >= 16 || stratum > rules.ceiling {
        peer.flash |= STRATUM;
    }
    if peer.distance(now, rules.min_distance) >= rules.max_distance {
        peer.flash |= DISTANCE;
        peer.counts.far += u64::from(peer.reach != 0);
    }
    // One that follows this host is no source for it.
    let own = peer.local.map(|a: SocketAddr| identifier(a.ip()));
    if stratum > 1 && own == Some(peer.last.refid) {
        peer.flash |= LOOP;
    }
    if peer.reach == 0 {
        peer.flash |= UNREACH;
    }
    peer.flash & (STRATUM | DISTANCE | LOOP | UNREACH) == 0 && !peer.source.noselect
}

/// Find the interval that most servers' intervals of possible times share.
/// It holds when fewer than half of them do not have their middle in it.
fn intersection(spans: &[(f64, f64)]) -> Option<(f64, f64)> {
    let mut edges = Vec::new();
    for (offset, distance) in spans {
        edges.push((offset - distance, 1));
        edges.push((*offset, 0));
        edges.push((offset + distance, -1));
    }
    // At one point, intervals begin before others end.
    edges.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
    let count = spans.len();
    for allowed in 0..count.div_ceil(2) {
        let needed = (count - allowed) as i32;
        let mut outside = 0;
        let mut scan = |edges: &mut dyn Iterator<Item = &(f64, i32)>, sign: i32| {
            let mut depth = 0;
            for (edge, kind) in edges {
                depth += kind * sign;
                if depth >= needed {
                    return Some(*edge);
                }
                outside += usize::from(*kind == 0);
            }
            None
        };
        let low = scan(&mut edges.iter(), 1);
        let high = scan(&mut edges.iter().rev(), -1);
        if let (Some(low), Some(high)) = (low, high) {
            if outside <= allowed && low <= high {
                return Some((low, high));
            }
        }
    }
    None
}

/// Choose among the servers. `old` is the index of the system peer so far.
pub(super) fn select(peers: &mut [Peer], old: Option<usize>, rules: &Rules, now: f64) -> Option<Choice> {
    let mut candidates = Vec::new();
    for (index, peer) in peers.iter_mut().enumerate() {
        let good = acceptable(peer, rules, now);
        peer.selection = if good { place::FALSETICK } else { place::REJECT };
        if good {
            candidates.push((index, peer.error(now, rules.min_distance)));
        }
    }
    let kind = |index: usize| peers[index].source.clock.as_ref().map(|device| device.kind);
    // A pulse does not say which second it begins, so the others choose first.
    let pulses: Vec<_> = candidates.iter().map(|(i, _)| *i).filter(|i| kind(*i) == Some(Kind::Pps)).collect();
    candidates.retain(|(index, _)| !pulses.contains(index));
    // The clock of this host is there for the time without anything better.
    let own = |index: usize| kind(index) == Some(Kind::Local) && !peers[index].source.prefer;
    let mut idle = Vec::new();
    if candidates.iter().any(|(index, _)| !own(*index)) {
        idle.extend(candidates.iter().map(|(index, _)| *index).filter(|index| own(*index)));
        candidates.retain(|(index, _)| !own(*index));
    }
    let alone = pulses.iter().copied().find(|i| peers[*i].source.prefer || rules.minsane == 0);
    pulses.iter().chain(&idle).for_each(|index| peers[*index].selection = place::REJECT);
    let spans: Vec<_> = candidates.iter().map(|(i, d)| (peers[*i].offset, *d)).collect();
    let agreed = intersection(&spans);
    candidates.retain(|(index, distance)| {
        let peer = &peers[*index];
        let inside = agreed.is_some_and(|(low, high)| {
            // Its interval has to meet the common one, or the server is one
            // of those that were left out.
            peer.offset + distance >= low && peer.offset - distance <= high
        });
        inside && within(peer.offset, agreed) || peer.source.truth
    });
    if candidates.len() < rules.minsane.max(1) {
        let peer = alone?;
        peers[peer].selection = place::PULSE;
        return Some(Choice { peer, offset: peers[peer].offset, jitter: peers[peer].jitter, leap: 0 });
    }
    let order = |(index, distance): &(usize, f64)| {
        f64::from(peers[*index].last.stratum) * rules.max_distance + distance
    };
    candidates.sort_by(|a, b| order(a).total_cmp(&order(b)));

    // The cluster algorithm: drop the one that is farthest from the others
    // until that no longer makes them agree better.
    let spread = |one: usize, all: &[(usize, f64)]| {
        let sum: f64 = all.iter().map(|(i, _)| (peers[*i].offset - peers[one].offset).powi(2)).sum();
        (sum / (all.len() - 1).max(1) as f64).sqrt()
    };
    let mut dropped = Vec::new();
    let selection = loop {
        let worst = candidates.iter().enumerate().map(|(at, (i, _))| (at, spread(*i, &candidates)));
        let (at, most) = worst.max_by(|a, b| a.1.total_cmp(&b.1)).expect("there are candidates");
        let least = candidates.iter().map(|(i, _)| peers[*i].jitter).fold(f64::INFINITY, f64::min);
        let peer = &peers[candidates[at].0];
        if candidates.len() <= rules.minclock || most < least || peer.source.prefer || peer.source.truth {
            break most;
        }
        dropped.push(candidates.remove(at).0);
    };

    // The combine algorithm: the closer to its source, the more it counts.
    let mut chosen = candidates[0].0;
    let (mut weights, mut offset, mut square) = (0.0, 0.0, 0.0);
    for (index, distance) in &candidates {
        let peer = &peers[*index];
        weights += 1.0 / distance;
        offset += peer.offset / distance;
        square += (peer.offset - peers[chosen].offset).powi(2) / distance;
    }
    offset /= weights;
    let mut jitter = (square / weights + peers[chosen].jitter.powi(2)).sqrt().hypot(selection);
    // Do not hop between servers that are as good as each other.
    if let Some(old) = old.filter(|old| candidates.iter().any(|(i, _)| i == old)) {
        if peers[old].last.stratum == peers[chosen].last.stratum {
            chosen = old;
        }
    }
    if let Some((index, _)) = candidates.iter().find(|(i, _)| peers[*i].source.prefer) {
        chosen = *index;
        (offset, jitter) = (peers[chosen].offset, peers[chosen].jitter);
    }
    let votes = |leap| candidates.iter().filter(|(i, _)| peers[*i].last.leap == leap).count();
    let leap = (1..=2).find(|leap| votes(*leap) * 2 > candidates.len()).unwrap_or(0);
    for (index, _) in &candidates {
        peers[*index].selection = place::CANDIDATE;
    }
    for peer in peers.iter_mut().filter(|p| p.selection == place::FALSETICK) {
        peer.counts.broken += 1;
    }
    for index in dropped {
        peers[index].selection = place::OUTLIER;
    }
    peers[chosen].selection = place::SYSTEM;
    // A pulse counts when the one that is preferred knows the second.
    let trusted = peers[chosen].source.prefer && offset.abs() < 0.4;
    if let Some(pulse) = pulses.iter().copied().find(|_| trusted).or(alone) {
        peers[chosen].selection = place::CANDIDATE;
        peers[pulse].selection = place::PULSE;
        (chosen, offset, jitter) = (pulse, peers[pulse].offset, peers[pulse].jitter);
    }
    Some(Choice { peer: chosen, offset, jitter, leap })
}

fn within(offset: f64, span: Option<(f64, f64)>) -> bool {
    span.is_some_and(|(low, high)| (low..=high).contains(&offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Source;

    fn peer(offset: f64, dispersion: f64, stratum: u8) -> Peer {
        let mut peer = Peer::new(1, Source::new(b"192.0.2.1", false), true, 0.0);
        peer.last.leap = 0;
        peer.last.stratum = stratum;
        peer.last.refid = [9, 9, 9, 9];
        (peer.offset, peer.dispersion, peer.jitter) = (offset, dispersion, 1e-4);
        peer.updated = 0.0;
        peer.reach = 1;
        peer
    }
    fn places(peers: &[Peer]) -> Vec<u8> {
        peers.iter().map(|p| p.selection).collect()
    }

    #[test]
    fn most_servers_outvote_the_others() {
        let rules = Rules::default();
        let mut peers = [peer(0.010, 0.01, 1), peer(0.012, 0.01, 2), peer(0.5, 0.01, 1)];
        let choice = select(&mut peers, None, &rules, 0.0).unwrap();
        assert_eq!(choice.peer, 0);
        assert!((0.010..0.012).contains(&choice.offset), "{choice:?}");
        assert_eq!(places(&peers), [6, 4, 1]);
        // Two that contradict each other give no time, and neither does one
        // of them when two are needed.
        assert_eq!(select(&mut [peer(0.0, 0.01, 1), peer(5.0, 0.01, 1)], None, &rules, 0.0), None);
        let two = Rules { minsane: 2, ..Rules::default() };
        assert_eq!(select(&mut [peer(0.0, 0.01, 1)], None, &two, 0.0), None);
        // A wide interval covers the narrow one, but its middle is outside it.
        let mut peers = [peer(0.0, 0.01, 1), peer(0.001, 0.01, 1), peer(0.3, 0.5, 1)];
        assert_eq!(select(&mut peers, None, &rules, 0.0).unwrap().peer, 0);
        assert_eq!(peers[2].selection, place::FALSETICK);
    }

    #[test]
    fn servers_that_cannot_be_followed_are_left_out() {
        let rules = Rules::default();
        let mut bad = [
            peer(0.0, 0.01, 16),
            peer(0.0, 1.6, 1),
            peer(0.0, 0.01, 2),
            peer(0.0, 0.01, 1),
            peer(0.0, 0.01, 1),
            peer(0.0, 0.01, 1),
        ];
        bad[2].last.refid = [192, 0, 2, 7];
        bad[2].local = Some("192.0.2.7:123".parse().unwrap());
        bad[3].reach = 0;
        bad[4].source.noselect = true;
        bad[5].last.leap = 3;
        assert_eq!(select(&mut bad, None, &rules, 0.0), None);
        assert_eq!(places(&bad), [0; 6]);
        // Certainty fades: after a day without an answer it is gone.
        let mut one = [peer(0.0, 0.01, 1)];
        assert!(select(&mut one, None, &rules, 60.0).is_some());
        assert!(select(&mut one, None, &rules, 110_000.0).is_none());
    }

    #[test]
    fn pulses_and_the_clock_of_this_host() {
        use crate::clocks::Device;
        let clock = |kind, offset| {
            let mut peer = peer(offset, 0.001, 0);
            peer.source.clock = Some(Device::new(kind, 0));
            peer
        };
        let rules = Rules::default();
        let mut peers = [clock(Kind::Local, 0.0), clock(Kind::Nmea, 0.02), clock(Kind::Pps, -0.001)];
        // Nobody vouches for the second that the pulse begins, and the clock of this host waits.
        assert_eq!(select(&mut peers, None, &rules, 0.0).unwrap().peer, 1);
        assert_eq!(places(&peers), [0, 6, 0]);
        peers[1].source.prefer = true;
        let choice = select(&mut peers, None, &rules, 0.0).unwrap();
        assert_eq!((choice.peer, choice.offset), (2, -0.001));
        assert_eq!(places(&peers), [0, 4, 7]);
        // Half a second and more is too far to know which it is.
        peers[1].offset = 0.45;
        assert_eq!(select(&mut peers, None, &rules, 0.0).unwrap().peer, 1);
        peers[1].reach = 0;
        assert_eq!(select(&mut peers, None, &rules, 0.0).unwrap().peer, 0);
        peers[0].reach = 0;
        assert_eq!(select(&mut peers, None, &rules, 0.0), None);
        peers[2].source.prefer = true;
        assert_eq!(select(&mut peers, None, &rules, 0.0).unwrap().peer, 2);
    }

    #[test]
    fn a_preferred_server_decides_and_outliers_go() {
        let rules = Rules::default();
        let mut peers: Vec<_> = [0.0, 0.0001, 0.0002, 0.0001, 0.004].map(|o| peer(o, 0.01, 1)).into();
        let choice = select(&mut peers, None, &rules, 0.0).unwrap();
        assert_eq!(peers[4].selection, place::OUTLIER);
        assert!(choice.offset < 0.0003);
        peers[4].source.prefer = true;
        let choice = select(&mut peers, Some(0), &rules, 0.0).unwrap();
        assert_eq!((choice.peer, choice.offset), (4, 0.004));
        // Without one, the system peer stays while it is as good.
        peers[4].source.prefer = false;
        assert_eq!(select(&mut peers, Some(3), &rules, 0.0).unwrap().peer, 3);
        for peer in &mut peers[..3] {
            peer.last.leap = 1;
        }
        assert_eq!(select(&mut peers, None, &rules, 0.0).unwrap().leap, 1);
    }
}
