//! PerSourcePenalties: how long the clients of a network are refused after connections of theirs
//! that ended badly.
use crate::{file::Config, patterns};
use bu_ssh::config::seconds;
use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

/// How a connection ended, for which there can be a penalty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The process of the connection ended by itself, as no process should.
    Crash,
    /// Nothing that the client tried let it in.
    Failed,
    /// It tried nothing.
    Silent,
    /// It took longer than LoginGraceTime.
    Late,
    /// RefuseConnection.
    Refused,
}
impl Cause {
    const ALL: [(Self, &'static str, &'static str); 5] = [
        (Self::Crash, "crash", "its process crashed"),
        (Self::Failed, "authfail", "failed logins"),
        (Self::Silent, "noauth", "connections without a login"),
        (Self::Late, "grace-exceeded", "logins that took too long"),
        (
            Self::Refused,
            "refuseconnection",
            "logins that RefuseConnection keeps out",
        ),
    ];
    /// The status of a connection's process that ends for this reason.
    pub fn status(self) -> i32 {
        64 + self as i32
    }
    pub fn of(status: i32) -> Option<Self> {
        let mut all = Self::ALL.iter().map(|(cause, ..)| *cause);
        all.find(|cause| cause.status() == status)
    }
    pub fn text(self) -> &'static str {
        Self::ALL[self as usize].2
    }
}

/// The values of PerSourcePenalties, in the order of -T.
pub const USUAL: [(&str, &str); 11] = [
    ("crash", "90"),
    ("authfail", "5"),
    ("noauth", "1"),
    ("grace-exceeded", "10"),
    ("refuseconnection", "10"),
    ("max", "600"),
    ("min", "15"),
    ("max-sources4", "65536"),
    ("max-sources6", "65536"),
    ("overflow", "permissive"),
    ("overflow6", "permissive"),
];
/// The settings that all lines come to, or None for no penalties. Of several values for a name the
/// first counts, and `yes` and `no` count only when there is nothing else.
pub fn settings(config: &Config) -> Option<Vec<(&'static str, String)>> {
    let lines = config.every("persourcepenalties", None);
    let all: Vec<&[u8]> = lines.into_iter().flatten().map(Vec::as_slice).collect();
    let given = |name: &str| {
        let value = |word: &&[u8]| {
            let rest = word.strip_prefix(name.as_bytes())?.strip_prefix(b":")?;
            Some(String::from_utf8_lossy(rest).into_owned())
        };
        all.iter().find_map(value)
    };
    if all.first() == Some(&&b"no"[..]) && !all.iter().any(|word| word.contains(&b':')) {
        return None;
    }
    let mut found: Vec<(&str, String)> = Vec::new();
    for (name, usual) in USUAL {
        let value = match given(name) {
            Some(value) if name.starts_with("max-") || name.starts_with("overflow") => value,
            Some(time) => seconds(time.as_bytes()).unwrap_or(0).to_string(),
            // The mode for IPv6 is that for IPv4, unless a line says otherwise.
            None if name == "overflow6" => found[found.len() - 1].1.clone(),
            None => usual.into(),
        };
        found.push((name, value));
    }
    Some(found)
}

/// The penalties of the networks that have some.
pub struct Penalties {
    /// How long each cause counts for.
    times: [Duration; 5],
    most: Duration,
    least: Duration,
    /// For IPv4 and for IPv6: the bits of a network, how many there can be, and whether all others
    /// are refused when there are that many.
    bits: [u32; 2],
    room: [usize; 2],
    closes: [bool; 2],
    exempt: Option<Vec<u8>>,
    held: [HashMap<IpAddr, Held>; 2],
}
struct Held {
    until: Instant,
    /// Whether there was once enough of it to refuse connections.
    counts: bool,
    cause: Cause,
}
impl Penalties {
    /// What the configuration asks for, if it does.
    pub fn new(config: &Config, bits: [u32; 2]) -> Option<Self> {
        let settings = settings(config)?;
        let word = |name| {
            let mut all = settings.iter();
            all.find(|(own, _)| *own == name)
                .map_or("", |(_, value)| &value[..])
        };
        let time = |name| Duration::from_secs(word(name).parse().unwrap_or(0));
        let count = |name| word(name).parse().unwrap_or(usize::MAX);
        Some(Self {
            times: Cause::ALL.map(|(_, name, _)| time(name)),
            most: time("max"),
            least: time("min"),
            bits,
            room: [count("max-sources4"), count("max-sources6")],
            closes: ["overflow", "overflow6"].map(|name| word(name) == "deny-all"),
            exempt: config
                .values("persourcepenaltyexemptlist", None)
                .map(|values| values[0].clone()),
            held: Default::default(),
        })
    }
    fn exempt(&self, peer: IpAddr) -> bool {
        let list = self.exempt.as_ref();
        list.is_some_and(|list| patterns::address(list, peer))
    }
    /// Forget those that are over, when there is no room for more.
    fn full(&mut self, six: usize, now: Instant) -> bool {
        let held = &mut self.held[six];
        if held.len() >= self.room[six] {
            held.retain(|_, held| held.until > now);
        }
        held.len() >= self.room[six]
    }
    /// A connection of this peer ended so. The answer is for the log: how long the peer is refused
    /// now, if it is.
    pub fn add(&mut self, peer: IpAddr, cause: Cause, now: Instant) -> Option<Duration> {
        let time = self.times[cause as usize];
        let six = usize::from(peer.is_ipv6());
        if time.is_zero() || self.room[six] == 0 || self.exempt(peer) {
            return None;
        }
        let net = patterns::network_of(peer, self.bits[six]);
        if self.held[six]
            .get(&net)
            .is_some_and(|held| held.until <= now)
        {
            self.held[six].remove(&net);
        }
        if !self.held[six].contains_key(&net) && self.full(six, now) {
            if self.closes[six] {
                return None;
            }
            // The one with the least left makes room.
            let least = self.held[six].iter().min_by_key(|(_, held)| held.until);
            let least = least.map(|(net, _)| *net)?;
            self.held[six].remove(&least);
        }
        let held = self.held[six].entry(net).or_insert(Held {
            until: now,
            counts: false,
            cause,
        });
        held.until = (held.until + time).min(now + self.most);
        held.cause = cause;
        let left = held.until - now;
        let before = held.counts;
        held.counts |= left > self.least;
        (held.counts && !before).then_some(left)
    }
    /// Why a new connection of this peer is refused.
    pub fn refusal(&mut self, peer: IpAddr, now: Instant) -> Option<&'static str> {
        let six = usize::from(peer.is_ipv6());
        if self.exempt(peer) {
            return None;
        }
        if self.closes[six] && self.full(six, now) {
            return Some("too many networks have one");
        }
        let held = self.held[six].get(&patterns::network_of(peer, self.bits[six]))?;
        (held.counts && held.until > now).then_some(held.cause.text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn penalties(text: &str) -> Penalties {
        let mut config = Config::default();
        config.file(b"c", text.as_bytes()).unwrap();
        Penalties::new(&config, [24, 64]).unwrap()
    }
    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    // The original refuses a client when there is more than the least, and then until all of it
    // is over.
    #[test]
    fn penalties_add_up_and_count_once_there_is_enough() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut own = penalties("PerSourcePenalties authfail:5s noauth:1 max:20s min:10s");
        let (one, near, far) = (ip("10.0.0.1"), ip("10.0.0.9"), ip("10.0.1.1"));
        assert_eq!(own.add(one, Cause::Failed, start), None);
        assert_eq!(own.add(near, Cause::Failed, start), None);
        assert_eq!(own.refusal(one, start), None);
        let left = own.add(one, Cause::Silent, start);
        assert_eq!(left, Some(Duration::from_secs(11)));
        assert!(own.refusal(near, at(10)).is_some());
        assert_eq!(own.refusal(far, at(10)), None);
        assert_eq!(own.refusal(one, at(11)), None);
        // What is over does not count again, and nothing is longer than the most.
        assert_eq!(own.add(one, Cause::Failed, at(12)), None);
        assert_eq!(own.refusal(one, at(12)), None);
        for _ in 0..9 {
            own.add(one, Cause::Failed, at(12));
        }
        assert!(own.refusal(one, at(31)).is_some());
        assert_eq!(own.refusal(one, at(32)), None);
    }

    #[test]
    fn a_full_table_lets_the_oldest_go_or_everyone_wait() {
        let now = Instant::now();
        let peers = ["10.0.0.1", "10.0.1.1", "10.0.2.1"].map(ip);
        let text = "PerSourcePenalties min:0 crash:1 authfail:9 max-sources4:2";
        let mut own = penalties(text);
        own.add(peers[0], Cause::Crash, now);
        own.add(peers[1], Cause::Failed, now);
        own.add(peers[2], Cause::Failed, now);
        let refused = |own: &mut Penalties| peers.map(|peer| own.refusal(peer, now).is_some());
        assert_eq!(refused(&mut own), [false, true, true]);

        let text = format!("PerSourcePenaltyExemptList 10.0.2.0/24\n{text} overflow:deny-all");
        let mut own = penalties(&text);
        own.add(peers[0], Cause::Crash, now);
        assert_eq!(own.refusal(ip("10.9.9.9"), now), None);
        own.add(peers[1], Cause::Failed, now);
        own.add(peers[2], Cause::Failed, now);
        assert_eq!(refused(&mut own), [true, true, false]);
        assert!(own.refusal(ip("10.9.9.9"), now).is_some());
        assert_eq!(own.refusal(ip("2001:db8::1"), now), None);
        let later = now + Duration::from_secs(1);
        assert_eq!(own.refusal(ip("10.9.9.9"), later), None);
    }

    // Each answer is that of the original's -T.
    #[test]
    fn the_first_value_of_a_name_counts_and_no_only_alone() {
        let of = |text: &str, name: &str| {
            let mut config = Config::default();
            config.file(b"c", text.as_bytes()).unwrap();
            let all = settings(&config)?;
            let found = all.into_iter().find(|(own, _)| *own == name);
            found.map(|(_, value)| value)
        };
        let line = "PerSourcePenalties";
        assert_eq!(of("", "crash").as_deref(), Some("90"));
        assert_eq!(of(&format!("{line} NO"), "crash"), None);
        let text = format!("{line} no\n{line} authfail:1m\n{line} authfail:7 crash:0");
        assert_eq!(of(&text, "authfail").as_deref(), Some("60"));
        assert_eq!(of(&text, "crash").as_deref(), Some("0"));
        let text = format!("{line} overflow:deny-all");
        assert_eq!(of(&text, "overflow6").as_deref(), Some("deny-all"));
    }
}
