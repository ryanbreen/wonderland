use super::*;
use crate::{
    fixture,
    server::{Callers, Keeps, Server, Site, Sites},
};
use bu_damage::Random;
use std::{cell::RefCell, rc::Rc};

/// What a network does to one datagram in a thousand.
#[derive(Clone, Copy, Default)]
struct Weather {
    lost: usize,
    twice: usize,
    late: usize,
    damaged: usize,
}
const PEER: ([u8; 4], u16) = ([192, 0, 2, 7], 40_000);
const STEP: Duration = Duration::from_millis(5);

/// A network with a clock of its own, so that no test waits.
struct Net {
    now: Instant,
    random: Random,
    weather: Weather,
    /// When each datagram comes, and whether it goes to the server.
    under_way: Vec<(Instant, bool, Vec<u8>)>,
    /// All that ever went to the server, for somebody who sends it again.
    heard: Vec<Vec<u8>>,
    /// How many of the server's last flights still get lost.
    ends: usize,
}
impl Net {
    fn send(&mut self, to_server: bool, datagram: &[u8]) {
        assert!(datagram.len() <= 17_000);
        if to_server {
            self.heard.push(datagram.to_vec());
        } else if datagram[0] == 20 && self.ends > 0 {
            self.ends -= 1;
            return;
        }
        let mut is = |rate: usize| self.random.below(1000) < rate;
        let (lost, twice, damaged) = (
            is(self.weather.lost),
            is(self.weather.twice),
            is(self.weather.damaged),
        );
        for _ in 0..usize::from(!lost) + usize::from(twice) {
            let mut own = datagram.to_vec();
            if damaged {
                for _ in 0..1 + self.random.below(3) {
                    let at = self.random.below(own.len());
                    own[at] ^= 1 << self.random.below(8);
                }
                if self.random.below(4) == 0 {
                    own.truncate(self.random.below(own.len()));
                }
            }
            let mut time = self.now + STEP;
            if self.random.below(1000) < self.weather.late {
                time += STEP * self.random.below(400) as u32;
            }
            self.under_way.push((time, to_server, own));
        }
    }
    fn next(&mut self, to_server: bool) -> Option<Vec<u8>> {
        let now = self.now;
        let ready = |own: &(Instant, bool, Vec<u8>)| own.1 == to_server && own.0 <= now;
        let at = self.under_way.iter().position(ready)?;
        Some(self.under_way.remove(at).2)
    }
}

/// The server's end of the network, with one datagram that its listener has looked at.
struct Far(Rc<RefCell<Net>>, Option<Vec<u8>>);
impl Carrier for Far {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        self.0.borrow_mut().send(false, datagram);
        Ok(())
    }
    fn receive(&mut self, buffer: &mut [u8], _: Option<Duration>) -> io::Result<usize> {
        let first = self.1.take();
        let own = first.or_else(|| self.0.borrow_mut().next(true));
        let own = own.ok_or(ErrorKind::WouldBlock)?;
        buffer[..own.len()].copy_from_slice(&own);
        Ok(own.len())
    }
    fn now(&self) -> Instant {
        self.0.borrow().now
    }
}
struct One(Rc<Site>);
impl Sites for One {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
        Some(Rc::clone(&self.0))
    }
}
/// A server that gives back what it gets.
struct Echo {
    cookies: Cookies,
    site: One,
    open: Option<(Stream<Far>, Server)>,
    failure: Option<&'static str>,
    got: Vec<Vec<u8>>,
    /// Whether it does not read once it can send, and says this and the end at once.
    only_sends: Option<&'static [u8]>,
}
impl Echo {
    fn run(&mut self, net: &Rc<RefCell<Net>>) {
        if self.open.is_none() && self.failure.is_none() {
            let Some(first) = net.borrow_mut().next(true) else {
                return;
            };
            match self.cookies.judge(PEER.into(), &first) {
                Greeting::Known => {
                    let (mut stream, server) = accept(Far(Rc::clone(net), Some(first)), None);
                    stream.go_on();
                    self.open = Some((stream, server));
                }
                Greeting::Ask(answer) => net.borrow_mut().send(false, &answer),
                Greeting::Other => {}
            }
        }
        let Some((stream, server)) = &mut self.open else {
            return;
        };
        let mut buffer = [0; 20_000];
        loop {
            if server.is_open() && self.only_sends.is_some() {
                let text = self.only_sends.replace(b"").unwrap_or_default();
                if !text.is_empty() {
                    server.send(text, 16384).unwrap();
                    server.farewell();
                    stream.write_all(&std::mem::take(&mut server.out)).unwrap();
                    stream.flush().unwrap();
                }
                stream.attend().unwrap();
                return;
            }
            match stream.read(&mut buffer) {
                Ok(size) => {
                    let taken = server.take(&buffer[..size], &self.site);
                    if !server.plain.is_empty() {
                        let plain = std::mem::take(&mut server.plain);
                        server.send(&plain, 16384).unwrap();
                        self.got.push(plain);
                    }
                    let out = std::mem::take(&mut server.out);
                    stream.write_all(&out).unwrap();
                    stream.flush().unwrap();
                    if let Err(failure) = taken {
                        self.failure = Some(failure.1);
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(_) => {
                    self.failure = Some("nobody answers");
                    break;
                }
            }
        }
        self.open = None;
    }
}
/// The client's end, which moves the clock and the server.
struct Near {
    net: Rc<RefCell<Net>>,
    echo: Rc<RefCell<Echo>>,
    /// Whether there is nobody at the other end.
    alone: bool,
}
impl Carrier for Near {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        self.net.borrow_mut().send(true, datagram);
        Ok(())
    }
    fn receive(&mut self, buffer: &mut [u8], wait: Option<Duration>) -> io::Result<usize> {
        let end = self.now() + wait.unwrap_or(LAST);
        loop {
            if !self.alone {
                self.echo.borrow_mut().run(&self.net);
            }
            if let Some(own) = self.net.borrow_mut().next(false) {
                buffer[..own.len()].copy_from_slice(&own);
                return Ok(own.len());
            }
            if self.now() >= end {
                return Err(ErrorKind::WouldBlock.into());
            }
            self.net.borrow_mut().now += STEP;
        }
    }
    fn now(&self) -> Instant {
        self.net.borrow().now
    }
}

struct Talk {
    net: Rc<RefCell<Net>>,
    echo: Rc<RefCell<Echo>>,
}
impl Talk {
    fn new(site: Site, seed: u64, weather: Weather) -> Self {
        let net = Net {
            now: Instant::now(),
            random: Random(seed),
            weather,
            under_way: Vec::new(),
            heard: Vec::new(),
            ends: 0,
        };
        let echo = Echo {
            cookies: Cookies::new().unwrap(),
            site: One(Rc::new(site)),
            open: None,
            failure: None,
            got: Vec::new(),
            only_sends: None,
        };
        Self {
            net: Rc::new(RefCell::new(net)),
            echo: Rc::new(RefCell::new(echo)),
        }
    }
    fn connect(&self, settings: &Settings) -> io::Result<Client<Stream<Near>>> {
        let near = Near {
            net: Rc::clone(&self.net),
            echo: Rc::clone(&self.echo),
            alone: false,
        };
        let (stream, link) = client(near, None);
        connect(stream, link, b"localhost", settings)
    }
}
fn site() -> Site {
    let curved = Identity::read(&fixture::identity(), &fixture::key()).unwrap();
    let rsa = fixture::rsa().unwrap();
    let mut site = Site::new(vec![(Rc::new(rsa), None), (Rc::new(curved), None)]);
    site.versions = vec![Version::Tls12];
    let field = dh::Secret::numbered(14).unwrap();
    site.field = Some(field.field().map(<[u8]>::to_vec));
    site
}
fn settings<'a>() -> Settings<'a> {
    Settings {
        trust: Trust::Anyone,
        ..Settings::default()
    }
}

#[test]
fn each_suite() {
    for suite in &OLDER {
        if matches!(suite.by, By::Password | By::PasswordRsa) {
            continue;
        }
        let mut own = site();
        own.suites = vec![suite.id];
        let talk = Talk::new(own, 1, Weather::default());
        let suites = [suite.id];
        let own = Settings {
            suites: &suites,
            ..settings()
        };
        let mut client = match talk.connect(&own) {
            Ok(client) => client,
            Err(error) => panic!("{:?}: {error}", names::suite(suite.id)),
        };
        // Each write comes as one datagram, also the largest.
        let large = vec![7; 16384];
        for text in [&b"question"[..], &large, b"!"] {
            client.write_all(text).unwrap();
            let mut answer = vec![0; 20_000];
            let size = client.read(&mut answer).unwrap();
            assert_eq!(&answer[..size], text);
        }
        client.finish().unwrap();
        talk.net.borrow_mut().now += STEP;
        talk.echo.borrow_mut().run(&talk.net);
        let echo = talk.echo.borrow();
        assert!(echo.failure.is_none());
        assert!(echo.open.as_ref().is_some_and(|(_, own)| own.is_over()));
        // A connection takes no repetition where nothing is lost.
        assert!(talk.net.borrow().heard.len() <= 8);
    }
}

#[test]
fn a_client_shows_its_certificate() {
    let mut own = site();
    let known = bu_cipher::pem::encode("CERTIFICATE", &fixture::rsa().unwrap().chain[0]);
    let callers = Callers::new(known.as_bytes(), &[], None, 9, Keeps::Good);
    own.ask(Rc::new(callers.unwrap()));
    let talk = Talk::new(own, 1, Weather::default());
    let identity = fixture::rsa().unwrap();
    let own = Settings {
        identity: Some(&identity),
        ..settings()
    };
    talk.connect(&own).unwrap();
    let echo = talk.echo.borrow();
    let agreed = &echo.open.as_ref().unwrap().1.agreed;
    assert_eq!(
        agreed.caller.as_ref().unwrap().certificate,
        identity.chain[0]
    );
}

/// Datagrams get lost, come twice, and come late, and all the same each connection comes about, and
/// each piece of data counts once.
#[test]
fn in_all_weathers() {
    for seed in 0..60 {
        let weather = Weather {
            lost: 250,
            twice: 200,
            late: 400,
            damaged: 0,
        };
        let talk = Talk::new(site(), seed, weather);
        let mut client = match talk.connect(&settings()) {
            Ok(client) => client,
            Err(error) => panic!("{seed}: {error}"),
        };
        for number in 0..100u8 {
            client.write_all(&[number]).unwrap();
        }
        client.get_mut().go_on();
        for _ in 0..600 {
            talk.net.borrow_mut().now += STEP;
            let _ = client.read(&mut [0; 9]);
        }
        let mut echo = talk.echo.borrow_mut();
        echo.run(&talk.net);
        let mut got = echo.got.concat();
        let count = got.len();
        got.sort_unstable();
        got.dedup();
        // The window is 64 records wide, and the data comes later than that at times.
        assert!(got.len() == count && count > 40, "{seed}: {count}");
    }
}

/// A server that does not read gives its last flight again all the same, and stops to listen once
/// the client has it. What came before that flight, even the end, waits for it.
#[test]
fn a_server_that_only_sends() {
    let talk = Talk::new(site(), 1, Weather::default());
    talk.net.borrow_mut().ends = 2;
    talk.echo.borrow_mut().only_sends = Some(b"text");
    let owes = || talk.echo.borrow().open.as_ref().unwrap().0.owes();
    let mut client = talk.connect(&settings()).unwrap();
    assert_eq!(talk.net.borrow().ends, 0);
    assert!(owes().is_some());
    let mut got = Vec::new();
    client.read_to_end(&mut got).unwrap();
    assert_eq!(got, b"text");
    assert!(client.get_ref().is_over());
    client.finish().unwrap();
    talk.net.borrow_mut().now += STEP;
    talk.echo.borrow_mut().run(&talk.net);
    assert_eq!(owes(), None);
    assert!(talk.echo.borrow().open.as_ref().unwrap().0.is_over());

    // A client that is never heard of again does not hold it for good, and neither does one that
    // asks again and again.
    for asks in [false, true] {
        let talk = Talk::new(site(), 1, Weather::default());
        talk.echo.borrow_mut().only_sends = Some(b"text");
        let mut client = talk.connect(&settings()).unwrap();
        let end = talk.net.borrow().now + LINGER;
        let mut echo = talk.echo.borrow_mut();
        let stream = &mut echo.open.as_mut().unwrap().0;
        assert!(stream.owes().is_some());
        for _ in 0..if asks { LINGER.as_secs() } else { 0 } {
            assert!(talk.net.borrow().now < end && stream.owes().is_some());
            for own in client.get_mut().layer.transmit().unwrap() {
                talk.net.borrow_mut().send(true, &own);
            }
            talk.net.borrow_mut().now += Duration::from_secs(1);
            assert_eq!(stream.attend().unwrap(), stream.owes().is_some());
        }
        talk.net.borrow_mut().now = end;
        assert_eq!(stream.owes(), None);
    }
}

/// Whoever heard a connection cannot make its data count again.
#[test]
fn nothing_counts_twice() {
    let talk = Talk::new(site(), 1, Weather::default());
    let mut client = talk.connect(&settings()).unwrap();
    let mut answer = [0; 9];
    client.write_all(b"pay").unwrap();
    client.read_exact(&mut answer[..3]).unwrap();
    client.get_mut().go_on();
    let heard = talk.net.borrow().heard.clone();
    for own in &heard {
        talk.net.borrow_mut().send(true, own);
    }
    for _ in 0..100 {
        talk.net.borrow_mut().now += STEP;
        let read = client.read(&mut answer);
        assert!(read.is_err_and(|e| e.kind() == ErrorKind::WouldBlock));
    }
    assert_eq!(talk.echo.borrow().got.len(), 1);
}

#[test]
fn nobody_answers() {
    let talk = Talk::new(site(), 1, Weather::default());
    let near = || Near {
        net: Rc::clone(&talk.net),
        echo: Rc::clone(&talk.echo),
        alone: true,
    };
    let start = talk.net.borrow().now;
    let limit = Some(Duration::from_secs(5));
    let begin = |limit| {
        let (stream, link) = client(near(), limit);
        connect(stream, link, b"localhost", &settings())
    };
    let tried = begin(limit);
    assert_eq!(tried.err().unwrap().kind(), ErrorKind::TimedOut);
    let passed = talk.net.borrow().now - start;
    assert!(passed >= Duration::from_secs(5) && passed < Duration::from_secs(6));
    // 0, 1, and 3 seconds after the start, and the alert at the end.
    assert!(talk.net.borrow().heard.len() <= 4);
    let start = talk.net.borrow().now;
    assert!(begin(None).is_err());
    let passed = talk.net.borrow().now - start;
    assert!(passed < Duration::from_secs(300));
}

/// Damage ends a connection at worst, and never this program.
#[test]
fn damaged_datagrams() {
    let mut good = 0;
    for seed in 0..150 {
        let weather = Weather {
            lost: 50,
            twice: 100,
            late: 100,
            damaged: 250,
        };
        let talk = Talk::new(site(), seed, weather);
        let Ok(mut client) = talk.connect(&settings()) else {
            continue;
        };
        good += 1;
        for _ in 0..20 {
            let _ = client.write_all(b"question");
        }
        client.get_mut().go_on();
        for _ in 0..300 {
            talk.net.borrow_mut().now += STEP;
            let mut answer = [0; 99];
            if let Ok(size @ 1..) = client.read(&mut answer) {
                assert_eq!(&answer[..size], b"question");
            }
        }
        assert!(talk.echo.borrow().got.iter().all(|own| own == b"question"));
    }
    assert!(good > 20, "{good}");
}

/// The layers alone, with what no peer of ours would send.
#[test]
fn damaged_pieces() {
    let talk = Talk::new(site(), 1, Weather::default());
    drop(talk.connect(&settings()).unwrap());
    let good = talk.net.borrow().heard.clone();
    let cookies = Cookies::new().unwrap();
    bu_damage::run("datagrams", 3000, 1 << 24, &good, |bytes| {
        let _ = cookies.judge(PEER.into(), bytes);
        for serves in [false, true] {
            let mut layer = Layer::new(serves);
            let now = Instant::now();
            for _ in 0..3 {
                let _ = layer.receive(bytes, now);
            }
            assert!(layer.parts.len() <= usize::from(AHEAD));
        }
    });
}

#[test]
fn cookies() {
    let peer = |last: u8, port: u16| SocketAddr::from(([192, 0, 2, last], port));
    let mut own = Cookies::new().unwrap();
    let hello = [&[3, 3][..], &[9; 32], &[0, 0, 2, 0xc0, 0x2f, 1, 0]].concat();
    let datagram = |cookie: &[u8], number: u16| {
        let body = greeting(&hello, DATAGRAMS, cookie);
        let mut piece = heading(1, number, body.len(), 0..body.len());
        piece.extend(body);
        clear(22, [0xfe, 0xff], number.into(), &piece)
    };
    let Greeting::Ask(answer) = own.judge(peer(1, 5), &datagram(b"", 0)) else {
        panic!("no cookie");
    };
    // A small answer, since anybody can ask in the name of somebody else.
    assert!(answer.len() <= datagram(b"", 0).len());
    let cookie = &answer[answer.len() - 32..];
    let again = datagram(cookie, 1);
    assert_eq!(own.judge(peer(1, 5), &again), Greeting::Known);
    assert!(matches!(own.judge(peer(2, 5), &again), Greeting::Ask(_)));
    assert!(matches!(own.judge(peer(1, 6), &again), Greeting::Ask(_)));
    assert_eq!(own.judge(peer(1, 5), &again[..40]), Greeting::Other);
    assert_eq!(
        own.judge(peer(1, 5), b"GET / HTTP/1.0\r\n\r\n"),
        Greeting::Other
    );
    // One minute later it is still good, and three minutes later it is not.
    for (minutes, is_good) in [(1, true), (2, false)] {
        let Some(since) = own.since.checked_sub(Duration::from_secs(60 * minutes)) else {
            return;
        };
        own.since = since;
        assert_eq!(own.judge(peer(1, 5), &again) == Greeting::Known, is_good);
    }
}

#[test]
fn window() {
    let mut own = Window::default();
    assert!(own.is_new(0));
    own.add(0);
    own.add(5);
    let new: Vec<u64> = (0..8).filter(|n| own.is_new(*n)).collect();
    assert_eq!(new, [1, 2, 3, 4, 6, 7]);
    own.add(68);
    let new: Vec<u64> = (0..8).filter(|n| own.is_new(*n)).collect();
    assert_eq!(new, [6, 7]);
    own.add(1000);
    assert!(!own.is_new(68) && !own.is_new(936) && own.is_new(937) && !own.is_new(1000));
}
