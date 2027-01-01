//! The client against the server of the fixture.
use super::{
    algorithms::Family,
    cipher::{Cipher, MACS, MOST},
    fixture::{crowd, inner, known_key, line, serve, Node, Site},
    host::{self, Kind},
    key, scp, sftp,
    transport::{Own, Transport},
    Agent, Error, Key, Known, Line, Link, Method, Offer, Session, Shut, Stream, Unproven, Verdict,
};
use bu_sys::socket::{self, Setting};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

/// Keys that ssh-keygen made: ed25519, ECDSA, RSA, each with its public half, one
/// with a password, and the names of two hosts, hashed.
const KEYS: &str = include_str!("../tests/data/keys.txt");
fn text(nth: usize) -> String {
    let begin = "-----BEGIN";
    let part = KEYS.split(begin).nth(nth + 1).unwrap();
    format!("{begin}{part}")
}

/// A stream that changes one of the bytes that come in, or adds some at the start.
struct Meddler {
    stream: Line,
    /// The place of the byte that changes.
    at: Option<usize>,
    seen: usize,
}
impl Read for Meddler {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.stream.read(buf)?;
        self.meddle(&mut buf[..n]);
        Ok(n)
    }
}
impl Meddler {
    fn meddle(&mut self, came: &mut [u8]) {
        let at = self.at.and_then(|at| at.checked_sub(self.seen));
        if let Some(byte) = at.and_then(|at| came.get_mut(at)) {
            *byte ^= 1;
        }
        self.seen += came.len();
    }
}
impl Stream for Meddler {
    fn read_now(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.stream.read_now(buf)?;
        self.meddle(&mut buf[..n]);
        Ok(n)
    }
    fn write_now(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.write_now(bytes)
    }
    fn either(&mut self) -> io::Result<()> {
        self.stream.either()
    }
}
impl Write for Meddler {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn site() -> Site {
    let kinds = [Kind::Ed25519, Kind::P256, Kind::P384, Kind::P521];
    let mut keys: Vec<Key> = kinds.into_iter().filter_map(known_key).collect();
    keys.push(Key::read(text(2).as_bytes(), None).unwrap());
    let site = Site::new(keys);
    site.put(b"home/user/a", Node::File(b"hello\n".to_vec()), 0o644);
    site
}
/// Both ends of a connection. A line stays with its thread.
fn pair() -> (Line, UnixStream) {
    let (own, theirs) = UnixStream::pair().unwrap();
    (line(own), theirs)
}
/// A connection to a site, and what the server says at the end.
fn reach(site: &Arc<Site>) -> (Line, thread::JoinHandle<super::Result<()>>) {
    let (own, theirs) = pair();
    let site = site.clone();
    (own, thread::spawn(move || serve(theirs, &site)))
}
fn enter<S: Stream>(stream: S, offer: Offer) -> Session<S> {
    let mut login = Unproven::open(stream, offer).unwrap().accept();
    login.begin(b"user").unwrap();
    login.password(b"secret").unwrap();
    login.enter().unwrap()
}
fn whole<S: Stream>(sftp: &mut sftp::Sftp<Session<S>>, path: &[u8], size: Option<u64>) -> Vec<u8> {
    part(sftp, path, 0, size)
}
fn part<S: Stream>(
    sftp: &mut sftp::Sftp<Session<S>>,
    path: &[u8],
    from: u64,
    size: Option<u64>,
) -> Vec<u8> {
    let (mut file, _) = sftp.look(path, 0).unwrap();
    file.choose(from, size).unwrap();
    let mut all = Vec::new();
    loop {
        let bytes = file.piece().unwrap();
        if bytes.is_empty() {
            break;
        }
        all.extend(bytes);
    }
    file.close().unwrap();
    all
}

/// Each exchange, cipher, MAC, and kind of host key, with compression and without,
/// and new keys in the middle of a transfer in both directions.
#[test]
fn each_way_to_agree() {
    let mut site = site();
    site.offer = || Offer {
        exchanges: Family::EXCHANGE.ours.to_vec(),
        ciphers: Family::CIPHER.ours.to_vec(),
        macs: Family::MAC.ours.to_vec(),
        ..Offer::default()
    };
    let site = Arc::new(site);
    let bytes: Vec<u8> = (0..400_000u32)
        .map(|n| (n.wrapping_mul(n) >> 7) as u8)
        .collect();
    let mut ways: Vec<Offer> = Vec::new();
    for name in Family::EXCHANGE.ours {
        ways.push(Offer {
            exchanges: vec![name],
            ..Offer::default()
        });
    }
    for name in Family::CIPHER.ours {
        for mac in Family::MAC.ours {
            // Each MAC with one cipher, and each cipher with a MAC of both places.
            // Triple DES has a test of its own, as it takes half a minute here.
            if *name != "3des-cbc" && (MACS.contains(mac) || *name == "aes128-ctr") {
                ways.push(Offer {
                    ciphers: vec![name],
                    macs: vec![mac],
                    limit: 100_000,
                    packed: *mac == MACS[0],
                    ..Offer::default()
                });
            }
            if Cipher::whole(name) {
                break;
            }
        }
    }
    for kind in Kind::ALL.into_iter().filter(|kind| !kind.is_hard()) {
        ways.push(Offer {
            hosts: vec![kind],
            ..Offer::default()
        });
    }
    for offer in ways {
        let (stream, server) = reach(&site);
        let often = offer.limit < 1 << 30;
        let kinds = offer.hosts.clone();
        let session = Unproven::open(stream, offer).unwrap();
        assert_eq!(host::kind(session.key()), Some(kinds[0]));
        let mut login = session.accept();
        login.begin(b"user").unwrap();
        login.password(b"secret").unwrap();
        let mut sftp = sftp::Sftp::new(login.enter().unwrap()).unwrap();
        let how = sftp::WRITES | sftp::CREATES | sftp::EMPTIES;
        let handle = sftp.open(b"b", how, Some(0o600)).unwrap();
        let mut file = sftp.upload(handle, 0);
        file.write(&bytes).unwrap();
        file.close().unwrap();
        assert!(whole(&mut sftp, b"b", None) == bytes);
        assert!(whole(&mut sftp, b"b", Some(100_001)) == bytes[..100_001]);
        assert!(whole(&mut sftp, b"b", Some(3)) == bytes[..3]);
        assert!(whole(&mut sftp, b"b", Some(0)).is_empty());
        assert!(part(&mut sftp, b"b", 70_000, None) == bytes[70_000..]);
        let rounds = sftp.session().line.rounds;
        assert_eq!(rounds > 4, often, "{rounds}");
        sftp.bye();
        drop(sftp);
        server.join().unwrap().unwrap();
    }
}

/// Both ends write 100 MB at once over a narrow way, and need new keys more than 200 times on it.
/// Whoever waits in a write then has to read too, as the other one can be waiting in a write.
#[test]
fn new_keys_while_both_ends_write() {
    let (own, theirs) = UnixStream::pair().unwrap();
    let last = Instant::now() + Duration::from_secs(240);
    let run = move |end: UnixStream, serves| -> super::Result<u32> {
        socket::set(end.as_fd(), Setting::SendBuffer, 4096)?;
        crowd(Line::new(end.into(), Some(last))?, serves, 3200, 300 << 10)
    };
    let server = thread::spawn(move || run(theirs, true));
    let client = run(own, false);
    match (client, server.join().unwrap()) {
        (Ok(one), Ok(two)) if one == two => assert!(one > 200, "{one}"),
        both => panic!("{both:?}"),
    }
}

/// An end that reads nothing while it writes.
struct Deaf(Line);
impl Read for Deaf {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}
impl Write for Deaf {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Stream for Deaf {
    fn read_now(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_now(buf)
    }
    fn write_now(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn either(&mut self) -> io::Result<()> {
        self.0.either()
    }
}
/// The side of a server that lets a deaf client send so much on each of so many channels, and asks
/// for new keys with more on its way out than the connection holds. The client sends `sends` on each
/// channel before it reads anything. The result is how much of that came.
fn windows(channels: u32, window: u32, sends: usize) -> super::Result<usize> {
    flood(channels, window, sends, PIECE, false).map(|(came, _)| came)
}
const PIECE: usize = 32 << 10;
/// The same with messages of `piece` bytes, and with all channels closed by the server at once if
/// `shut`. The second result is the most that the server would hold.
fn flood(
    channels: u32,
    window: u32,
    sends: usize,
    piece: usize,
    shut: bool,
) -> super::Result<(usize, usize)> {
    use super::{
        number::{CLOSE, DATA, OPENED},
        wire::{Fields, Put},
    };
    let (own, theirs) = UnixStream::pair().unwrap();
    let last = Instant::now() + Duration::from_secs(120);
    let client = thread::spawn(move || -> super::Result<()> {
        let mut line = inner(Deaf(Line::new(theirs.into(), Some(last))?), false, 1 << 30)?;
        for _ in 0..channels {
            line.recv()?;
        }
        for channel in 0..channels {
            for from in (0..sends).step_by(piece) {
                let mut message = vec![DATA];
                message.number(channel);
                message.string(&vec![channel as u8; piece.min(sends - from)]);
                line.say(&message)?;
                if line.out.len() > PIECE {
                    line.flush()?;
                }
            }
        }
        line.flush()?;
        // The rest of what the server says, and its new keys.
        while line.recv()? != [200] {}
        line.say(&[200])?;
        line.flush()
    });
    let mut line = inner(Line::new(own.into(), Some(last))?, true, 1 << 30)?;
    for channel in 0..channels {
        let mut message = vec![OPENED];
        for own in [channel, channel, window, PIECE as u32] {
            message.number(own);
        }
        line.say(&message)?;
    }
    for channel in 0..if shut { channels } else { 0 } {
        let mut message = vec![CLOSE];
        message.number(channel);
        line.say(&message)?;
    }
    let most = line.most();
    line.flush()?;
    for _ in 0..200 {
        line.say(&[201; PIECE])?;
    }
    let mut link = Link(line);
    link.renew()?;
    link.say(&[200])?;
    let mut came = 0;
    loop {
        let message = link.recv()?;
        if message == [200] {
            break;
        }
        let mut fields = Fields(&message[1..]);
        let channel = fields.number()? as u8;
        let bytes = fields.string()?;
        assert!(bytes.iter().all(|own| *own == channel));
        came += bytes.len();
    }
    client.join().unwrap()?;
    assert_eq!(link.0.rounds, 2);
    Ok((came, most))
}
/// Whatever was allowed fits here, also when both ends wait for new keys. More than that is not.
#[test]
fn what_the_windows_allow_comes_while_nothing_goes_out() {
    const WINDOW: usize = 2 << 20;
    let came = windows(24, WINDOW as u32, WINDOW).unwrap();
    assert_eq!(came, 24 * WINDOW);
    // One byte too many, which shows once the messages are read, and far too many before that.
    for sends in [WINDOW + 1, 40 << 20] {
        let error = windows(1, WINDOW as u32, sends).unwrap_err();
        let error = error.to_string();
        assert_eq!(error, "the server sent more than its windows allow");
    }
}
/// The smallest messages take the most room for what they carry.
#[test]
fn a_window_full_of_single_bytes_comes_while_nothing_goes_out() {
    const WINDOW: usize = 2 << 20;
    let came = flood(1, WINDOW as u32, WINDOW, 1, false).unwrap();
    assert_eq!(came, (WINDOW, (16 << 20) + 16 * WINDOW));
}
/// The other side can leave its end of a closed channel open for as long as it likes. That does not
/// let it fill the memory here.
#[test]
fn channels_that_are_closed_here_hold_nothing() {
    let came = flood(4000, 2 << 20, 20 << 10, PIECE, true).unwrap();
    assert_eq!(came, (0, 16 << 20));
}
/// However many windows are open, there is an end to what is held.
#[test]
fn all_windows_together_have_a_limit() {
    const WINDOW: usize = 2 << 20;
    let error = windows(150, WINDOW as u32, WINDOW).unwrap_err();
    let error = error.to_string();
    assert_eq!(error, "the server sent more than its windows allow");
    let (came, most) = flood(4000, WINDOW as u32, 1, 1, false).unwrap();
    assert_eq!((came, most), (4000, 256 << 20));
}

/// With a cipher in CBC mode, a wrong length and a wrong MAC look alike from outside: more of the
/// packet seems to be due, up to the most that one can have.
#[test]
fn nothing_shows_through_a_chain() {
    let pair = |cipher, mac| {
        let make = |letter: u8, size| vec![letter; size];
        [0; 2].map(|_| Cipher::new(cipher, mac, 0, make))
    };
    for mac in MACS {
        let [mut sends, mut gets] = pair("3des-cbc", mac);
        for size in 1..20 {
            let (mut packet, text) = (Vec::new(), vec![7; size]);
            sends.seal(&text, &mut packet).unwrap();
            let whole = (packet.len(), true);
            assert_eq!(gets.expects(&mut packet).unwrap(), whole);
            let inside = gets.open(&mut packet).unwrap();
            assert_eq!(packet[inside], text);
        }
    }
    for (cipher, at) in [("aes128-cbc", 0), ("aes128-cbc", 40), ("3des-cbc", 1)] {
        let [mut sends, mut gets] = pair(cipher, "hmac-sha2-256");
        let mut packet = Vec::new();
        sends.seal(&[7; 50], &mut packet).unwrap();
        packet[at] ^= 1;
        packet.resize(MOST, 0);
        let (size, known) = gets.expects(&mut packet).unwrap();
        assert!(known);
        if size < MOST {
            assert!(gets.open(&mut packet[..size]).is_err() && gets.waits());
        }
        assert_eq!(gets.expects(&mut packet).unwrap(), (MOST, true));
        assert!(gets.open(&mut packet).is_err() && !gets.waits());
    }
}

/// A byte that changes anywhere ends the session: in the lists or the halves of the
/// exchange, no one can sign that, and later it breaks a packet.
#[test]
fn changed_on_the_way() {
    let site = Arc::new(site());
    let run = |at: Option<usize>| {
        let (stream, server) = reach(&site);
        // A size that grew makes this side wait for what does not come. Without a change it does come.
        let soon = std::time::Duration::from_millis(if at.is_none() { 30_000 } else { 300 });
        stream.be_patient(Some(soon));
        let stream = Meddler {
            stream,
            at,
            seen: 0,
        };
        let offer = Offer {
            exchanges: vec!["curve25519-sha256"],
            hosts: vec![Kind::Ed25519],
            ciphers: vec!["aes128-ctr"],
            macs: vec!["hmac-sha2-256"],
            ..Offer::default()
        };
        let result = Unproven::open(stream, offer).and_then(|session| {
            let mut login = session.accept();
            login.begin(b"user")?;
            Ok(login.stream().seen)
        });
        // The server is done once this end of its connection is gone.
        drop(server);
        result
    };
    let size = run(None).unwrap();
    // The name of the server, and past it, each part of what it sends.
    let places = (12..size).step_by(11);
    let unseen: Vec<_> = places.filter(|at| run(Some(*at)).is_ok()).collect();
    // Nothing covers the bytes that only fill up the three packets ahead of the
    // keys, at most 11 in each of them.
    assert!(unseen.len() <= 3, "{unseen:?} of {size}");
}

/// With strict key exchange, nothing comes ahead of the lists. A packet that someone
/// put there would make up for one that is taken away later.
#[test]
fn nothing_ahead_of_the_exchange() {
    let (own, mut theirs) = UnixStream::pair().unwrap();
    thread::spawn(move || {
        let site = site();
        let mut start = Vec::new();
        let mut plain = Cipher::plain();
        plain.seal(&[2, 0, 0, 0, 0], &mut start).unwrap();
        // The name goes first, then the packet, and then what the server says.
        let (inner, outer) = UnixStream::pair().unwrap();
        thread::spawn(move || serve(inner, &site));
        let mut from = outer.try_clone().unwrap();
        let mut letter = [0];
        while letter != *b"\n" {
            from.read_exact(&mut letter).unwrap();
            theirs.write_all(&letter).unwrap();
        }
        theirs.write_all(&start).unwrap();
        let (mut back, mut to) = (theirs.try_clone().unwrap(), outer);
        thread::spawn(move || io::copy(&mut back, &mut to));
        let _ = io::copy(&mut from, &mut theirs);
    });
    let error = Unproven::open(line(own), Offer::default()).err().unwrap();
    assert!(matches!(error, Error::Wrong(_)), "{error}");
}

/// Without keys there is nobody yet whose pings would be answered, on either side.
#[test]
fn no_ping_before_the_first_keys() {
    for serves in [false, true] {
        let (own, mut theirs) = UnixStream::pair().unwrap();
        let mut start = b"SSH-2.0-other\r\n".to_vec();
        let mut plain = Cipher::plain();
        plain.seal(&[192, 0, 0, 0, 0], &mut start).unwrap();
        theirs.write_all(&start).unwrap();
        theirs.shutdown(Shutdown::Write).unwrap();
        let error = inner(line(own), serves, 0).err().unwrap();
        assert!(error.to_string().contains("ping"), "{error}");
    }
}

/// Small pings take more room than what is in them, and who sends no end of them while this side
/// waits for new keys is cut off.
#[test]
fn pings_that_wait_for_new_keys_have_a_limit() {
    let (own, theirs) = UnixStream::pair().unwrap();
    let other = thread::spawn(move || {
        let mut line = inner(line(theirs), false, 0).unwrap();
        for _ in 0..40_000 {
            line.say(&[192, 0, 0, 0, 0]).unwrap();
        }
        // It fails when the other side hangs up before.
        let _ = line.flush();
    });
    let mut line = inner(line(own), true, 0).unwrap();
    let error = line.exchange(None).err().unwrap();
    assert!(error.to_string().contains("more than"), "{error}");
    drop(line);
    other.join().unwrap();
}

#[test]
fn nothing_in_common() {
    let site = Arc::new(Site::new(vec![known_key(Kind::Ed25519).unwrap()]));
    let (stream, _) = reach(&site);
    let offer = Offer {
        hosts: vec![Kind::P256],
        ..Offer::default()
    };
    let error = Unproven::open(stream, offer).err().unwrap();
    assert_eq!(
        error.to_string(),
        "the server knows none of our kinds of host keys"
    );
    let (own, mut theirs) = UnixStream::pair().unwrap();
    theirs.write_all(b"220 hello\r\nSSH-1.5-old\r\n").unwrap();
    let error = Unproven::open(line(own), Offer::default()).err().unwrap();
    assert!(matches!(error, Error::Version(1)));
}

/// Any second version will do, as `SSH-2.1`, and 1.99 stands for it too.
#[test]
fn versions_of_the_protocol() {
    for (name, fine) in [
        ("SSH-2.1-x", true),
        ("SSH-1.99-x", true),
        ("SSH-1.98-x", false),
        ("SSH-20.0-x", false),
        ("SSH-2.0", false),
        ("SSH-2.0.1-x", false),
        ("SSH-+2.0-x", false),
    ] {
        let (own, mut theirs) = UnixStream::pair().unwrap();
        theirs.write_all(format!("{name}\r\n").as_bytes()).unwrap();
        let mut line = Transport::new(line(own), Offer::default());
        assert_eq!(line.greet().is_ok(), fine, "{name}");
    }
}

/// The lists of a client can come together with its name. It is still told what the server has.
#[test]
fn a_server_shows_its_lists_before_it_gives_up() {
    use super::wire::Put;
    let mut lists = vec![20];
    lists.extend([0; 16]);
    (0..10).for_each(|_| lists.string(b"none-such"));
    lists.extend([0; 5]);
    let mut hello = b"SSH-2.0-early\r\n".to_vec();
    Cipher::plain().seal(&lists, &mut hello).unwrap();
    let (mut own, theirs) = UnixStream::pair().unwrap();
    own.write_all(&hello).unwrap();
    let site = Site::new(vec![known_key(Kind::Ed25519).unwrap()]);
    assert!(matches!(serve(theirs, &site), Err(Error::Apart(..))));
    let mut told = Vec::new();
    own.read_to_end(&mut told).unwrap();
    assert!(told.windows(11).any(|part| part == b"ssh-ed25519"));
}

/// An agent with one key, on the other end of a stream.
fn agent(key: Key) -> Agent<UnixStream> {
    let (own, mut theirs) = UnixStream::pair().unwrap();
    thread::spawn(move || loop {
        use super::wire::{Fields, Put};
        let mut size = [0; 4];
        if theirs.read_exact(&mut size).is_err() {
            return;
        }
        let mut message = vec![0; u32::from_be_bytes(size) as usize];
        theirs.read_exact(&mut message).unwrap();
        let mut reply = Vec::new();
        if message[0] == 11 {
            reply.push(12);
            reply.number(2);
            reply.string(b"\0\0\0\x07unknown");
            reply.string(b"of no use");
            reply.string(key.public());
            reply.string(b"mine");
        } else {
            let mut fields = Fields(&message[1..]);
            assert!(message[0] == 13 && fields.string().unwrap() == key.public());
            let told = fields.string().unwrap();
            let algorithm = match fields.number().unwrap() {
                4 => "rsa-sha2-512",
                0 => "ssh-ed25519",
                _ => panic!(),
            };
            reply.push(14);
            reply.string(&key.sign(algorithm, told).unwrap());
        }
        let mut whole = Vec::new();
        whole.string(&reply);
        theirs.write_all(&whole).unwrap();
    });
    Agent(own)
}
#[test]
fn logins() {
    let mut site = site();
    let keys: Vec<Key> = (0..3)
        .map(|nth| Key::read(text(nth).as_bytes(), None).unwrap())
        .collect();
    site.lets = keys.iter().map(|key| key.public().to_vec()).collect();
    let site = Arc::new(site);
    let other = known_key(Kind::Ed25519).unwrap();
    let begin = |user: &[u8]| {
        let (stream, _) = reach(&site);
        let mut login = Unproven::open(stream, Offer::default()).unwrap().accept();
        login.begin(user).unwrap();
        assert!(!login.inside() && login.offers(Method::Interactive));
        login
    };
    for key in &keys {
        let mut login = begin(b"user");
        login.key(&other).unwrap();
        assert!(!login.inside());
        login.key(key).unwrap();
        assert!(login.inside());
    }
    let mut login = begin(b"user");
    login.password(b"wrong").unwrap();
    login.interactive(&mut |_| b"wrong".to_vec()).unwrap();
    assert!(!login.inside());
    login
        .interactive(&mut |prompt| {
            assert_eq!(prompt, b"Password: ");
            b"secret".to_vec()
        })
        .unwrap();
    assert!(login.inside());
    let mut login = begin(b"someone");
    login.password(b"secret").unwrap();
    login.key(&keys[0]).unwrap();
    assert!(!login.inside() && login.enter().is_none());
    for nth in [0, 2] {
        let mut login = begin(b"user");
        let mut agent = agent(Key::read(text(nth).as_bytes(), None).unwrap());
        for (key, _) in agent.keys().unwrap() {
            assert!(!login.inside());
            login.agent(&mut agent, &key).unwrap();
        }
        assert!(login.inside());
    }
}

/// A server that takes a password only to change it, and asks once more when the new one is not
/// to its liking.
#[test]
fn a_new_password() {
    let mut site = site();
    site.old = b"stale".to_vec();
    site.wish = b"expired";
    let site = Arc::new(site);
    let given = |fresh: &'static [&'static [u8]]| {
        let (stream, _) = reach(&site);
        let mut login = Unproven::open(stream, Offer::default()).unwrap().accept();
        login.begin(b"user").unwrap();
        let mut fresh = fresh.iter();
        let mut renew = |why: &[u8]| {
            assert_eq!(why, b"expired");
            fresh.next().map(|new| [b"stale".to_vec(), new.to_vec()])
        };
        login.password_or(b"stale", &mut renew).unwrap();
        login.inside()
    };
    assert!(given(&[b"weak", b"secret"]));
    assert!(!given(&[b"weak"]));
}

/// The files of ssh-keygen, whose public halves are in the lines after them.
#[test]
fn files_of_keys() {
    use super::wire::{Fields, Put};
    let kinds = [Kind::Ed25519, Kind::P256, Kind::Rsa];
    for (nth, kind) in kinds.into_iter().enumerate() {
        let text = text(nth);
        let key = Key::read(text.as_bytes(), None).unwrap();
        let line = text.lines().last().unwrap().as_bytes();
        assert_eq!(key::line(line).unwrap(), key.public());
        assert_eq!(host::kind(key.public()), Some(kind));
        for algorithm in kind.signatures() {
            let own = key.sign(algorithm, b"text").unwrap();
            let check = |algorithm: &str, text: &[u8], own: &[u8]| {
                host::check(key.public(), algorithm.as_bytes(), text, own).is_ok()
            };
            assert!(check(algorithm, b"text", &own));
            assert!(!check(algorithm, b"test", &own));
            // Where nobody asks for SHA-1, it counts for nothing.
            let good = host::is_signed(key.public(), b"text", &own);
            assert_eq!(good, *algorithm != "ssh-rsa");
            let mut wrong = own;
            *wrong.last_mut().unwrap() ^= 1;
            assert!(!check(algorithm, b"text", &wrong));
        }
        // A key in another form would be one that no list of revoked keys has.
        let algorithm = kind.signatures()[0];
        let own = key.sign(algorithm, b"text").unwrap();
        let mut fields = Fields(key.public());
        let mut parts = Vec::new();
        while !fields.0.is_empty() {
            parts.push(fields.string().unwrap());
        }
        for at in 1..parts.len() {
            let mut other = Vec::new();
            for (place, part) in parts.iter().enumerate() {
                let zero = &[0][usize::from(place != at)..];
                other.string(&[zero, part].concat());
            }
            assert!(!host::is_signed(&other, b"text", &own), "{kind:?}");
        }
        let more = [key.public(), &[0; 4]].concat();
        assert!(!host::is_signed(&more, b"text", &own));
    }
    let read = |text: &str| Key::read(text.as_bytes(), Some(b"word")).err();
    assert_eq!(read(&text(3)), Some(Shut::Sealed));
    assert_eq!(read("no key"), Some(Shut::Form));
    assert_eq!(read(&text(0).replace("AAAA", "AAAB")), Some(Shut::Form));
}

#[test]
fn known_hosts() {
    let line = |nth| {
        let text = text(nth);
        let words: Vec<&str> = text.lines().last().unwrap().split(' ').collect();
        words[..2].join(" ")
    };
    let raw = |nth| key::line(line(nth).as_bytes()).unwrap();
    let hashed: Vec<&str> = KEYS.lines().filter(|line| line.starts_with('|')).collect();
    let known = Known::read(hashed.join("\n").as_bytes());
    assert_eq!(known.check("host.example", 2222, &raw(0)), Verdict::Known);
    assert_eq!(known.check("HOST.example", 2222, &raw(1)), Verdict::Changed);
    assert_eq!(known.check("host.example", 22, &raw(0)), Verdict::Unknown);
    assert_eq!(known.check("other.example", 22, &raw(1)), Verdict::Known);
    assert_eq!(known.kinds("host.example", 2222), [Kind::Ed25519]);
    let rows = format!(
        "# h {0}\n\nh,g {0} a comment\nh {1}\n@revoked * {2}\n@cert-authority h {2}\nz {2}\nx ssh-rsa broken\n",
        line(0),
        line(1),
        line(2)
    );
    let known = Known::read(rows.as_bytes());
    assert_eq!(known.kinds("h", 22), [Kind::Ed25519, Kind::P256]);
    for (host, key, want) in [
        ("h", 0, Verdict::Known),
        ("h", 1, Verdict::Known),
        ("h", 2, Verdict::Revoked),
        ("g", 1, Verdict::Changed),
        ("z", 2, Verdict::Revoked),
        ("x", 0, Verdict::Unknown),
    ] {
        assert_eq!(known.check(host, 22, &raw(key)), want, "{host} {key}");
    }
    // A key that is revoked stays so when another line has it as a good one, wherever
    // that is.
    for rows in ["h {}\n@revoked h {}\n", "@revoked h {}\nh {}\n"] {
        let known = Known::read(rows.replace("{}", &line(0)).as_bytes());
        assert_eq!(known.check("h", 22, &raw(0)), Verdict::Revoked);
    }
    // A line for a port takes the place of the one for all of them, and a host that a
    // line excludes is not in it under its other name.
    let rows = format!(
        "[h]:2222 {0}\nh {1}\n*,!g {0}\n[p]:22 {0}\np {1}\n",
        line(0),
        line(1)
    );
    let known = Known::read(rows.as_bytes());
    for (host, port, key, want) in [
        ("h", 2222, 0, Verdict::Known),
        ("h", 2222, 1, Verdict::Changed),
        ("h", 22, 1, Verdict::Known),
        ("g", 22, 0, Verdict::Unknown),
        ("g", 2222, 0, Verdict::Unknown),
        ("p", 22, 0, Verdict::Known),
        ("p", 22, 1, Verdict::Known),
    ] {
        assert_eq!(known.check(host, port, &raw(key)), want, "{host}:{port}");
    }
    assert_eq!(known.kinds("h", 2222), [Kind::Ed25519]);
    // A pattern that is like each port names none, so the line without one still counts.
    let row = format!("[h]:*0 {}\nh {}\n", line(0), line(1));
    let known = Known::read(row.as_bytes());
    assert_eq!(known.check("h", 2220, &raw(1)), Verdict::Changed);
    for (hosts, bare) in [
        ("*", Verdict::Known),
        ("[h]:*", Verdict::Known),
        ("[*]:2222", Verdict::Changed),
        ("*,[h]:2222", Verdict::Changed),
        ("[h]:*2", Verdict::Changed),
        ("[h]:???*", Verdict::Changed),
    ] {
        let rows = format!("{hosts} {}\nh {}\n", line(0), line(1));
        let known = Known::read(rows.as_bytes());
        assert_eq!(known.check("h", 2222, &raw(0)), Verdict::Known, "{hosts}");
        assert_eq!(known.check("h", 2222, &raw(1)), bare, "{hosts}");
    }
    // A key that is revoked for the host without a port can be the one of a port that has
    // a line of its own, but not when the line that revokes it is about that port too.
    for (revoked, port, want) in [
        ("h", 2222, Verdict::Known),
        ("h", 22, Verdict::Revoked),
        ("h", 2223, Verdict::Revoked),
        ("*", 2222, Verdict::Revoked),
        ("[h]:2222", 2222, Verdict::Revoked),
    ] {
        let rows = format!("@revoked {revoked} {0}\n[h]:2222 {0}\n", line(0));
        let known = Known::read(rows.as_bytes());
        assert_eq!(known.check("h", port, &raw(0)), want, "{revoked} {port}");
    }
    // A certificate is no plain key.
    let name = b"ssh-ed25519-cert-v01@openssh.com";
    let signed = [&(name.len() as u32).to_be_bytes()[..], name].concat();
    assert!(key::plain(&raw(0)) && !key::plain(&signed));
}

/// Compression that begins with the keys goes on after the login. The server here
/// does nothing at that time, as RFC 4253 (section 6.2) has it.
#[test]
fn compression_lasts_through_the_login() {
    let offer = || Offer {
        packed: true,
        packings: &["zlib"],
        hosts: vec![Kind::Ed25519],
        ..Offer::default()
    };
    let (own, theirs) = pair();
    let server = thread::spawn(move || {
        let mut line = Transport::new(line(theirs), offer());
        line.serves = true;
        line.versions[1] = b"SSH-2.0-other".to_vec();
        line.own = vec![Own::new(Arc::new(known_key(Kind::Ed25519).unwrap()))];
        line.greet().unwrap();
        line.exchange(None).unwrap();
        for _ in 0..4 {
            let message = line.recv().unwrap();
            line.send(&message).unwrap();
            line.flush().unwrap();
        }
    });
    let mut line = Transport::new(own, offer());
    line.greet().unwrap();
    line.exchange(None).unwrap();
    let message = [&[100][..], &b"the same words ".repeat(20)].concat();
    for nth in 0..4 {
        if nth == 2 {
            line.enter();
        }
        line.send(&message).unwrap();
        assert_eq!(line.recv().unwrap(), message);
    }
    server.join().unwrap();
}

#[test]
fn files_over_sftp() {
    let site = Arc::new(site());
    let (stream, _) = reach(&site);
    let mut sftp = sftp::Sftp::new(enter(stream, Offer::default())).unwrap();
    let code = |result: sftp::Result<()>| match result {
        Err(sftp::Error::Status(code)) => code,
        _ => 0,
    };
    assert_eq!(sftp.real(b"").unwrap(), b"/home/user");
    sftp.make_dir(b"d", 0o755).unwrap();
    assert_eq!(code(sftp.make_dir(b"d", 0o755)), 4);
    assert_eq!(code(sftp.make_dir(b"x/d", 0o755)), sftp::MISSING);
    sftp.rename(b"a", b"d/a").unwrap();
    sftp.link(b"d/a", b"l").unwrap();
    assert_eq!(sftp.read_link(b"l").unwrap(), b"d/a");
    assert!(sftp.stat(b"l", false).unwrap().is_link());
    assert_eq!(sftp.stat(b"l", true).unwrap().size, Some(6));
    assert_eq!(whole(&mut sftp, b"l", None), b"hello\n");
    let set = sftp::Attributes {
        mode: Some(0o600),
        ..sftp::Attributes::default()
    };
    sftp.set(b"d/a", &set).unwrap();
    // What is known of an open file is not that of its path.
    let handle = sftp.open(b"d/a", sftp::READS, None).unwrap();
    assert_eq!(sftp.known(&handle, b"").unwrap().0.size, Some(6));
    sftp.close(handle).unwrap();
    assert_eq!(sftp.stat(b"d/a", true).unwrap().mode, Some(0o100600));
    let handle = sftp.open_dir(b".").unwrap();
    let mut names = Vec::new();
    loop {
        let some = sftp.entries(&handle).unwrap();
        if some.is_empty() {
            break;
        }
        names.extend(some.into_iter().map(|entry| entry.name));
    }
    sftp.close(handle).unwrap();
    assert_eq!(names, [&b"."[..], b"..", b"d", b"l"]);
    assert_eq!(code(sftp.remove_dir(b"d")), 4);
    sftp.remove(b"l").unwrap();
    sftp.remove(b"d/a").unwrap();
    sftp.remove_dir(b"d").unwrap();
    assert_eq!(code(sftp.open_dir(b"d").map(drop)), sftp::MISSING);
}

/// More than one program runs in a session, one after the other.
#[test]
fn files_over_scp() {
    let site = Arc::new(site());
    let (stream, server) = reach(&site);
    let mut session = enter(stream, Offer::default());
    let bytes = vec![b'x'; 9 << 20];
    let mut file =
        scp::upload(&mut session, b"/home/user/it's", 0o640, bytes.len() as u64).unwrap();
    file.write(&bytes).unwrap();
    file.close().unwrap();
    assert_eq!(site.disk()[&b"home/user/it's"[..]].mode, 0o640);
    let mut file = scp::download(&mut session, b"it's").unwrap();
    assert_eq!((file.size, file.mode), (bytes.len() as u64, 0o640));
    let mut size = 0;
    loop {
        let some = file.piece().unwrap();
        if some.is_empty() {
            break;
        }
        size += some.len();
    }
    file.close().unwrap();
    assert_eq!(size, bytes.len());
    let said = |failed| match failed {
        Some(scp::Failed::Said(said)) => String::from_utf8(said).unwrap(),
        _ => String::new(),
    };
    let missing = scp::download(&mut session, b"none").err();
    assert_eq!(
        said(missing),
        "scp: /home/user/none: No such file or directory"
    );
    let missing = scp::upload(&mut session, b"none/x", 0o644, 1).err();
    assert!(said(missing).ends_with("No such file or directory"));
    session.bye();
    drop(session);
    server.join().unwrap().unwrap();
}

/// Some servers tell about a path, but not about an open file.
#[test]
fn a_file_that_only_its_path_tells_about() {
    let mut site = site();
    site.handles = false;
    let site = Arc::new(site);
    let (stream, _) = reach(&site);
    let mut sftp = sftp::Sftp::new(enter(stream, Offer::default())).unwrap();
    let (file, known) = sftp.look(b"a", 0).unwrap();
    assert!(file.guessed && known.size == Some(6));
    file.close().unwrap();
    let handle = sftp.open(b"a", sftp::READS, None).unwrap();
    let (known, guessed) = sftp.known(&handle, b"a").unwrap();
    assert!(guessed && known.size == Some(6));
    sftp.close(handle).unwrap();
    // The end that the path names can be another one than that of the open file.
    for (now, ends) in [("other\n", true), ("longer\n", false), ("less\n", false)] {
        *site.swap.lock().unwrap() = Some(now.into());
        let (mut file, known) = sftp.look(b"a", 0).unwrap();
        let size = known.size.unwrap();
        assert_eq!((size, file.ends(size).unwrap()), (now.len() as u64, ends));
        file.close().unwrap();
        site.put(b"home/user/a", Node::File(b"hello\n".to_vec()), 0o644);
    }
}

/// One that tells about an open file, but not how large it is.
#[test]
fn a_size_that_only_the_path_tells() {
    let mut site = site();
    site.open_sizes = false;
    let site = Arc::new(site);
    let (stream, _) = reach(&site);
    let mut sftp = sftp::Sftp::new(enter(stream, Offer::default())).unwrap();
    let handle = sftp.open(b"a", sftp::READS, None).unwrap();
    let (known, guessed) = sftp.known(&handle, b"a").unwrap();
    assert!(guessed && known.size == Some(6) && known.mode == Some(0o100644));
}

/// A server for one client, which does what it is told after the login.
fn after_the_login(
    does: impl FnOnce(&mut Transport<Line>) -> super::Result<()> + Send + 'static,
) -> super::Result<Session<Line>> {
    let (own, theirs) = pair();
    thread::spawn(move || {
        let offer = Offer {
            hosts: vec![Kind::Ed25519],
            ..Offer::default()
        };
        let mut line = Transport::new(line(theirs), offer);
        line.serves = true;
        line.versions[1] = b"SSH-2.0-other".to_vec();
        line.own = vec![Own::new(Arc::new(known_key(Kind::Ed25519).unwrap()))];
        line.greet().unwrap();
        line.exchange(None).unwrap();
        // A client that has enough of it leaves.
        let _ = does(&mut line);
    });
    let offer = Offer {
        limit: 100_000,
        ..Offer::default()
    };
    let mut login = Unproven::open(own, offer)?.accept();
    login.begin(b"user")?;
    Ok(login.enter().unwrap())
}
/// Once a server knows the user, it can take fewer signatures than it said before.
#[test]
fn signatures_for_the_user_who_logs_in() {
    use super::{
        transport::SIGNATURES,
        wire::{Fields, Put},
    };
    let (own, theirs) = pair();
    let server = thread::spawn(move || {
        let mut line = Transport::new(line(theirs), Offer::default());
        line.serves = true;
        line.versions[1] = b"SSH-2.0-other".to_vec();
        line.own = vec![Own::new(Arc::new(known_key(Kind::Ed25519).unwrap()))];
        line.greet().unwrap();
        line.exchange(None).unwrap();
        assert!(line.informed && !line.retold);
        line.inform(&[(SIGNATURES, b"rsa-sha2-512,rsa-sha2-256")])
            .unwrap();
        line.recv().unwrap();
        line.say(&[6]).unwrap();
        line.recv().unwrap();
        assert!(line.retold);
        line.inform(&[(SIGNATURES, b"rsa-sha2-256")]).unwrap();
        let mut failure = vec![51];
        failure.string(b"publickey");
        failure.push(0);
        line.say(&failure).unwrap();
        let request = line.recv().unwrap();
        line.say(&failure).unwrap();
        line.flush().unwrap();
        let mut fields = Fields(&request[1..]);
        for _ in 0..3 {
            fields.string().unwrap();
        }
        assert!(fields.flag().unwrap());
        fields.string().unwrap().to_vec()
    });
    let mut login = Unproven::open(own, Offer::default()).unwrap().accept();
    login.begin(b"user").unwrap();
    let key = Key::read(text(2).as_bytes(), None).unwrap();
    login.key(&key).unwrap();
    assert_eq!(server.join().unwrap(), b"rsa-sha2-256");
}
/// What a server says at the end goes to a terminal, in UTF-8.
#[test]
fn last_words() {
    let left = after_the_login(|line| {
        use super::wire::Put;
        let mut message = vec![1, 0, 0, 0, 2];
        message.string("caf\u{e9} \u{9b}31m\x1b[1m \u{85}".as_bytes());
        line.send(&message)?;
        line.flush()
    });
    let error = left.err().unwrap().to_string();
    assert_eq!(error, "the server ended the session: caf\u{e9} ?31m?[1m ?");
}
/// A server that never answers with its lists cannot fill the memory with something
/// else.
#[test]
fn new_keys_that_do_not_come() {
    let mut session = after_the_login(|line| {
        for reply in [&[6][..], &[52]] {
            line.recv()?;
            line.send(reply)?;
            line.flush()?;
        }
        line.enter();
        // The client says that it does not know this one, and new keys are due then.
        let message = [200; 30_000];
        loop {
            line.say(&message)?;
            line.flush()?;
        }
    })
    .unwrap();
    let error = session.subsystem("sftp").unwrap_err().to_string();
    assert_eq!(error, "the server sent too much instead of its new keys");
}
