//! Both sides of connections, over a network that exists only here, with a
//! clock that the tests move.
use super::*;
use crate::packet::Draft;
use crate::server::{First, Host};
use bu_tls::fixture::{self, Site};
use bu_tls::quic::{Client, Side};
use bu_tls::{Authorities, Settings, Trust};

const MS: Duration = Duration::from_millis(1);

/// What happens to datagrams, in thousandths of them.
#[derive(Clone, Copy, Default)]
struct Weather {
    lost: u64,
    twice: u64,
    late: u64,
    broken: u64,
    /// The largest datagram that arrives.
    most: usize,
}
struct Peer<'a> {
    connection: Connection,
    tls: Box<dyn Side + 'a>,
    error: Option<io::Error>,
}
impl Peer<'_> {
    fn take(&mut self, now: Instant, data: &mut [u8]) {
        self.take_by(now, data, None);
    }
    fn take_by(&mut self, now: Instant, data: &mut [u8], way: Option<Way>) {
        self.connection.receive_by(now, data, way);
        self.shake(now);
    }
    fn shake(&mut self, now: Instant) {
        while let Some((level, data)) = self.connection.crypto() {
            match self.tls.read(level, &data) {
                Ok(events) => {
                    for event in events {
                        self.connection.apply(now, event);
                    }
                }
                Err(error) => {
                    self.connection.refuse(bu_tls::quic::code(&error));
                    self.error = Some(error);
                    return;
                }
            }
        }
    }
}
struct Net<'a> {
    now: Instant,
    client: Peer<'a>,
    server: Option<Peer<'a>>,
    host: Host,
    /// Where the client seems to be, and whether it gets more names.
    place: SocketAddr,
    has_names: bool,
    weather: Weather,
    seed: u64,
    /// The time it takes to get to the other side, and what a datagram adds.
    way: Duration,
    slow: Duration,
    /// How late both sides look at the time now and then.
    lag: Duration,
    /// When the line of each direction is free again.
    free: [Instant; 2],
    /// What is on its way to the server and to the client.
    flying: Vec<(Instant, u64, bool, Vec<u8>)>,
    count: u64,
}
fn site() -> Site<'static> {
    let mut site = Site::default();
    site.protocols = &[b"h3"];
    site
}
impl<'a> Net<'a> {
    fn new(
        roots: &'a Authorities,
        name: &'static str,
        host: Host,
        weather: Weather,
        seed: u64,
    ) -> Self {
        let now = Instant::now();
        let mut connection = Connection::start(now).unwrap();
        let settings = Settings {
            trust: Trust::Only(roots),
            protocols: &[b"h3"],
            ..Settings::default()
        };
        let parameters = connection.parameters();
        let (tls, events) = Client::start(name.as_bytes(), settings, &parameters).unwrap();
        for event in events {
            connection.apply(now, event);
        }
        let tls = Box::new(tls);
        Self {
            now,
            client: Peer {
                connection,
                tls,
                error: None,
            },
            server: None,
            host,
            place: "192.0.2.1:5".parse().unwrap(),
            has_names: true,
            weather,
            seed,
            way: 20 * MS,
            slow: Duration::from_micros(10),
            lag: Duration::ZERO,
            free: [now; 2],
            flying: Vec::new(),
            count: 0,
        }
    }
    fn chance(&mut self, of: u64) -> bool {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.seed >> 33) % 1000 < of
    }
    fn post(&mut self, to_server: bool, data: &[u8]) {
        let free = &mut self.free[usize::from(to_server)];
        *free = (*free).max(self.now) + self.slow;
        let mut time = *free + self.way;
        if data.len() > self.weather.most.max(1200) || self.chance(self.weather.lost) {
            return;
        }
        if self.chance(self.weather.late) {
            time += self.way / 2;
        }
        let mut data = data.to_vec();
        if self.chance(self.weather.broken) {
            let at = self.seed as usize % data.len();
            data[at] ^= 0x20;
        }
        let times = 1 + u64::from(self.chance(self.weather.twice));
        for _ in 0..times {
            self.count += 1;
            self.flying
                .push((time, self.count, to_server, data.clone()));
        }
    }
    /// Let everything that is due happen, and move the clock to what is next.
    fn step(&mut self) {
        let mut out = Vec::new();
        for to_server in [true, false] {
            let mut is_first = true;
            loop {
                let side = if to_server {
                    Some(&mut self.client)
                } else {
                    self.server.as_mut()
                };
                let Some(side) = side else {
                    break;
                };
                if std::mem::take(&mut is_first) {
                    side.connection.tick(self.now);
                }
                if !side.connection.send(self.now, &mut out) {
                    // Nobody is to ask again at once.
                    let wake = side.connection.wake();
                    assert!(wake.is_none_or(|wake| wake > self.now), "due for ever");
                    break;
                }
                // What goes to an address that the client has left is gone.
                let to = self.server.as_ref().and_then(|own| own.connection.to());
                if to_server || to.is_some_and(|to| to.peer == self.place) {
                    let data = out.clone();
                    self.post(to_server, &data);
                }
            }
        }
        let next = self.flying.iter().map(|f| f.0).min();
        let sides = [Some(&self.client), self.server.as_ref()];
        let wakes = sides
            .into_iter()
            .flatten()
            .filter_map(|s| s.connection.wake());
        let time = wakes.chain(next).min().unwrap_or(self.now + 100 * MS);
        self.now = time.max(self.now + Duration::from_micros(1));
        if !self.lag.is_zero() && self.chance(200) {
            self.now += self.lag;
        }
        let now = self.now;
        let (mut here, rest): (Vec<_>, _) = std::mem::take(&mut self.flying)
            .into_iter()
            .partition(|f| f.0 <= now);
        self.flying = rest;
        here.sort();
        for (_, _, to_server, mut data) in here {
            if !to_server {
                self.client.take(now, &mut data);
                continue;
            }
            let way = Way {
                peer: self.place,
                local: None,
            };
            if let Some(server) = &mut self.server {
                server.take_by(now, &mut data, Some(way));
                if self.has_names {
                    self.host.tend(&mut server.connection).unwrap();
                }
            } else {
                match self.host.meet(now, &mut data, way).unwrap() {
                    First::Reply(reply) => self.post(false, &reply),
                    First::Accept(connection) => {
                        let tls = fixture::quic::Server::new(&site(), connection.parameters());
                        let mut peer = Peer {
                            connection: *connection,
                            tls: Box::new(tls),
                            error: None,
                        };
                        peer.shake(now);
                        self.server = Some(peer);
                    }
                    First::Nothing => {}
                }
            }
        }
    }
    fn server(&mut self) -> &mut Connection {
        &mut self.server.as_mut().unwrap().connection
    }
    fn until(&mut self, limit: Duration, mut done: impl FnMut(&mut Self) -> bool) -> bool {
        let end = self.now + limit;
        while !done(self) {
            if self.now > end || self.client.connection.fault().is_some() {
                return false;
            }
            self.step();
        }
        true
    }
    fn meet(&mut self) {
        let met = self.until(Duration::from_secs(60), |net| {
            let server = net.server.as_ref();
            net.client.connection.confirmed && server.is_some_and(|s| s.connection.complete)
        });
        assert!(met, "{:?}", self.client.connection.fault());
    }
}
/// A server that sends each client away once, or that does not.
fn host(retries: bool) -> Host {
    Host {
        retries,
        ..Host::for_tests()
    }
}
fn roots() -> Authorities {
    let raw = fixture::identity();
    Authorities::read(&raw).unwrap()
}
fn text(count: usize) -> Vec<u8> {
    (0..count).map(|i| (i * 31 % 251) as u8).collect()
}

/// Send a request and a reply of these sizes, and return how long that took.
fn talk(net: &mut Net, up: usize, down: usize) -> Duration {
    let start = net.now;
    let (up, down) = (text(up), text(down));
    let id = net.client.connection.open_stream(true).unwrap();
    let (mut sent, mut replied) = (0, 0);
    let (mut asked, mut answer) = (Vec::new(), Vec::new());
    let mut end = false;
    while !end {
        let pour = |side: &mut Connection, data: &[u8], sent: &mut usize| {
            let count = side.room(id).min(data.len() - *sent);
            side.write(id, &data[*sent..*sent + count]);
            *sent += count;
            if *sent == data.len() && count > 0 {
                side.finish(id);
            }
        };
        pour(&mut net.client.connection, &up, &mut sent);
        if net.server.is_some() {
            while net.server().accept().is_some() {}
            net.server().read(id, &mut asked);
            if asked.len() == up.len() {
                pour(net.server(), &down, &mut replied);
            }
        }
        loop {
            match net.client.connection.read(id, &mut answer) {
                Read::Data => {}
                Read::Wait => break,
                Read::End => {
                    end = true;
                    break;
                }
                Read::Reset(code) => panic!("{code}"),
            }
        }
        assert_eq!(net.client.connection.fault(), None);
        assert!(net.now - start < Duration::from_secs(600));
        net.step();
    }
    assert!(asked == up && answer == down);
    net.now - start
}

#[test]
fn over_a_good_network() {
    let roots = roots();
    for retries in [false, true] {
        let mut net = Net::new(&roots, "localhost", host(retries), Weather::default(), 1);
        net.meet();
        // Less than what one round trip for each window would take.
        let time = talk(&mut net, 500_000, 4_000_000);
        assert!(time < Duration::from_secs(1), "{time:?}");
        // The keys change on both sides without anyone noticing.
        let before = net.client.connection.turn;
        net.client.connection.change_keys();
        talk(&mut net, 100_000, 1000);
        assert!(net.client.connection.turn != before);
        assert!(net.server().turn != before);
        net.until(Duration::from_secs(1), |_| false);
        net.server().change_keys();
        talk(&mut net, 1000, 100_000);
        assert_eq!(net.client.connection.turn, before);
        // Nothing of the streams stays.
        net.until(Duration::from_secs(1), |_| false);
        assert!(net.client.connection.streams.is_empty());
        assert!(net.server().streams.is_empty());
        assert_eq!(net.client.connection.flying, 0);
        net.client.connection.close(7, true);
        net.until(Duration::from_secs(1), |net| net.server().fault().is_some());
        let want = Fault::Closed {
            code: 7,
            application: true,
        };
        assert_eq!(net.server().fault(), Some(want));
    }
}

/// A network that only changes the order of datagrams is hardly slower than a good one.
#[test]
fn datagrams_out_of_order() {
    let roots = roots();
    let time = |late| {
        let weather = Weather {
            late,
            ..Weather::default()
        };
        let mut net = Net::new(&roots, "localhost", host(false), weather, 1);
        net.meet();
        talk(&mut net, 1000, 4_000_000)
    };
    let (good, late) = (time(0), time(200));
    assert!(late < 2 * good, "{late:?} instead of {good:?}");
}
/// Everything arrives over a network that loses, repeats, delays, and damages
/// datagrams.
#[test]
fn over_a_bad_network() {
    let roots = roots();
    for seed in 0..12 {
        let weather = Weather {
            lost: seed % 4 * 60,
            twice: 30,
            late: 50,
            broken: 20,
            most: 1452,
        };
        let mut net = Net::new(&roots, "localhost", host(seed % 2 > 0), weather, seed);
        net.lag = seed as u32 / 4 * 60 * MS;
        net.meet();
        net.client.connection.change_keys();
        talk(&mut net, 100_000, 200_000);
        net.server().change_keys();
        talk(&mut net, 100, 100_000);
    }
}

/// Larger datagrams are in use where the path has room for them.
#[test]
fn the_size_of_the_path() {
    let roots = roots();
    for (most, want) in [(1300, 1200), (1452, 1452), (9000, 8952), (65535, 16336)] {
        let weather = Weather {
            most,
            ..Weather::default()
        };
        let mut net = Net::new(&roots, "localhost", host(false), weather, 1);
        net.meet();
        talk(&mut net, 1_000_000, 10);
        assert_eq!(net.client.connection.path.size, want);
        // A time in which nothing arrives does not end the search.
        net.weather.lost = 1000;
        let id = net.client.connection.open_stream(true).unwrap();
        net.client.connection.write(id, &[1; 5000]);
        net.until(Duration::from_secs(3), |_| false);
        assert_eq!(net.client.connection.path.size, 1200);
        net.weather.lost = 0;
        talk(&mut net, 9_000_000, 10);
        assert_eq!(net.client.connection.path.size, want);
        // The path gets smaller without a word.
        net.weather.most = 1200;
        talk(&mut net, 200_000, 10);
        assert_eq!(net.client.connection.path.size, 1200);
    }
}

#[test]
fn endings() {
    let roots = roots();
    let mut net = Net::new(
        &roots,
        "localhost",
        Host {
            version: 0x6b33_43cf,
            ..host(false)
        },
        Weather::default(),
        1,
    );
    net.until(Duration::from_secs(5), |_| false);
    assert_eq!(net.client.connection.fault(), Some(Fault::Versions));

    // The server forgets the connection.
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    let now = net.now;
    let reset = net.host.reset(&net.server.as_ref().unwrap().connection);
    let mut other = reset.clone();
    *other.last_mut().unwrap() ^= 1;
    net.client.take(now, &mut other);
    assert_eq!(net.client.connection.fault(), None);
    net.client.take(now, &mut reset.clone());
    assert_eq!(net.client.connection.fault(), Some(Fault::Reset));

    // The network is gone.
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    // A quiet connection stays.
    assert!(!net.until(Duration::from_secs(200), |_| false));
    assert_eq!(net.client.connection.fault(), None);
    net.weather.lost = 1000;
    net.until(Duration::from_secs(100), |_| false);
    assert_eq!(net.client.connection.fault(), Some(Fault::Idle));

    // Without trust, the server learns why.
    let mut net = Net::new(&roots, "other", host(false), Weather::default(), 1);
    net.until(Duration::from_secs(5), |_| false);
    assert!(net.client.error.is_some());
    net.client.connection.over = None;
    net.until(Duration::from_secs(1), |_| false);
    let want = Fault::Closed {
        code: 0x100 + 42,
        application: false,
    };
    assert_eq!(net.server().fault(), Some(want));
}

#[test]
fn streams_that_end_early() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    let second = Duration::from_secs(1);
    let id = net.client.connection.open_stream(true).unwrap();
    net.client.connection.write(id, &text(5000));
    net.until(second, |_| false);
    // The server refuses the rest, and sends its answer all the same.
    net.server().stop_stream(id, 9);
    net.server().write(id, b"no");
    net.server().finish(id);
    net.until(second, |_| false);
    assert_eq!(net.client.connection.refused(id), Some(9));
    let mut out = Vec::new();
    assert_eq!(net.client.connection.read(id, &mut out), Read::Data);
    assert_eq!(net.client.connection.read(id, &mut out), Read::End);
    assert_eq!(out, b"no");
    net.until(second, |_| false);
    assert!(net.server().streams.is_empty());
    assert!(net.client.connection.streams.is_empty());
    // A reset takes the place of what is missing, and its bytes count.
    let id = net.client.connection.open_stream(true).unwrap();
    net.client.connection.write(id, &text(5000));
    net.until(second, |_| false);
    net.client.connection.reset_stream(id, 5);
    net.until(second, |_| false);
    assert_eq!(net.server().read(id, &mut out), Read::Reset(5));
    let server = net.server();
    assert_eq!(server.arrived, 10_000);
}

/// A stream whose reader is away holds up no other one, and all that send get
/// their turn.
#[test]
fn streams_at_the_same_time() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    let client = &mut net.client.connection;
    let ids: Vec<u64> = (0..3).filter_map(|_| client.open_stream(true)).collect();
    let part = text(WINDOW as usize / 8);
    for &id in &ids {
        for at in 0..8 {
            let offset = (at * part.len()) as u64;
            client.arrive(id, offset, &part, false).unwrap();
        }
    }
    let over = client.arrive(ids[2], WINDOW, b"a", false).unwrap_err();
    assert_eq!(
        over,
        Fault::Broken(code::FLOW_CONTROL, "too much for a stream")
    );
    let size = 2_000_000;
    for &id in &ids {
        client.write(id, &text(size));
    }
    let count = |net: &Net, id| {
        let stream = &net.client.connection.streams[&id];
        stream.send.as_ref().unwrap().sent()
    };
    net.until(Duration::from_secs(9), |net| count(net, ids[0]) > 900_000);
    let least = ids.iter().map(|id| count(&net, *id)).min().unwrap();
    assert!((800_000..size as u64).contains(&least), "{least}");
}

/// A side ends the connection when the other one breaks a rule.
#[test]
fn broken_rules() {
    let roots = roots();
    let big = {
        let mut frame = vec![0x0c, 3];
        crate::put(&mut frame, WINDOW);
        [frame, vec![1]].concat()
    };
    for (frames, code) in [
        (&b""[..], code::PROTOCOL),
        (b"\x02\x40\xff\x00\x00\x00", code::PROTOCOL), // never sent
        (b"\x08\x01a", code::STREAM_LIMIT),            // it goes both ways
        (b"\x08\x02a", code::STREAM_STATE),            // the client's own
        (b"\x08\x00a", code::STREAM_STATE),            // no one opened it
        (b"\x0a\x41\x93\x00", code::STREAM_LIMIT),     // the stream after 100
        (b"\x11\x03\x05", code::STREAM_STATE),
        (b"\x05\x03\x05", code::STREAM_STATE),
        (&big, code::FLOW_CONTROL),
        (
            b"\x04\x03\x00\xc0\x00\x00\x00\x01\x00\x00\x00",
            code::FLOW_CONTROL,
        ),
        (b"\x0b\x03\x01a\x0e\x03\x05\x01a", code::FINAL_SIZE),
        (b"\x06\x80\x05\x00\x00\x01a", code::CRYPTO_BUFFER),
        (b"\x19\x00", code::PROTOCOL), // it has no connection ID
        (
            b"\x18\x01\x00\x01a0123456789abcdef\x18\x02\x00\x01b0123456789abcdef",
            code::ID_LIMIT,
        ),
        (
            b"\x18\x01\x00\x01a0123456789abcdef\x18\x01\x00\x01b0123456789abcdef",
            code::PROTOCOL,
        ),
        (b"\x1f", code::FRAME_ENCODING),
    ] {
        let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
        net.has_names = false;
        net.meet();
        let now = net.now;
        let client = &mut net.client.connection;
        let result = client.frames(now, (Level::Application, false), 1000, frames);
        match result {
            Err(Fault::Broken(got, _)) => assert_eq!(got, code, "{frames:x?}"),
            other => panic!("{frames:x?} {other:?}"),
        }
    }
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.has_names = false;
    let now = net.now;
    let client = &mut net.client.connection;
    // Frames that need the application's keys, in an Initial packet.
    assert!(client
        .frames(now, (Level::Initial, false), 0, b"\x10\x05")
        .is_err());
    // A connection ID can take the place of the first one.
    net.meet();
    let client = &mut net.client.connection;
    let frame = b"\x18\x01\x01\x01a0123456789abcdef";
    client
        .frames(now, (Level::Application, false), 1000, frame)
        .unwrap();
    assert_eq!(client.theirs.list[0].1, b"a");
    assert!(client.controls.contains(&Control::Retire(0)));
}

/// A packet with early data in it.
fn early_packet(server: &Connection, number: u64, frames: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let from = server.chosen.as_deref().unwrap();
    let ids = (&server.first[..], from);
    let draft = Draft::begin(&mut out, Level::Handshake, ids, &[], (number, None), false);
    out[0] ^= 0x30;
    out.extend(frames);
    draft.pad(&mut out, 0);
    draft.seal(&mut out, &Keys::initial(b"early").0);
    out
}
/// A client sends as much as its window lets it along with the end of the handshake, and the server
/// can get all of that before it looks at any. Nothing of it is lost.
#[test]
fn a_burst_behind_the_handshake() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    assert!(net.until(Duration::from_secs(9), |net| net.client.connection.complete));
    let body = text(40_000);
    let client = &mut net.client.connection;
    client.congestion.window = 60_000.0;
    let id = client.open_stream(true).unwrap();
    client.write(id, &body);
    let way = Some(Way {
        peer: net.place,
        local: None,
    });
    let server = net.server.as_mut().unwrap();
    let mut out = Vec::new();
    for ms in 0..60 {
        while client.send(net.now + ms * MS, &mut out) {
            server.connection.receive_by(net.now, &mut out, way);
        }
    }
    assert!(!server.connection.complete);
    server.shake(net.now);
    while server.connection.accept().is_some() {}
    let mut here = Vec::new();
    while server.connection.read(id, &mut here) == Read::Data {}
    assert!(here == body, "{} bytes", here.len());
}
/// Early data counts from its keys on until a while after the handshake, wherever the client is.
/// It is only early for one that has shown its address.
#[test]
fn early_data() {
    let roots = roots();
    let start = || {
        let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
        let mut out = Vec::new();
        assert!(net.client.connection.send(net.now, &mut out));
        let way = Way {
            peer: net.place,
            local: None,
        };
        let First::Accept(server) = net.host.meet(net.now, &mut out, way).unwrap() else {
            panic!("no connection");
        };
        (
            net.now,
            server,
            Event::Early(Box::new(Keys::initial(b"early").0)),
        )
    };
    let (now, mut server, keys) = start();
    let mut text = Vec::new();
    let way = server.way;
    let mut give = |server: &mut Connection, now, number, frames: &[u8]| {
        let mut packet = early_packet(server, number, frames);
        server.receive_by(now, &mut packet, way);
        text.clear();
        while server.accept().is_some() {}
        let _ = server.read(0, &mut text);
        assert_eq!(server.fault(), None);
        text.clone()
    };
    assert_eq!(give(&mut server, now, 0, b"\x0a\x00\x03one"), b"");
    server.apply(now, keys);
    // What came ahead of its keys was kept.
    assert_eq!(give(&mut server, now, 1, b"\x0e\x00\x03\x03two"), b"onetwo");
    assert!(!server.is_early());
    server.validated = true;
    assert!(server.is_early());
    server.complete = false;
    server.apply(now, Event::Done);
    assert!(!server.is_early());
    assert_eq!(give(&mut server, now, 2, b"\x0e\x00\x06\x03six"), b"six");
    let late = now + 4 * server.trip.patience();
    assert_eq!(give(&mut server, late, 3, b"\x0e\x00\x09\x04late"), b"");
    assert!(server.ahead.is_none() && server.fault().is_none());

    // What cannot be there ahead of the handshake (RFC 9000 section 12.5).
    for frame in [&b"\x02\x00\x00\x00\x00"[..], b"\x06\x00\x01a", b"\x19\x00"] {
        let (now, mut server, keys) = start();
        server.apply(now, keys);
        let mut packet = early_packet(&server, 0, frame);
        server.receive(now, &mut packet);
        let fault = server.fault();
        assert!(
            matches!(fault, Some(Fault::Broken(code::PROTOCOL, _))),
            "{frame:x?} {fault:?}"
        );
    }
    // Without keys for it, nothing of it counts, and data of later has to wait for the end of the
    // handshake.
    let (now, mut server, _) = start();
    server.apply(
        now,
        Event::Keys(Level::Handshake, Box::new(Keys::initial(b"any"))),
    );
    give(&mut server, now, 0, b"\x0a\x00\x03one");
    assert!(server.early.is_empty());
}

/// The token of a Retry can fill a datagram, and then this side has no room for
/// what it has to say.
#[test]
fn long_tokens() {
    let roots = roots();
    for (size, good) in [(100, true), (944, true), (945, false), (1160, false)] {
        let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
        let (now, client) = (net.now, &mut net.client.connection);
        let mut out = Vec::new();
        client.send(now, &mut out);
        let mut retry = [&b"\xf0\0\0\0\x01\0\x08a server"[..], &vec![b'a'; size]].concat();
        retry.extend(bu_tls::quic::retry_tag(&client.first, &retry));
        client.receive(now, &mut retry);
        assert_eq!(client.retry.is_some(), good, "{size}");
        client
            .frames(now, (Level::Initial, false), 0, b"\x01")
            .unwrap();
        while client.send(now, &mut out) {
            assert!(out.len() <= SMALLEST);
        }
    }
}

/// Datagrams of an attacker neither stop a connection nor crash it.
#[test]
fn hostile_datagrams() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 9);
    let now = net.now;
    let mut hello = Vec::new();
    net.client.connection.send(now, &mut hello);
    for round in 0..3000 {
        let mut data = hello.clone();
        let count = 1 + net.seed as usize % 5;
        for _ in 0..count {
            net.chance(0);
            let at = (net.seed >> 40) as usize % if round % 2 == 0 { 40 } else { data.len() };
            data[at] = (net.seed >> 33) as u8;
        }
        data.truncate(1 + (net.seed >> 20) as usize % data.len());
        net.client.take(now, &mut data);
        let way = Way {
            peer: net.place,
            local: None,
        };
        net.host.meet(now, &mut data, way).unwrap();
    }
    net.meet();
    assert!(talk(&mut net, 10, 10) < Duration::from_secs(1));
}

/// A client goes to another address in the middle of a reply, to another port,
/// and back, over a network that loses datagrams. Nobody else gets much, and the
/// two sides have new names for each other.
#[test]
fn a_client_that_moves() {
    let roots = roots();
    for seed in 0..4 {
        let weather = Weather {
            lost: seed * 30,
            ..Weather::default()
        };
        let mut net = Net::new(&roots, "localhost", host(false), weather, seed);
        net.meet();
        let id = net.client.connection.open_stream(true).unwrap();
        net.client.connection.write(id, b"question");
        net.client.connection.finish(id);
        net.until(Duration::from_secs(9), |net| {
            net.server().accept() == Some(id)
        });
        let whole = text(3_000_000);
        net.server().write(id, &whole);
        net.server().finish(id);
        let mut got = Vec::new();
        let places = ["198.51.100.7:5", "198.51.100.7:6", "192.0.2.1:5"];
        let mut last = net.client.connection.theirs.list[0].1.clone();
        for (part, place) in places.into_iter().enumerate() {
            // At least one name is there for each move once the last one is gone.
            let more = net.until(Duration::from_secs(60), |net| {
                net.client.connection.read(id, &mut got);
                got.len() > part * 700_000 && net.client.connection.theirs.list.len() > 1
            });
            assert!(more);
            net.place = place.parse().unwrap();
            // A client that knows that it moves goes by another name.
            let theirs = &mut net.client.connection.theirs;
            let old = theirs.list.remove(0);
            net.client
                .connection
                .controls
                .insert(Control::Retire(old.0));
            assert_ne!(net.client.connection.theirs.list[0].1, last);
            last = net.client.connection.theirs.list[0].1.clone();
            // It says something from there, if only that it got something.
            net.client.connection.controls.insert(Control::Ping);
        }
        let done = net.until(Duration::from_secs(60), |net| {
            net.client.connection.read(id, &mut got) == Read::End
        });
        assert!(done && got == whole, "{seed}");
        let place = net.place;
        net.until(Duration::from_secs(9), |net| net.server().tried.is_none());
        let server = net.server();
        assert_eq!(server.way.map(|way| way.peer), Some(place));
        assert!(server.validated && server.names.len() == 2);
        assert_eq!(server.fault(), None);
    }
}

/// Someone sends a packet of a client on from another address. It gets three
/// times that at most, and the client goes on where it was.
#[test]
fn a_packet_from_elsewhere() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    let id = net.client.connection.open_stream(true).unwrap();
    net.client.connection.write(id, b"question");
    net.until(Duration::from_secs(9), |net| {
        net.server().accept() == Some(id)
    });
    let (now, home) = (net.now, net.place);
    net.client.connection.controls.insert(Control::Ping);
    let mut packet = Vec::new();
    assert!(net.client.connection.send(now, &mut packet));
    let elsewhere = Way {
        peer: "203.0.113.9:5".parse().unwrap(),
        local: None,
    };
    let size = packet.len();
    let server = net.server();
    server.write(id, &text(500_000));
    server.receive_by(now, &mut packet, Some(elsewhere));
    assert_eq!(server.way, Some(elsewhere));
    // Nobody showed to be there.
    assert_eq!(server.way().map(|way| way.peer), Some(home));
    let (mut out, mut sent, mut time) = (Vec::new(), 0, now);
    while server.tried.is_some() {
        while server.send(time, &mut out) {
            if server.to() == Some(elsewhere) {
                sent += out.len();
            }
        }
        assert!(sent <= 3 * size, "{sent} {size}");
        time = server.wake().unwrap();
        server.tick(time);
    }
    assert_eq!(server.way.map(|way| way.peer), Some(home));
    assert!(server.validated && sent <= 3 * size);
    // An answer to a question from there goes there, and changes nothing.
    let question = (vec![[7; 8]], Some(elsewhere), 40);
    server.answers.push_back(question);
    assert!(server.send(time, &mut out));
    assert!(out.len() <= 120 && server.to() == Some(elsewhere));
    assert_eq!(server.way.map(|way| way.peer), Some(home));
}

/// A server that does not know where its client is sends three times what came
/// at most, and a token of the last time saves the client that wait.
#[test]
fn before_the_address_is_known() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    let (now, mut hello) = (net.now, Vec::new());
    net.client.connection.send(now, &mut hello);
    let way = Way {
        peer: net.place,
        local: None,
    };
    let First::Accept(mut server) = net.host.meet(now, &mut hello.clone(), way).unwrap() else {
        panic!("no connection");
    };
    let certificates = Event::Send(Level::Initial, text(20_000));
    server.apply(now, certificates);
    let (mut out, mut sent) = (Vec::new(), 0);
    while server.send(now, &mut out) {
        sent += out.len();
    }
    assert!((3000..=3600).contains(&sent), "{sent}");
    // The end of the connection counts too.
    server.close(1, false);
    server.send(now, &mut out);
    assert!(sent + out.len() <= 3600, "{sent} {}", out.len());
    // Small ones, and those of nobody, get nothing.
    for size in [1100, 0] {
        let mut part = hello[..size].to_vec();
        let met = net.host.meet(now, &mut part, way).unwrap();
        assert!(matches!(met, First::Nothing));
    }
    hello[100] ^= 1;
    let met = net.host.meet(now, &mut hello, way).unwrap();
    assert!(matches!(met, First::Nothing));
}

/// However many challenges there are in a datagram, the address that it seems to
/// come from gets three times its size, also when the client seems to be there.
#[test]
fn many_challenges() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    let (now, home) = (net.now, net.place);
    let server = net.server();
    while server.send(now, &mut Vec::new()) {}
    let elsewhere = Way {
        peer: "203.0.113.9:5".parse().unwrap(),
        local: None,
    };
    let four = b"\x1a01234567".repeat(4);
    let mut number = 1000;
    for (size, moves) in [(73, false), (400, false), (400, true), (73, true)] {
        let (mut out, mut sent, mut came) = (Vec::new(), 0, 0);
        for _ in 0..5 {
            (server.came, server.is_asked) = ((Some(elsewhere), size), false);
            server
                .frames(now, (Level::Application, false), number, &four)
                .unwrap();
            number += 1;
            came += size;
            if server.way == Some(elsewhere) {
                server.counts.0 += size;
            } else if moves {
                server.moved(now).unwrap();
            }
            while server.send(now, &mut out) {
                if server.to() == Some(elsewhere) {
                    sent += out.len();
                }
            }
        }
        assert!(sent > came && sent <= 3 * came, "{sent} {came}");
        server.back();
        assert_eq!(server.way.map(|way| way.peer), Some(home));
    }
}

/// A server that has more to do than it may do now sleeps until it can do some of
/// it, whatever its client leaves out.
#[test]
fn a_client_that_acknowledges_nothing() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    let id = net.client.connection.open_stream(true).unwrap();
    net.client.connection.write(id, b"question");
    net.until(Duration::from_secs(9), |net| {
        net.server().accept() == Some(id)
    });
    let mut time = net.now;
    let server = net.server();
    let remote = server.remote.as_mut().unwrap();
    (remote.delay, remote.idle) = (Duration::from_millis(16383), Duration::from_secs(10));
    server.write(id, &text(500_000));
    let mut count = 0;
    while server.fault().is_none() {
        server.tick(time);
        while server.send(time, &mut Vec::new()) {}
        if count == 0 {
            // The window is full, and all that comes now is a PING.
            assert!(server.full && server.waiting(u8::MAX) > 0);
            (server.active, server.asked) = (time, false);
        }
        if let Some(wake) = server.wake() {
            assert!(wake > time, "due after {count} turns");
            time = wake;
        }
        count += 1;
    }
    assert!(
        server.fault() == Some(Fault::Idle) && count < 100,
        "{count}"
    );
}

/// A server that looks so late that two of its times have passed does what both want. Else the
/// second one stays due where the window has no room for what got lost.
#[test]
fn a_server_that_looks_late() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    let id = net.client.connection.open_stream(true).unwrap();
    net.client.connection.write(id, b"question");
    net.until(Duration::from_secs(9), |net| {
        net.server().accept() == Some(id)
    });
    let now = net.now;
    let server = net.server();
    server.congestion.window = 50_000.0;
    server.write(id, &text(500_000));
    let mut time = now;
    while !server.full || server.resume.is_some() {
        while server.send(time, &mut Vec::new()) {}
        time = server.resume.unwrap_or(time);
    }
    let first = server.spaces[Level::Application as usize].open[0].number;
    // Only the fifth of these packets arrived.
    let (now, mut frame) = (time + 40 * MS, vec![2]);
    for number in [first + 4, 0, 0, 0] {
        put(&mut frame, number);
    }
    server
        .frames(now, (Level::Application, false), 1000, &frame)
        .unwrap();
    while server.send(now, &mut Vec::new()) {}
    let late = server.spaces[Level::Application as usize].late.unwrap();
    let time = late.max(server.patience().unwrap().0) + MS;
    server.tick(time);
    while server.send(time, &mut Vec::new()) {}
    assert!(server.wake().unwrap() > time, "due for ever");
}

/// The gaps of all streams together have a limit, and those of a stream that its
/// sender gave up count no more.
#[test]
fn many_small_parts() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    net.meet();
    let server = net.server();
    let mut part = |number: u64| server.arrive(number % 90 * 4, number / 90 * 2 + 2, b"a", false);
    for number in 0..9000 {
        part(number).unwrap();
    }
    let count = (9000..).take_while(|number| part(*number).is_ok()).count();
    assert_eq!(count, 1000);
    assert_eq!(server.gaps, 10_001);
    server.abort(0, 5, 5000).unwrap();
    assert!(server.gaps < 9900);
    server.arrive(4, 9000, b"a", false).unwrap();
}

/// The numbers of a configuration can be of any size.
#[test]
fn windows_of_any_size() {
    let roots = roots();
    for (streams, window) in [(128, 32 << 20), (u64::MAX, u64::MAX), (1, 1 << 16)] {
        let mut host = host(false);
        (host.limits.streams, host.limits.window) = (streams, window);
        let mut net = Net::new(&roots, "localhost", host, Weather::default(), 1);
        net.meet();
        talk(&mut net, 200_000, 1000);
    }
}

/// The token of a Retry is worth nothing with an ID that the client made up.
#[test]
fn an_id_of_its_own() {
    let roots = roots();
    for is_own in [false, true] {
        let mut net = Net::new(&roots, "localhost", host(true), Weather::default(), 1);
        let (now, mut out) = (net.now, Vec::new());
        let way = Way {
            peer: net.place,
            local: None,
        };
        net.client.connection.send(now, &mut out);
        let First::Reply(mut retry) = net.host.meet(now, &mut out, way).unwrap() else {
            panic!("no Retry");
        };
        let client = &mut net.client.connection;
        client.receive(now, &mut retry);
        if is_own {
            let id = b"0123456789abcdef".to_vec();
            client.theirs.list[0].1.clone_from(&id);
            client.retry = Some(id);
            client.initial();
        }
        assert!(client.send(now, &mut out));
        let met = net.host.meet(now, &mut out, way).unwrap();
        assert_eq!(matches!(met, First::Accept(_)), !is_own);
    }
}

/// The last answer of the handshake goes to an address that the client has
/// left, and what the client then sends for the handshake means nothing to a
/// server that is done with it.
#[test]
fn a_move_at_the_end_of_the_handshake() {
    let roots = roots();
    let mut net = Net::new(&roots, "localhost", host(false), Weather::default(), 1);
    let limit = Duration::from_secs(5);
    assert!(net.until(limit, |net| net.client.connection.complete));
    net.place.set_port(6);
    let id = net.client.connection.open_stream(true).unwrap();
    net.client.connection.write(id, b"request");
    assert!(net.until(limit, |net| net.client.connection.confirmed));
}
