//! Connect to the first of several addresses that answers (RFC 8305).
use std::{
    io,
    net::{SocketAddr, TcpStream},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// How long one attempt has before the next starts next to it (section 8).
pub const HEAD_START: Duration = Duration::from_millis(250);
/// More addresses than this of one name are left alone.
const MOST: usize = 32;

/// Which kinds of addresses a client takes, and which one it tries first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Family {
    /// Both, in the order of the resolver.
    #[default]
    Any,
    V4,
    V6,
    /// Both, with IPv4 first.
    First4,
    /// Both, with IPv6 first.
    First6,
}

impl Family {
    /// Whether an address is of a kind that the client takes.
    pub fn has(self, address: &SocketAddr) -> bool {
        match self {
            Self::V4 => address.is_ipv4(),
            Self::V6 => address.is_ipv6(),
            _ => true,
        }
    }
    /// The addresses to try, one of each kind in turn (section 4).
    pub fn order(self, addresses: &[SocketAddr]) -> Vec<SocketAddr> {
        let (four, six): (Vec<SocketAddr>, _) =
            addresses.iter().partition(|address| address.is_ipv4());
        let four_first = match self {
            Self::V4 => return four,
            Self::V6 => return six,
            Self::First4 => true,
            Self::First6 => false,
            Self::Any => addresses.first().is_some_and(SocketAddr::is_ipv4),
        };
        let (first, second) = if four_first { (four, six) } else { (six, four) };
        let rest = second.get(first.len()..).unwrap_or_default().to_vec();
        let left = first.get(second.len()..).unwrap_or_default().to_vec();
        let mut out: Vec<_> = first
            .iter()
            .zip(&second)
            .flat_map(|(a, b)| [*a, *b])
            .collect();
        out.extend(left);
        out.extend(rest);
        out
    }
}

/// Connect to the addresses in this order. Each gets `pause` before the next
/// one starts, or less when it fails. The limit is for all of them together.
/// An attempt that comes too late closes its connection.
pub fn race(
    addresses: &[SocketAddr],
    pause: Duration,
    limit: Option<Duration>,
) -> io::Result<TcpStream> {
    let connect = |address, limit| {
        let stream = super::connect(address, limit)?;
        // Only a speedup, so a system without it is no reason to stop.
        let _ = stream.set_nodelay(true);
        Ok(stream)
    };
    race_by(connect, addresses, pause, limit)
}
/// The same, with a way of one's own to connect to an address.
pub fn race_by<T, F>(
    connect: F,
    addresses: &[SocketAddr],
    pause: Duration,
    limit: Option<Duration>,
) -> io::Result<T>
where
    T: Send + 'static,
    F: Fn(SocketAddr, Option<Duration>) -> io::Result<T> + Clone + Send + 'static,
{
    if let [only] = addresses {
        return connect(*only, limit);
    }
    let end = limit.and_then(|limit| Instant::now().checked_add(limit));
    let left = || end.map(|end| end.saturating_duration_since(Instant::now()));
    let (send, receive) = mpsc::channel();
    let mut last = io::Error::other("no address");
    let mut waiting = 0;
    let mut addresses = addresses.iter().take(MOST).copied().peekable();
    loop {
        if left().is_some_and(|left| left.is_zero()) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if let Some(address) = addresses.next() {
            let (send, time) = (send.clone(), left());
            let own = connect.clone();
            let attempt = move || {
                let _ = send.send(own(address, time));
            };
            match thread::Builder::new().spawn(attempt) {
                Ok(_) => waiting += 1,
                // Without another thread, the attempts take turns.
                Err(_) => match connect(address, left()) {
                    Ok(stream) => return Ok(stream),
                    Err(error) => last = error,
                },
            }
        }
        if waiting == 0 {
            if addresses.peek().is_none() {
                return Err(last);
            }
            continue;
        }
        let more = addresses.peek().map(|_| pause);
        let result = match more.into_iter().chain(left()).min() {
            Some(time) => receive.recv_timeout(time).ok(),
            None => receive.recv().ok(),
        };
        match result {
            Some(Ok(stream)) => return Ok(stream),
            Some(Err(error)) => {
                waiting -= 1;
                last = error;
            }
            None => {}
        }
    }
}

#[test]
fn families_take_turns() {
    let list = |text: &str| -> Vec<SocketAddr> {
        text.split(' ')
            .filter(|word| !word.is_empty())
            .map(|word| SocketAddr::new(word.parse().unwrap(), 9))
            .collect()
    };
    let all = list("::1 ::2 ::3 127.0.0.1 127.0.0.2");
    for (family, want) in [
        (Family::Any, "::1 127.0.0.1 ::2 127.0.0.2 ::3"),
        (Family::First4, "127.0.0.1 ::1 127.0.0.2 ::2 ::3"),
        (Family::V4, "127.0.0.1 127.0.0.2"),
        (Family::V6, "::1 ::2 ::3"),
    ] {
        assert_eq!(family.order(&all), list(want));
    }
    assert_eq!(
        Family::First6.order(&list("127.0.0.1 127.0.0.2 ::1")),
        list("::1 127.0.0.1 127.0.0.2")
    );
}

#[test]
fn a_silent_address_does_not_hold_up_the_next() {
    use std::net::{Ipv4Addr, TcpListener};
    // Fill the queue of a listener that never accepts, so that further
    // attempts to connect get no answer.
    let quiet = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let silent = quiet.local_addr().unwrap();
    let mut held = Vec::new();
    let full = |address| TcpStream::connect_timeout(&address, Duration::from_millis(200));
    while let Ok(stream) = full(silent) {
        held.push(stream);
        assert!(held.len() < 10_000);
    }
    let open = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let good = open.local_addr().unwrap();
    let limit = Some(Duration::from_secs(20));
    let start = Instant::now();
    let stream = race(&[silent, good], Duration::from_millis(50), limit).unwrap();
    assert_eq!(stream.peer_addr().unwrap(), good);
    assert!(start.elapsed() < Duration::from_secs(10));
    drop(open);
    // A refusal starts the next attempt at once and is what a failure reports.
    let error = race(&[good, good], Duration::from_secs(60), limit).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
    // The lookup of a name can use up the time.
    let error = race(&[silent], HEAD_START, Some(Duration::ZERO)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    let limit = Some(Duration::from_millis(100));
    let error = race(&[silent, silent], Duration::from_millis(10), limit).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}
