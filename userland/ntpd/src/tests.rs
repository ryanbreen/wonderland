use super::*;
use crate::{
    access,
    config::{line, Fault, Number, Secure, Target},
    discipline::Clock,
    packet::{Packet, CLIENT, SERVER},
    peer::{flash, Event, Peer},
    stamp::Stamp,
};
use std::net::{IpAddr, SocketAddr};

/// A folder of its own for a test, with these files.
pub(super) struct Folder(pub PathBuf);
impl Folder {
    pub fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("ntpd-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self(dir)
    }
    fn load(&self, name: &str) -> (io::Result<Vec<Line>>, Vec<String>) {
        self.load_named(name, true)
    }
    fn load_named(&self, name: &str, named: bool) -> (io::Result<Vec<Line>>, Vec<String>) {
        let mut said = Vec::new();
        let result = config::load(&self.0.join(name), named, &mut |text| said.push(text));
        (result, said)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn hosts(lines: &[Line]) -> Vec<String> {
    let host = |line: &Line| match line {
        Line::Source(source) => Some(String::from_utf8_lossy(&source.host).into_owned()),
        _ => None,
    };
    lines.iter().filter_map(host).collect()
}

#[test]
fn the_file_that_debian_ships() {
    let folder = Folder::new(
        "debian",
        &[(
            "ntp.conf",
            "# comment\n\ndriftfile /var/lib/ntpsec/ntp.drift\ntos maxclock 11\n\
             tos minclock 4 minsane 3\npool 0.debian.pool.ntp.org iburst\n\
             restrict default kod nomodify noquery limited\nrestrict 127.0.0.1\nrestrict ::1\n",
        )],
    );
    let (lines, said) = folder.load("ntp.conf");
    let lines = lines.unwrap();
    assert_eq!(said, [""; 0]);
    assert_eq!(hosts(&lines), ["0.debian.pool.ntp.org"]);
    assert!(lines.contains(&Line::Set(Number::MaxClock, 11.0)));
    assert!(lines.contains(&Line::Set(Number::MinSane, 3.0)));
    let any: IpAddr = "0.0.0.0".parse().unwrap();
    let flags = access::KOD | access::NOMODIFY | access::NOQUERY | access::LIMITED;
    assert!(lines.contains(&Line::Restrict(Target::Net(any, any), flags)));
}

#[test]
fn a_reference_clock_and_its_fudge_lines() {
    let source = |text: &str| match &line(text.as_bytes()).unwrap()[..] {
        [Line::Source(source)] => source.clone(),
        other => panic!("{text}: {other:?}"),
    };
    let one = source("refclock nmea unit 3 path /dev/x baud 4800 flag1 1 time2 0.1 refid PPS minpoll 4 prefer");
    assert_eq!((one.host.as_slice(), one.minpoll, one.maxpoll, one.prefer), (&b"127.127.20.3"[..], 4, 4, true));
    let mut device = one.clock.unwrap();
    assert_eq!((device.label().as_str(), device.refid(), device.stratum()), ("NMEA(3)", *b"PPS\0", 0));
    let Line::Fudge(kind, unit, fudge) = &line(b"fudge 127.127.20.3 time1 0.5g stratum 3").unwrap()[0] else {
        panic!("a fudge line")
    };
    assert_eq!((*kind, *unit, fudge.eras), (device.kind, device.unit, 1));
    device.fudge.add(fudge);
    assert_eq!((device.first(), device.fudge.second, device.stratum()), (0.5, Some(0.1), 3));
    // The receivers of the generic driver have delays of their own.
    let two = source("server 127.127.8.1 mode 14").clock.unwrap();
    assert_eq!((two.label().as_str(), two.refid(), two.first()), ("RAW_DCF77(1)", *b"DCFa", 0.258));
    let gone = line(b"unpeer clock shm unit 2").unwrap();
    assert_eq!(gone, [Line::Unpeer(b"127.127.28.2".to_vec())]);
    for text in ["refclock shm flag5 1", "refclock shm refid ABCDE", "refclock shm stratum 16",
        "refclock x", "refclock shm iburst key 1", "fudge 127.0.0.1 time1 1", "fudge 127.127.28.0 mode 1"]
    {
        assert!(matches!(line(text.as_bytes()), Err(Fault::Syntax(..))), "{text}");
    }
}

#[test]
fn faults_of_a_line() {
    // What does not exist is a syntax error, and the line is skipped.
    for (text, column) in [
        ("drfitfile /x", 1),
        ("server 127.0.0.1 perfer", 18),
        ("server 127.0.0.1 minpoll 18", 26),
        ("tos minsane x", 13),
        ("driftfile /a b", 14),
        ("server", 7),
    ] {
        match line(text.as_bytes()) {
            Err(Fault::Syntax(at, _)) => assert_eq!(at, column, "{text}"),
            other => panic!("{text}: {other:?}"),
        }
    }
    for text in [
        "refclock gpsd",
        "refclock generic subtype 11",
        "refclock trimble subtype 4",
        "server 127.127.5.0",
        "phone 0123456789",
        "tinker huffpuff 7200",
        "tinker step 0 tick 0.001 panic 0",
    ] {
        assert!(matches!(line(text.as_bytes()), Err(Fault::Lacking(_))), "{text}");
    }
    // A host that a broken line would leave open stops the start.
    for text in
        ["server x nts key 1", "server x nts version 3", "server x aead AES_SIV_CMAC_256", "server x:4460",
            "server x flag1 1 iburst", "server x path /dev/x", "server x nts ca", "server x nts aead AES", "nts", "nts enabled", "nts cert", "nts maxtls TLS1.2",
            "nts tlsciphersuites TLS_AES_256_GCM_SHA384:x", "nts tlsecdhcurves x",
            "restrict default nomodfy", "restrict 10.0.0.0 mask x", "server x key 0", "trustedkey 1...4",
            "interface lisen eth0", "interface listen 192.0.2.1/33", "interface listen"]
    {
        assert!(matches!(line(text.as_bytes()), Err(Fault::Unsafe(_))), "{text}");
    }
    let trusted = line(b"trustedkey 1 (5 ... 9) # comment").unwrap();
    assert_eq!(trusted, [Line::Trust(1, 1), Line::Trust(5, 9)]);
    assert_eq!(
        line(b"tinker step 0.5 stepout 300").unwrap(),
        [
            Line::Set(Number::StepForward, 0.5),
            Line::Set(Number::StepBack, 0.5),
            Line::Set(Number::Stepout, 300.0)
        ]
    );
    let nts = |text: &[u8]| match line(text).unwrap().remove(0) {
        Line::Source(source) => (source.host, source.port, source.nts.unwrap()),
        other => panic!("{other:?}"),
    };
    for (text, host, port) in [
        ("server a.example nts", "a.example", 4460),
        ("server a.example:123 nts", "a.example", 123),
        ("server [2001:db8::1]:44 nts", "2001:db8::1", 44),
        ("pool 2001:db8::1 nts port 123", "2001:db8::1", 4460),
    ] {
        let (name, time, own) = nts(text.as_bytes());
        assert_eq!((name, time, own.port, own.anyone), (host.into(), 123, port, false));
    }
    assert_eq!(
        line(b"nts key /k cert /c aead AES_SIV_CMAC_512 mintls TLS1.3 enable").unwrap(),
        [
            Secure::Key("/k".into()),
            Secure::Certificate("/c".into()),
            Secure::Aead(17),
            Secure::Serve(true)
        ]
        .map(Line::Secure)
    );
    let value = Line::Variable("place".into(), "in a rack".into(), true);
    assert_eq!(line(b"setvar place = \"in a rack\" default").unwrap(), [value]);
}

#[test]
fn includes_start_at_their_file() {
    let large = "#".repeat(40 * 1024);
    let folder = Folder::new(
        "include",
        &[
            ("a", "includefile b\nserver 127.0.0.1\nfoo\nserver 127.0.0.4\n"),
            ("b", "server 127.0.0.2\n"),
            ("lost", "server time.example nts nst\nservre time.example nts\nrestrict default nopeer\n\
                broadcastclient\nincludefile\nenable stats\n"),
            ("loop", "includefile loop\n"),
            ("gone", "server 127.0.0.1\nincludefile none\n"),
            ("main", "includefile conf.d\nserver 127.0.0.3\n"),
            ("sub/main", "server 127.0.0.1\n"),
            ("sub/ntp.d/b.conf", "server 127.0.0.3\n"),
            ("sub/ntp.d/a.conf", "server 127.0.0.2\n"),
            ("sub/ntp.d/README", "server 127.0.0.4\n"),
            ("conf.d/b.conf", "server 127.0.0.2\n"),
            ("conf.d/a.conf", "includefile more\n"),
            ("conf.d/more", "server 127.0.0.1\n"),
            ("conf.d/c.conf~", "server 127.0.0.9\n"),
            ("conf.d/old.conf/x", ""),
            ("big/d.conf", &large),
            ("big/e.conf", &large),
        ],
    );
    let (lines, said) = folder.load("a");
    let lines = lines.unwrap();
    // DHCP is not to take the place of a source, whatever is wrong with its line.
    let lost = |lines: &[Line]| -> Vec<String> {
        let place = |line: &Line| match line {
            Line::Lost(place) => Some(place[place.rfind(' ').unwrap() + 1..].into()),
            _ => None,
        };
        lines.iter().filter_map(place).collect()
    };
    assert_eq!(lost(&lines), ["3"]);
    assert_eq!(lost(&folder.load("lost").0.unwrap()), ["1", "2", "4", "5"]);
    assert_eq!(hosts(&lines), ["127.0.0.2", "127.0.0.1", "127.0.0.4"]);
    assert!(said[0].contains("line 3: column 1 syntax error") && said.len() == 1, "{said:?}");
    assert!(folder.load("loop").0.is_err());
    // What a file asks for is not known without it. Only the usual one may be
    // missing.
    for name in ["gone", "none", "sub/none"] {
        let why = folder.load(name).0.unwrap_err().to_string();
        assert!(why.starts_with("cannot read ") && why.contains("none"), "{why}");
    }
    assert_eq!(hosts(&folder.load("main").0.unwrap()), ["127.0.0.1", "127.0.0.2", "127.0.0.3"]);
    // The folder ntp.d belongs to the file next to it, also without that file.
    let (lines, said) = folder.load("sub/main");
    assert_eq!((hosts(&lines.unwrap()).len(), said.len()), (3, 0));
    let (lines, said) = folder.load_named("sub/none", false);
    assert_eq!((hosts(&lines.unwrap()), said.len()), (vec!["127.0.0.2".into(), "127.0.0.3".into()], 1));
    assert!(folder.load("big").0.unwrap_err().to_string().contains("64 KiB"));
}

#[test]
fn dhcp_offers_servers() {
    let text = "#PROTO: DHCP\nnameserver 10.0.0.1\nntpserver 10.0.0.2\nntpserver 10.0.0.2\n\
                ntpserver 224.0.0.1\nntpserver x\nntpserver 10.0.0.3\n";
    let folder = Folder::new("dhcp", &[("pnp", text)]);
    let found: Vec<_> = config::dhcp(&folder.0.join("pnp")).iter().map(IpAddr::to_string).collect();
    assert_eq!(found, ["10.0.0.2", "10.0.0.3"]);
    assert!(config::dhcp(&folder.0.join("absent")).is_empty());
}

#[test]
fn debians_configuration_file_comes_first() {
    let [debian, plain] = FILES;
    assert_eq!(default_file(|_| true), debian);
    assert_eq!(default_file(|file| file == plain), plain);
    assert_eq!(default_file(|_| false), debian);
}

/// The answer of a server that is `ahead` seconds before this host.
pub(super) fn reply(request: &Packet, ahead: f64) -> Packet {
    let there = Stamp::now().plus(ahead);
    Packet {
        version: 4,
        mode: SERVER,
        stratum: 1,
        precision: -20,
        refid: *b"GPS\0",
        origin: request.transmit,
        // Its clock was never set by another one.
        reference: Stamp(0),
        receive: there,
        transmit: there,
        ..Packet::default()
    }
}

#[test]
fn only_the_answer_to_the_last_request_counts() {
    let source = Source { iburst: true, ..Source::new(b"192.0.2.1", false) };
    let mut peer = Peer::new(1, source, true, 0.0);
    let mut now = 0.0;
    for cookie in 1..=6 {
        assert_eq!(peer.next, now);
        let request = peer.poll(now, 6, Stamp(cookie), 0.0).unwrap();
        // The request tells nobody what time it is here.
        assert_eq!((request.transmit, request.mode), (Stamp(cookie), CLIENT));
        let good = reply(&request, 2.0 + 1e-5 * cookie as f64);
        for bad in [
            Packet { origin: Stamp(99), ..good },
            Packet { mode: 5, ..good },
            Packet { version: 3, ..good },
        ] {
            assert!(!peer.answer(&bad, true, now, 1e-6));
            assert_eq!(peer.flash, flash::BOGUS);
        }
        peer.answer(&good, true, now, 1e-6);
        assert_eq!(peer.flash, 0);
        assert!(!peer.answer(&good, true, now, 1e-6));
        assert_eq!(peer.flash, flash::DUPLICATE);
        now += 2.0;
    }
    assert!((peer.offset - 2.0).abs() < 0.01, "{}", peer.offset);
    assert_eq!((peer.reach, peer.next), (1, 74.0));
    // What a server said is not used any more once it is unreachable.
    for _ in 0..8 {
        assert!(peer.offset > 1.0);
        peer.poll(peer.next, 6, Stamp(9), 0.0);
    }
    assert_eq!((peer.reach, peer.offset, peer.news.pop()), (0, 0.0, Some(Event::Unreachable)));
    // 48 bytes in, 48 bytes out.
    let packet = reply(&Packet::default(), -7.0);
    assert_eq!(Packet::read(&packet.bytes()), Some(packet));
}

#[test]
fn a_silent_server_is_given_up_at_any_interval() {
    for (minpoll, end) in [(0, 2.0), (1, 2.0), (6, 2.0)] {
        let source = Source { minpoll, maxpoll: minpoll, ..Source::new(b"192.0.2.1", false) };
        let mut peer = Peer::new(1, source, true, 0.0);
        let mut now = 0.0;
        while !peer.exhausted(now) && now < 60.0 {
            if peer.next <= now {
                peer.poll(now, 6, Stamp(1), 0.0);
            }
            now += 0.25;
        }
        assert_eq!(now, end, "{minpoll}");
    }
}

#[test]
fn a_server_can_ask_for_fewer_questions_or_none() {
    let kiss = |code: &[u8; 4], poll| {
        let mut peer = Peer::new(1, Source::new(b"192.0.2.1", false), true, 0.0);
        let request = peer.poll(0.0, 6, Stamp(7), 0.0).unwrap();
        let packet = Packet { leap: 3, stratum: 0, refid: *code, poll, ..reply(&request, 0.0) };
        // One that somebody made up has no effect.
        peer.answer(&Packet { origin: Stamp(8), ..packet }, true, 0.1, 1e-6);
        assert!(!peer.denied && peer.next == 64.0);
        peer.answer(&packet, true, 0.1, 1e-6);
        peer
    };
    let rate = kiss(b"RATE", 9);
    assert_eq!((rate.hpoll, rate.next.round(), rate.denied), (9, 512.0, false));
    let mut deny = kiss(b"DENY", 6);
    assert!(deny.denied && deny.news.contains(&Event::AccessDenied));
    assert_eq!(deny.poll(1000.0, 6, Stamp(9), 0.0), None);
}

pub(super) struct NoClock;
impl Clock for NoClock {
    fn step(&mut self, _: f64) -> io::Result<()> {
        unreachable!()
    }
    fn slew(&mut self, _: f64, _: f64) -> io::Result<()> {
        unreachable!()
    }
    fn rate(&mut self, _: f64) -> io::Result<()> {
        Ok(())
    }
    fn tell(&mut self, _: f64, _: f64, _: u8, _: i32) -> io::Result<()> {
        Ok(())
    }
}
pub(super) fn daemon(text: &str) -> Daemon<NoClock> {
    let mut daemon = Daemon::new(NoClock, Log::new(true, 0)).unwrap();
    daemon.log.mask = 0;
    for command in text.lines().flat_map(|l| line(l.as_bytes()).unwrap()) {
        daemon.apply(command).unwrap();
    }
    daemon
}
const ASKER: &str = "192.0.2.9:4000";
/// The status word or the error of an answer, and its data.
fn ask(daemon: &mut Daemon<NoClock>, operation: u8, id: u16, data: &str) -> Option<(u16, String)> {
    let mut packet = vec![0x16, operation, 0, 5, 0, 0];
    packet.extend(id.to_be_bytes());
    packet.extend([0, 0]);
    packet.extend((data.len() as u16).to_be_bytes());
    packet.extend(data.as_bytes());
    packet.resize(packet.len().next_multiple_of(4), 0);
    let answers = daemon.query(ASKER.parse().unwrap(), &packet, 0);
    let mut text = Vec::new();
    for (index, answer) in answers.iter().enumerate() {
        let field = |at: usize| usize::from(u16::from_be_bytes([answer[at], answer[at + 1]]));
        assert_eq!(answer[1] & 0x20 != 0, index + 1 < answers.len());
        assert_eq!((field(2), field(8)), (5, text.len()));
        assert!(answer.len() <= 480);
        text.extend(&answer[12..12 + field(10)]);
    }
    let status = u16::from_be_bytes([answers.first()?[4], answers[0][5]]);
    Some((status, String::from_utf8_lossy(&text).into_owned()))
}

#[test]
fn ntpq_reads_the_state() {
    let mut daemon = daemon("server 192.0.2.1\nserver 192.0.2.2 key 4\nsetvar place=attic default");
    let read = |daemon: &mut _, id, data: &str| ask(daemon, 2, id, data).unwrap();
    assert_eq!(read(&mut daemon, 0, "leap, refid,place").1, "leap=3, refid=INIT, place=attic\r\n");
    assert_eq!(read(&mut daemon, 1, "srcadr,reach").1, "srcadr=192.0.2.1, reach=0x0\r\n");
    let all = read(&mut daemon, 0, "").1;
    assert!(all.starts_with("leap=3, stratum=16,") && all.ends_with("place=attic\r\n"), "{all}");
    assert!(all.lines().all(|l| l.len() < 80), "{all}");
    assert!(read(&mut daemon, 1, "").1.contains("filtdisp= 16000.00"));
    // Unknown names, servers, and operations, and what needs a key.
    assert_eq!(read(&mut daemon, 0, "leap,nothing"), (0x0500, String::new()));
    assert_eq!(read(&mut daemon, 9, "").0, 0x0400);
    for (operation, code) in [(3, 0x0300), (8, 0x0100), (11, 0x0100), (4, 0x0400), (31, 0x0300)] {
        assert_eq!(ask(&mut daemon, operation, 0, "x").unwrap().0, code, "{operation}");
    }
    // A response is not a request, so two daemons cannot keep on talking.
    let from: SocketAddr = ASKER.parse().unwrap();
    assert!(daemon.query(from, &[0x16, 0x82, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0], 0).is_empty());
    assert!(daemon.query(from, &[0x16, 2, 0, 5], 0).is_empty());
}

#[test]
fn the_list_of_hosts_needs_a_nonce() {
    let mut daemon = daemon("");
    for host in 1..=40u8 {
        let local = [127, 0, 0, if host == 7 { 1 } else { 2 }].into();
        daemon.recent.note(([192, 0, 2, host].into(), 123), local, 0x23, 0, 0.0);
    }
    assert_eq!(ask(&mut daemon, 10, 0, "limit=9"), None);
    let forged = "nonce=eed9a7f7d8e0f883178fc8a4";
    assert_eq!(ask(&mut daemon, 10, 0, forged), None);
    let nonce = ask(&mut daemon, 12, 0, "").unwrap().1;
    let nonce = nonce.trim_end();
    let first = ask(&mut daemon, 10, 0, &format!("{nonce}, limit=25")).unwrap().1;
    assert!(first.contains("addr.24=192.0.2.25:123") && !first.contains("last.newest"));
    // The rest comes for who names the last one.
    let flat = first.replace("\r\n", " ");
    let last = flat.split(", ").map(str::trim).find_map(|i| i.strip_prefix("last.24=")).unwrap();
    let more = format!("{nonce}, addr.0=192.0.2.25:123, last.0={last}");
    let rest = ask(&mut daemon, 10, 0, &more).unwrap().1;
    assert!(rest.contains("addr.0=192.0.2.26:123") && rest.contains("last.newest"), "{rest}");
    assert_eq!(rest.matches("ct.").count(), 15);
    // Those that came to one address of this host. Another host's is no choice.
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let here = "127.0.0.1:123".parse().unwrap();
    daemon.net.add("lo".into(), here, socket, (false, true), false, 0.0, &mut daemon.log);
    for (address, count) in [("127.0.0.1", 1), ("127.0.0.1:9", 1), ("[::1]", 40)] {
        let some = ask(&mut daemon, 10, 0, &format!("{nonce}, laddr={address}")).unwrap().1;
        assert_eq!(some.matches("ct.").count(), count, "{some}");
    }
    // Where the system does not tell the address, the host is shown.
    daemon.recent.note(([192, 0, 2, 50].into(), 123), [0, 0, 0, 0].into(), 0x23, 0, 0.0);
    let some = ask(&mut daemon, 10, 0, &format!("{nonce}, laddr=127.0.0.1")).unwrap().1;
    assert_eq!(some.matches("ct.").count(), 2, "{some}");
    assert_eq!(ask(&mut daemon, 10, 0, &format!("{nonce}, laddr=x")).unwrap().0, 0x0500);
}

#[test]
fn only_the_control_key_changes_the_daemon() {
    let mut daemon = daemon("trustedkey 1 2\ncontrolkey 2");
    daemon.keys.load(b"1 MD5 one\n2 SHA1 two\n", &mut |_| {});
    let text = b"server 192.0.2.7 iburst";
    let request = |daemon: &mut Daemon<NoClock>, key| {
        let mut packet = vec![0x16, 8, 0, 5, 0, 0, 0, 0, 0, 0, 0, text.len() as u8];
        packet.extend(text);
        packet.push(0);
        daemon.keys.sign(key, &mut packet);
        packet
    };
    let from = ASKER.parse().unwrap();
    let mut broken = request(&mut daemon, 2);
    *broken.last_mut().unwrap() ^= 1;
    for packet in [request(&mut daemon, 1), broken] {
        assert_eq!(daemon.query(from, &packet, 0)[0][4], 1);
    }
    let good = request(&mut daemon, 2);
    assert_eq!(daemon.query(from, &good, access::NOMODIFY)[0][4], 1);
    assert!(daemon.peers.is_empty());
    let answer = &daemon.query(from, &good, 0)[0];
    assert_eq!(&answer[12..30], b"Config Succeeded\r\n");
    assert_eq!(daemon.keys.check(answer, answer.len() - 24), Some(2));
    assert_eq!(daemon.peers.len(), 1);
}
