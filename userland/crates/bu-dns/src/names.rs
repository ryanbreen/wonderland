//! The names of many addresses, for a listing or for one that goes on for days.
use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

/// How long a name is kept. Then its address may be another host's, and a program
/// that watches a busy server has seen more addresses than it should hold.
const KEPT: Duration = Duration::from_secs(60);
/// How long all questions of that time may take in vain.
const PATIENCE: Duration = Duration::from_secs(10);

/// Asks for the name of each address once a minute at most, and for none while
/// the name servers have cost too much time.
pub struct Names {
    wait: Duration,
    strict: bool,
    found: HashMap<IpAddr, Option<Vec<u8>>>,
    since: Instant,
    spent: Duration,
}
impl Names {
    /// `wait` is what one name server has for one question. The time that a name
    /// took to come counts only if this is `strict`.
    pub fn new(wait: Duration, strict: bool) -> Self {
        Self {
            wait,
            strict,
            found: HashMap::new(),
            since: Instant::now(),
            spent: Duration::ZERO,
        }
    }
    pub fn of(&mut self, ip: IpAddr) -> Option<Vec<u8>> {
        let wait = self.wait;
        self.at(Instant::now(), ip, |left| {
            let start = Instant::now();
            let name = crate::find_name_until(ip, wait, Some(start + left));
            (name.ok().flatten(), start.elapsed())
        })
    }
    /// `ask` hears how much time is left, and gives the name and the time that it
    /// took.
    fn at(
        &mut self,
        now: Instant,
        ip: IpAddr,
        ask: impl FnOnce(Duration) -> (Option<Vec<u8>>, Duration),
    ) -> Option<Vec<u8>> {
        if now.saturating_duration_since(self.since) >= KEPT {
            *self = Self {
                since: now,
                ..Self::new(self.wait, self.strict)
            };
        }
        if let Some(name) = self.found.get(&ip) {
            return name.clone();
        }
        let left = PATIENCE.saturating_sub(self.spent);
        if left.is_zero() {
            return None;
        }
        let (name, time) = ask(left);
        if self.strict || name.is_none() {
            self.spent += time;
        }
        self.found.insert(ip, name.clone());
        name
    }
}
/// The same as a function, for a user who asked for names: one that comes is
/// waited for.
pub fn asker(wait: Duration) -> impl FnMut(IpAddr) -> Option<Vec<u8>> {
    let mut names = Names::new(wait, false);
    move |ip| names.of(ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn silent_name_servers_are_left_alone_for_the_rest_of_a_minute() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        // How many of a hundred addresses are asked for, each of which takes a second.
        let asked = |names: &mut Names, now, name: Option<&[u8]>| {
            let mut count = 0;
            for i in 0..100 {
                let ip = Ipv4Addr::new(192, 0, 2, i).into();
                names.at(now, ip, |left| {
                    if name.is_none() {
                        assert_eq!(left, PATIENCE - count * second);
                    }
                    count += 1;
                    (name.map(<[u8]>::to_vec), second)
                });
            }
            count
        };
        let mut names = Names::new(second, false);
        names.since = start;
        assert_eq!(asked(&mut names, start, None), 10);
        assert_eq!(asked(&mut names, start + 59 * second, None), 0);
        assert_eq!(asked(&mut names, start + 60 * second, Some(b"a")), 100);
        // They are known now, and a minute later they are forgotten.
        assert_eq!(asked(&mut names, start + 119 * second, Some(b"b")), 0);
        assert_eq!(asked(&mut names, start + 120 * second, Some(b"b")), 100);
        assert_eq!(names.found.len(), 100);
        let mut strict = Names::new(second, true);
        strict.since = start;
        assert_eq!(asked(&mut strict, start, Some(b"a")), 10);
    }
}
