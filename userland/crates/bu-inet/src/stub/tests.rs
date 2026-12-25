use super::*;
use std::{
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

/// The parts of a reply: its flags beside those of every one, and its records.
type Said = (u16, Vec<(&'static str, u16, Vec<u8>)>);
/// A name server that says what `rule` has for a name, a kind, and whether the
/// question came over TCP. It goes on until the tests end.
struct Peer {
    address: SocketAddr,
    asked: Arc<Mutex<Vec<String>>>,
}
impl Peer {
    fn new(rule: impl Fn(&str, u16, bool) -> Option<Said> + Send + Clone + 'static) -> Self {
        let datagrams = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = datagrams.local_addr().unwrap();
        let streams = TcpListener::bind(address).unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let answer = {
            let asked = asked.clone();
            move |bytes: &[u8], stream| {
                let mut r = Reader { bytes, at: 12 };
                let name = r.name().unwrap();
                let kind = r.word().unwrap();
                let text = shown(&name);
                let mark = if stream { " tcp" } else { "" };
                asked.lock().unwrap().push(format!("{text} {kind}{mark}"));
                let (flags, records) = rule(&text, kind, stream)?;
                let mut out = [&bytes[..2], &(0x8180 | flags).to_be_bytes()].concat();
                out.extend([0, 1, 0, records.len() as u8, 0, 0, 0, 0]);
                out.extend(&bytes[12..r.at + 2]);
                for (owner, kind, data) in records {
                    out.extend(message::name(owner.as_bytes(), &[0]).unwrap());
                    out.extend(kind.to_be_bytes());
                    out.extend([0, 1, 0, 0, 0, 60, 0, data.len() as u8]);
                    out.extend(data);
                }
                Some(out)
            }
        };
        let over = answer.clone();
        thread::spawn(move || {
            let mut bytes = [0; 512];
            while let Ok((len, from)) = datagrams.recv_from(&mut bytes) {
                if let Some(reply) = answer(&bytes[..len], false) {
                    // Neither of the first two is a reply to the question.
                    let mut other = reply.clone();
                    other[0] ^= 1;
                    datagrams.send_to(&reply[..11], from).unwrap();
                    datagrams.send_to(&other, from).unwrap();
                    datagrams.send_to(&reply, from).unwrap();
                }
            }
        });
        thread::spawn(move || {
            for stream in streams.incoming() {
                let mut stream = stream.unwrap();
                let mut len = [0; 2];
                stream.read_exact(&mut len).unwrap();
                let mut bytes = vec![0; u16::from_be_bytes(len).into()];
                stream.read_exact(&mut bytes).unwrap();
                let reply = over(&bytes, true).unwrap();
                stream
                    .write_all(&(reply.len() as u16).to_be_bytes())
                    .unwrap();
                stream.write_all(&reply).unwrap();
            }
        });
        Self { address, asked }
    }
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}
fn shown(name: &Name) -> String {
    let (mut text, mut rest) = (Vec::new(), &name[..]);
    while let [len @ 1..=63, more @ ..] = rest {
        text.push(String::from_utf8(more[..usize::from(*len)].into()).unwrap());
        rest = &more[usize::from(*len)..];
    }
    text.join(".")
}
fn rules(servers: &[SocketAddr], text: &str) -> Resolver {
    let mut rules = Resolver::default();
    rules.read(text.as_bytes(), 53);
    rules.servers = servers.into();
    rules
}
const FOUR: [u8; 4] = [192, 0, 2, 1];
/// What the tests ask about. Any other name is not there.
fn usual(name: &str, kind: u16, stream: bool) -> Option<Said> {
    let own = |owner| (0, vec![(owner, A, FOUR.to_vec())]);
    let first = name.split('.').next().unwrap();
    Some(match (first, kind) {
        ("silent", _) | ("half", AAAA) => return None,
        ("half", _) => own("half.test"),
        ("broken", _) | ("four", AAAA) => (2, vec![]),
        ("unread", _) => (1, vec![]),
        ("four", _) => own("four.test"),
        ("bare", _) => (0, vec![]),
        ("short", _) if !stream => (0x200, vec![]),
        ("short", A) => own("short.test"),
        ("alias", A) => {
            let target = |name: &[u8]| message::name(name, &[0]).unwrap();
            let next = ("mid.test", CNAME, target(b"end.test"));
            let first = ("alias.test", CNAME, target(b"mid.test"));
            (
                0,
                vec![
                    first,
                    next,
                    ("END.test", A, FOUR.to_vec()),
                    ("x.test", A, vec![9; 4]),
                ],
            )
        }
        ("short" | "alias", _) => (0, vec![]),
        _ => (3, vec![]),
    })
}
fn reason(name: &str, rules: &Resolver) -> String {
    let text = find(name.as_bytes(), rules).unwrap_err().to_string();
    text.rsplit(": ").next().unwrap().into()
}

#[test]
fn a_lookup_ends_when_no_server_can_tell() {
    // Nothing is behind a port that was open a moment ago.
    let gone = UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let again = "Temporary failure in name resolution";
    let start = Instant::now();
    let conf = "search a.test b.test\n";
    assert_eq!(reason("name", &rules(&[gone, gone], conf)), again);
    let peer = Peer::new(usual);
    assert_eq!(reason("broken.test", &rules(&[peer.address], "")), again);
    assert_eq!(peer.asked().len(), 4);
    assert_eq!(
        reason("none.test", &rules(&[peer.address], "")),
        "Name or service not known"
    );
    assert_eq!(peer.asked(), ["none.test 1", "none.test 28"]);
    assert_eq!(
        reason("unread.test", &rules(&[peer.address], "")),
        "Name or service not known"
    );
    assert_eq!(peer.asked().len(), 2);
    assert_eq!(
        reason("bare.test", &rules(&[peer.address], "")),
        "No address associated with hostname"
    );
    // Another server can have what the first does not say.
    let says = |code| Peer::new(move |_, _, _| Some((code, vec![]))).address;
    for first in [gone, says(5), says(1)] {
        let (_, found) = find(b"alias.test", &rules(&[first, peer.address], "")).unwrap();
        assert_eq!(found, [IpAddr::from(FOUR)]);
    }
    assert!(start.elapsed() < Duration::from_secs(4));
}
#[test]
fn replies_give_the_name_and_the_addresses() {
    let peer = Peer::new(usual);
    let find = |name: &[u8], conf| find(name, &rules(&[peer.address], conf)).unwrap();
    let four = |name: &str| (name.as_bytes().to_vec(), vec![IpAddr::from(FOUR)]);
    assert_eq!(find(b"alias.test", ""), four("end.test"));
    assert_eq!(find(b"four.test.", ""), four("four.test"));
    peer.asked();
    assert_eq!(find(b"short.test", ""), four("short.test"));
    let asked = [
        "short.test 1",
        "short.test 1 tcp",
        "short.test 28",
        "short.test 28 tcp",
    ];
    let mut own = peer.asked();
    own.sort();
    assert_eq!(own, asked);
    assert_eq!(
        find(b"alias.test", "options use-vc no-aaaa\n"),
        four("end.test")
    );
    assert_eq!(peer.asked(), ["alias.test 1 tcp"]);
}
#[test]
fn the_search_list_goes_by_the_dots() {
    let peer = Peer::new(usual);
    let asked = |name: &str, more: &str| {
        let conf = format!("domain x\nsearch a.test b.test.\noptions no-aaaa {more}\n");
        let _ = find(name.as_bytes(), &rules(&[peer.address], &conf));
        peer.asked().join(",").replace(" 1", "")
    };
    assert_eq!(asked("n", ""), "n.a.test,n.b.test,n");
    assert_eq!(asked("n.x", ""), "n.x,n.x.a.test,n.x.b.test");
    assert_eq!(asked("n.x", "ndots:2"), "n.x.a.test,n.x.b.test,n.x");
    assert_eq!(asked("n.", ""), "n");
    let root = "ndots:2\nsearch . a.test";
    assert_eq!(asked("n.x", root), "n.x,n.x.a.test");
    assert_eq!(asked("n.x", "\nsearch a.test ."), "n.x,n.x.a.test");
    assert_eq!(asked("n", "no-tld-query\nsearch ."), "n");
    assert_eq!(asked("n", "no-tld-query"), "n.a.test,n.b.test");
    assert_eq!(asked("-n", ""), "");
    assert_eq!(asked("n m", ""), "");
}
#[test]
fn time_and_turns() {
    let peers = [Peer::new(usual), Peer::new(usual)];
    let both = [peers[0].address, peers[1].address];
    let start = Instant::now();
    let took = |seconds: f32| {
        let took = start.elapsed().as_secs_f32();
        assert!(
            (seconds..seconds + 0.9).contains(&took),
            "{took} for {seconds}"
        );
    };
    // One second for each of two servers, once.
    let conf = "search a\noptions timeout:1 attempts:1\n";
    reason("silent.", &rules(&both, conf));
    assert_eq!((peers[0].asked().len(), peers[1].asked().len()), (2, 2));
    took(2.0);
    // Only the question that is open goes on to the next server.
    let (_, found) = find(b"half.test", &rules(&both, conf)).unwrap();
    assert_eq!(found, [IpAddr::from(FOUR)]);
    assert_eq!(peers[1].asked(), ["half.test 28"]);
    took(4.0);
    for _ in 0..2 {
        peers[0].asked();
        find(b"alias.test", &rules(&both, "options rotate\n")).unwrap();
        find(b"alias.test", &rules(&both, "options rotate\n")).unwrap();
        assert_eq!(peers[0].asked().len(), 2);
    }
}
#[test]
fn some_names_need_no_server() {
    assert_eq!(
        host(b"127.1").unwrap(),
        (b"127.1".to_vec(), vec![Ipv4Addr::LOCALHOST.into()])
    );
    let (name, found) = host(b"LOCALHOST").unwrap();
    assert_eq!(name, b"localhost");
    assert!(found.iter().all(IpAddr::is_loopback));
}
/// The reply for AAAA is cut short and comes first, and TCP says nothing.
#[test]
fn a_reply_that_is_cut_short_costs_no_other() {
    let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = peer.local_addr().unwrap();
    let _quiet = TcpListener::bind(address).unwrap();
    thread::spawn(move || {
        let mut asked = [[0; 64]; 2].map(|mut bytes| {
            let (len, from) = peer.recv_from(&mut bytes).unwrap();
            (bytes[..len].to_vec(), from)
        });
        asked.sort_by_key(|(bytes, _)| bytes[bytes.len() - 3] != AAAA as u8);
        for ((bytes, from), more) in asked.iter().zip([None, Some(FOUR)]) {
            let flags = if more.is_none() { 0x83 } else { 0x81 };
            let head = [&bytes[..2], &[flags, 0x80, 0, 1, 0]].concat();
            let count = [more.is_some().into(), 0, 0, 0, 0];
            let record =
                more.map(|ip| [&[192, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4], &ip[..]].concat());
            let reply = [&head, &count[..], &bytes[12..], &record.unwrap_or_default()].concat();
            peer.send_to(&reply, from).unwrap();
        }
    });
    let conf = "options timeout:1 attempts:1\n";
    let (_, found) = find(b"four.test", &rules(&[address], conf)).unwrap();
    assert_eq!(found, [IpAddr::from(FOUR)]);
}
#[test]
fn a_late_reply_counts() {
    let late = Peer::new(|name, kind, _| {
        thread::sleep(Duration::from_millis(1300));
        usual(name, kind, false)
    });
    let conf = "options timeout:1 no-aaaa\n";
    assert!(find(b"four.test", &rules(&[late.address], conf)).is_ok());
}
#[test]
fn addresses_stand_in_the_order_to_try() {
    let ip = |text: &str| text.parse::<IpAddr>().unwrap();
    let order = |found: &[&str], from: &[(&str, &str)]| {
        let source = |to: IpAddr| from.iter().find(|own| ip(own.0) == to).map(|own| ip(own.1));
        let found = sorted(found.iter().map(|text| ip(text)).collect(), source);
        found
            .iter()
            .map(IpAddr::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (four, six) = ("198.51.100.121", "2001:db8:1::1");
    let own = [(four, "192.0.2.1"), (six, "2001:db8:1::2")];
    // The examples of RFC 6724, section 10.2, and what has no way there last.
    assert_eq!(order(&[four, six], &own), format!("{six} {four}"));
    assert_eq!(order(&[six, four], &own[..1]), format!("{four} {six}"));
    assert_eq!(
        order(&[six, four], &[own[0], (six, "fe80::1")]),
        format!("{four} {six}")
    );
    let away = [("fe80::1", "fe80::2"), (six, "2001:db8:1::2")];
    assert_eq!(order(&[six, "fe80::1"], &away), format!("fe80::1 {six}"));
    let old = [
        ("2002:c633:6401::1", "2002:c633:6401::2"),
        (six, "2001:db8:1::2"),
    ];
    assert_eq!(order(&[old[0].0, six], &old), format!("{six} {}", old[0].0));
    // A server puts the addresses of IPv4 in another order for each client.
    let many = ["192.0.2.9", "192.0.2.3", "10.0.0.1"];
    assert_eq!(
        order(&many, &many.map(|to| (to, "10.0.0.2"))),
        many.join(" ")
    );
}
