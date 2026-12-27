//! What the two sides of a conversation behind a 101 still have to say, and so what to wait for.
use bu_sys::events::Interest;

/// How much of what a side said is still on its way to the other one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Nothing,
    Some,
    /// So much that no more is read before some of it is out.
    Full,
}
impl Held {
    pub fn new(is_full: bool, is_some: bool) -> Self {
        match (is_full, is_some) {
            (true, _) => Self::Full,
            (false, true) => Self::Some,
            (false, false) => Self::Nothing,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Side {
    /// Whether more may come from it.
    pub is_open: bool,
    pub held: Held,
}
impl Side {
    /// Whether the other one has all of it, so that only the end is left to pass on.
    fn is_heard(self) -> bool {
        !self.is_open && self.held == Held::Nothing
    }
    /// What its connection is watched for, when this is what the other one said.
    fn interest(self, other: Self) -> Interest {
        let reads = self.is_open && self.held != Held::Full;
        match (reads, other.held != Held::Nothing) {
            (true, true) => Interest::Both,
            (true, false) => Interest::Read,
            (false, true) => Interest::Write,
            (false, false) => Interest::Nothing,
        }
    }
}

/// Nothing of the client is held once the server has ended, since nobody would hear it.
#[derive(Clone, Copy, Debug)]
pub struct Tunnel {
    pub client: Side,
    pub server: Side,
}
impl Tunnel {
    /// Whether a side has ended, and none that has still has words on their way. The end is
    /// passed on by closing both connections, so nothing comes after it.
    pub fn is_over(self) -> bool {
        let sides = [self.client, self.server];
        sides.iter().any(|side| side.is_heard())
            && sides.iter().all(|side| side.is_open || side.is_heard())
    }
    /// What to watch the client and the server for.
    pub fn interests(self) -> [Interest; 2] {
        [
            self.client.interest(self.server),
            self.server.interest(self.client),
        ]
    }
}

#[test]
fn a_tunnel_misses_nothing_in_any_state() {
    let sides = || {
        [true, false].into_iter().flat_map(|is_open| {
            [Held::Nothing, Held::Some, Held::Full].map(|held| Side { is_open, held })
        })
    };
    let reads = |interest| matches!(interest, Interest::Read | Interest::Both);
    let writes = |interest| matches!(interest, Interest::Write | Interest::Both);
    let mut count = 0;
    for start in sides().flat_map(|client| sides().map(move |server| Tunnel { client, server })) {
        // Either one can be the first that takes what waits for it, and the other one may do so
        // only then.
        for is_client_first in [true, false] {
            let mut now = start;
            for is_client in [is_client_first, !is_client_first] {
                let is_lost = |side: Side| !side.is_open && side.held != Held::Nothing;
                let lost = is_lost(now.client) || is_lost(now.server);
                let has_ended = !now.client.is_open || !now.server.is_open;
                assert_eq!(now.is_over(), has_ended && !lost, "{now:?}");
                if now.is_over() {
                    break;
                }
                let [client, server] = now.interests();
                for (own, side, other) in [
                    (client, now.client, now.server),
                    (server, now.server, now.client),
                ] {
                    // An end would be news again and again.
                    assert_eq!(
                        reads(own),
                        side.is_open && side.held != Held::Full,
                        "{now:?}"
                    );
                    assert_eq!(writes(own), other.held != Held::Nothing, "{now:?}");
                }
                let (own, from) = match is_client {
                    true => (client, &mut now.server),
                    false => (server, &mut now.client),
                };
                if writes(own) {
                    from.held = Held::Nothing;
                }
            }
            // Once both took what waited, it is over, or both are heard again.
            let is_talk = start.client.is_open && start.server.is_open;
            assert_eq!(now.is_over(), !is_talk, "{start:?}");
            assert!(
                !is_talk || now.interests() == [Interest::Read; 2],
                "{start:?}"
            );
            count += 1;
        }
    }
    assert_eq!(count, 72);
}
