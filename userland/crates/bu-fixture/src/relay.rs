//! A bad network for datagrams: a relay between clients and a server that loses some, sends some
//! twice, keeps some back for a moment, and moves its clients to another address. What it does
//! follows from a number, so that a run can be repeated.
use std::{
    collections::HashMap,
    io,
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

/// What happens to datagrams, each in so many of a thousand.
#[derive(Clone, Copy, Debug, Default)]
pub struct Weather {
    pub lost: u64,
    pub twice: u64,
    pub late: u64,
}
pub struct Relay {
    /// Where clients send.
    pub address: SocketAddr,
    over: Arc<AtomicBool>,
    moves: Arc<AtomicUsize>,
}
/// A client, and the socket that stands for it.
struct Client {
    outer: UdpSocket,
    moves: usize,
}
impl Relay {
    pub fn new(server: SocketAddr, weather: Weather, seed: u64) -> io::Result<Self> {
        let any = SocketAddr::new(server.ip(), 0);
        let inner = UdpSocket::bind(any)?;
        inner.set_nonblocking(true)?;
        let relay = Self {
            address: inner.local_addr()?,
            over: Arc::default(),
            moves: Arc::default(),
        };
        let (over, moves) = (Arc::clone(&relay.over), Arc::clone(&relay.moves));
        thread::spawn(move || {
            let mut line = Line {
                weather,
                seed,
                late: Vec::new(),
            };
            let mut clients: HashMap<SocketAddr, Client> = HashMap::new();
            let mut room = vec![0; 65536];
            while !over.load(Relaxed) {
                let mut has_any = line.go_on(&inner, &clients);
                while let Ok((size, from)) = inner.recv_from(&mut room) {
                    has_any = true;
                    let now = moves.load(Relaxed);
                    if clients.get(&from).is_none_or(|own| own.moves != now) {
                        let Ok(outer) = UdpSocket::bind(any) else {
                            break;
                        };
                        let _ = outer.set_nonblocking(true);
                        clients.insert(from, Client { outer, moves: now });
                    }
                    line.pass(&inner, &clients, (from, Some(server)), &room[..size]);
                }
                let mut back = Vec::new();
                for (client, own) in &clients {
                    while let Ok((size, _)) = own.outer.recv_from(&mut room) {
                        back.push((*client, room[..size].to_vec()));
                    }
                }
                for (client, datagram) in back {
                    has_any = true;
                    line.pass(&inner, &clients, (client, None), &datagram);
                }
                if !has_any {
                    thread::sleep(Duration::from_micros(200));
                }
            }
        });
        Ok(relay)
    }
    /// From now on all clients seem to be somewhere else.
    pub fn move_clients(&self) {
        self.moves.fetch_add(1, Relaxed);
    }
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
    }
}
/// The client, and the server if the datagram goes there.
type Way = (SocketAddr, Option<SocketAddr>);
struct Line {
    weather: Weather,
    seed: u64,
    /// What comes later.
    late: Vec<(Instant, Way, Vec<u8>)>,
}
impl Line {
    fn chance(&mut self, of: u64) -> bool {
        const STEP: u64 = 6_364_136_223_846_793_005;
        self.seed = self.seed.wrapping_mul(STEP).wrapping_add(1);
        (self.seed >> 33) % 1000 < of
    }
    fn send(inner: &UdpSocket, clients: &HashMap<SocketAddr, Client>, way: Way, datagram: &[u8]) {
        // What does not go is lost, as it could be anywhere.
        let _ = match way {
            (client, None) => inner.send_to(datagram, client),
            (client, Some(server)) => clients[&client].outer.send_to(datagram, server),
        };
    }
    fn pass(
        &mut self,
        inner: &UdpSocket,
        clients: &HashMap<SocketAddr, Client>,
        way: Way,
        datagram: &[u8],
    ) {
        if self.chance(self.weather.lost) {
            return;
        }
        if self.chance(self.weather.twice) {
            Self::send(inner, clients, way, datagram);
        }
        if self.chance(self.weather.late) {
            let time = Instant::now() + Duration::from_millis(5);
            self.late.push((time, way, datagram.to_vec()));
            return;
        }
        Self::send(inner, clients, way, datagram);
    }
    fn go_on(&mut self, inner: &UdpSocket, clients: &HashMap<SocketAddr, Client>) -> bool {
        let now = Instant::now();
        let is_due = |own: &mut (Instant, Way, Vec<u8>)| own.0 <= now;
        let due: Vec<_> = self.late.extract_if(.., is_due).collect();
        for (_, way, datagram) in &due {
            Self::send(inner, clients, *way, datagram);
        }
        !due.is_empty()
    }
}
