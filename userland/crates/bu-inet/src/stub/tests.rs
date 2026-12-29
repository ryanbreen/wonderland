use super::*;
use std::{
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

/// Both kinds of addresses, in the order to try them.
fn find(name: &[u8], rules: &Resolver) -> io::Result<(Vec<u8>, Vec<IpAddr>)> {
    super::find(name, rules, Family::Any).map(|host| (host.name, order(host.addresses)))
}
/// The parts of a reply: its flags beside those of every one, and its records.
type Said = (u16, Vec<(&'static str, u16, Vec<u8>)>);
/// A name server that says what `rule` has for a name, a kind, and whether the
/// question came over TCP. Over that, nothing to say ends the connection. It goes on
/// until the tests end.
struct Peer {
    address: SocketAddr,
    asked: Arc<Mutex<Vec<String>>>,
}
impl Peer {
    fn new(rule: impl Fn(&str, u16, bool) -> Option<Said> + Send + Clone + 'static) -> Self {
        // A connection of another test can have the same number for TCP.
        let (datagrams, address, streams) = (0..99)
            .find_map(|_| {
                let datagrams = UdpSocket::bind("127.0.0.1:0").unwrap();
                let address = datagrams.local_addr().unwrap();
                Some((datagrams, address, TcpListener::bind(address).ok()?))
            })
            .unwrap();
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
                let mut out = [&bytes[..2], &(0x8180 ^ flags).to_be_bytes()].concat();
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
                let Some(reply) = over(&bytes, true) else {
                    continue;
                };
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
    // Nobody else gets this port, and only port 9 could send something there.
    let held = UdpSocket::bind("127.0.0.1:0").unwrap();
    held.connect("127.0.0.1:9").unwrap();
    let gone = held.local_addr().unwrap();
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
    // Only the question that is open is asked again, and only of the server that is there.
    let (_, found) = find(b"half.test", &rules(&both, "options timeout:1\n")).unwrap();
    assert_eq!(found, [IpAddr::from(FOUR)]);
    let asked = ["half.test 1", "half.test 28", "half.test 28"];
    assert_eq!(peers[0].asked(), asked);
    assert!(peers[1].asked().is_empty());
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
#[test]
fn one_kind_of_address_and_the_names_on_the_way() {
    let peer = Peer::new(usual);
    let rules = rules(&[peer.address], "");
    let host = super::find(b"alias.test", &rules, Family::V4).unwrap();
    assert_eq!(peer.asked(), ["alias.test 1"]);
    let names = ["alias.test", "mid.test"].map(|name| name.as_bytes().to_vec());
    assert_eq!(
        (&host.name[..], &host.aliases[..]),
        (&b"end.test"[..], &names[..])
    );
    super::find(b"four.test", &rules, Family::V6).unwrap_err();
    assert_eq!(peer.asked(), ["four.test 28", "four.test 28"]);
}
/// The first server answers for the kind that is not wanted, and loses the other question, which
/// the second one answers. Nothing about the first kind may end the lookup.
#[test]
fn a_lost_question_is_the_next_servers() {
    for (says, family, kind) in [("ok-- okok", Family::V6, 28), ("--ok okok", Family::V4, 1)] {
        let peers = servers(says);
        let both = [peers[0].address, peers[1].address];
        let rules = rules(&both, "options timeout:1\n");
        let host = super::find(b"n.test", &rules, family).unwrap();
        assert_eq!(host.addresses.len(), 1);
        assert_eq!(host.addresses[0].is_ipv6(), kind == 28);
        let asked = format!("n.test {kind}");
        assert!(peers.iter().all(|peer| peer.asked() == [&*asked]));
    }
}
/// What two servers say about a name, the questions they get, what comes of it, and
/// what Debian 13's getaddrinfo(3) makes of the same where that differs. For the
/// first server, the second, and each turn there are two words, for A and AAAA:
/// `ok` an address, `no` none, `cn` an alias alone, `nx` no such name, `sf` SERVFAIL, `fe` FORMERR, `xx` a
/// record that is broken, `la` a server that points to others, `cu` a reply that is
/// cut short, with none over TCP, `ct` one that TCP has whole, and `--` nothing.
const CASES: [(&str, &str, &str, &str); 38] = [
    // Each kind is settled, and no other server is asked.
    ("okok sfsf", "1A 1AAAA", "1.4 1.6", ""),
    ("okno okok", "1A 1AAAA", "1.4", ""),
    ("nxok okok", "1A 1AAAA", "1.6", ""),
    ("nono okok", "1A 1AAAA", "none", ""),
    ("nonx okok", "1A 1AAAA", "unknown", ""),
    ("okcn okok", "1A 1AAAA", "1.4", ""),
    ("cnno okok", "1A 1AAAA", "unknown", ""),
    ("ctct okok", "1A 1A/tcp 1AAAA 1AAAA/tcp", "1.4 1.6", ""),
    // One is settled, and the server passes on the other.
    ("oksf okok", "1A 1AAAA", "1.4", ""),
    ("laok okok", "1A 1AAAA", "1.6", ""),
    ("okfe okok", "1A 1AAAA", "1.4", ""),
    ("sfno okok", "1A 1AAAA", "none", ""),
    ("xxok okok", "1A 1AAAA", "1.6", "unknown"),
    ("feno okok", "1A 1AAAA", "none", "unknown"),
    // One is settled and the other is lost, for which the same server is asked again.
    ("ok-- okok", "1A 1AAAA 1AAAA", "1.4", ""),
    ("ok--.okok okok", "1A 1AAAA 1AAAA", "1.4 1.6", ""),
    ("--cn.okcn okok", "1A 1A 1AAAA", "1.4", ""),
    ("--ok okok", "1A 1A 1AAAA 2A", "1.6 2.4", "2.4 2.6"),
    ("---- --no.okno", "1A 1AAAA 2A 2A 2AAAA", "2.4", ""),
    ("--no.okno ----", "1A 1A 1AAAA", "1.4", ""),
    // No server has an address, and one question stays open.
    ("--no sfsf", "1A 1A 1AAAA 2A 2A", "fails", ""),
    ("no-- oksf", "1A 1AAAA 1AAAA 2AAAA 2AAAA", "fails", "none"),
    ("nx-- okok", "1A 1AAAA", "unknown", ""),
    ("--nx okok", "1A 1AAAA", "unknown", "2.4 2.6"),
    // A reply that is cut short is lost when TCP does not have it.
    (
        "okcu okok",
        "1A 1AAAA 1AAAA 1AAAA/tcp 1AAAA/tcp",
        "1.4",
        "2.4 2.6",
    ),
    (
        "cuct okcu",
        "1A 1A 1A/tcp 1A/tcp 1AAAA 1AAAA/tcp 2A",
        "1.6 2.4",
        "fails",
    ),
    // Nothing is settled, so the next server has both questions.
    ("sfsf okok", "1A 1AAAA 2A 2AAAA", "2.4 2.6", ""),
    ("sf-- okok", "1A 1AAAA 2A 2AAAA", "2.4 2.6", ""),
    ("lasf okno", "1A 1AAAA 2A 2AAAA", "2.4", ""),
    ("fefe okok", "1A 1AAAA 2A 2AAAA", "2.4 2.6", "unknown"),
    ("xxsf okok", "1A 1AAAA 2A 2AAAA", "2.4 2.6", "unknown"),
    ("---- okok", "1A 1AAAA 2A 2AAAA", "2.4 2.6", ""),
    // The second round, where it is settled, or where nothing is.
    (
        "fe--.okok ----",
        "1A 1A 1AAAA 1AAAA 2A 2AAAA",
        "1.4 1.6",
        "",
    ),
    ("sfsf.okno sfsf", "1A 1A 1AAAA 1AAAA 2A 2AAAA", "1.4", ""),
    (
        "sfsf.ok-- sfsf.sfok",
        "1A 1A 1AAAA 1AAAA 2A 2AAAA",
        "1.4",
        "",
    ),
    (
        "sfsf sfsf",
        "1A 1A 1AAAA 1AAAA 2A 2A 2AAAA 2AAAA",
        "fails",
        "",
    ),
    (
        "fe-- ----",
        "1A 1A 1AAAA 1AAAA 2A 2A 2AAAA 2AAAA",
        "unknown",
        "",
    ),
    (
        "---- ----",
        "1A 1A 1AAAA 1AAAA 2A 2A 2AAAA 2AAAA",
        "fails",
        "",
    ),
];
/// The servers of `CASES`, for one row.
fn servers(says: &str) -> Vec<Peer> {
    let server = |(at, says): (usize, &str)| {
        let turns: Vec<_> = says.split('.').map(String::from).collect();
        let asked = Arc::new(Mutex::new([0; 2]));
        Peer::new(move |_, kind, stream| {
            let six = usize::from(kind == AAAA);
            let mut asked = asked.lock().unwrap();
            asked[six] += usize::from(!stream);
            let turn = &turns[(asked[six] - 1).min(turns.len() - 1)];
            let ip = match six {
                0 => vec![192, 0, 2, at as u8 + 1],
                _ => [&[0x20, 1, 0xd, 0xb8][..], &[0; 11], &[at as u8 + 1]].concat(),
            };
            let own = |ip| (0, vec![("n.test", kind, ip)]);
            Some(match (&turn[six * 2..][..2], stream) {
                ("ok", _) | ("ct", true) => own(ip),
                ("xx", _) => own(ip[1..].to_vec()),
                ("no", _) => (0, vec![]),
                ("cn", _) => (
                    0,
                    vec![("n.test", CNAME, message::name(b"else.test", &[0]).unwrap())],
                ),
                ("nx", _) => (3, vec![]),
                ("sf", _) => (2, vec![]),
                ("fe", _) => (1, vec![]),
                ("la", _) => (0x80, vec![]),
                ("cu" | "ct", false) => (0x200, vec![]),
                _ => return None,
            })
        })
    };
    says.split(' ').enumerate().map(server).collect()
}
#[test]
fn what_ends_a_turn_and_a_lookup() {
    let run = |(says, asked, comes, _): (&str, &str, &str, &str)| {
        let peers = servers(says);
        let both = [peers[0].address, peers[1].address];
        let start = Instant::now();
        let found = find(b"n.test", &rules(&both, "options timeout:1\n"));
        let took = start.elapsed().as_secs_f32();
        let own = match found {
            Ok((_, found)) => {
                let short = |ip: &IpAddr| match ip {
                    IpAddr::V4(ip) => format!("{}.4", ip.octets()[3]),
                    IpAddr::V6(ip) => format!("{}.6", ip.octets()[15]),
                };
                let mut found: Vec<_> = found.iter().map(short).collect();
                found.sort();
                found.join(" ")
            }
            Err(e) if e.to_string().contains("Temporary") => "fails".into(),
            Err(e) if e.to_string().contains("No address") => "none".into(),
            Err(_) => "unknown".into(),
        };
        let mut questions = Vec::new();
        for (at, peer) in peers.iter().enumerate() {
            let text = |own: String| {
                let own = own.replace("n.test ", "").replace(" tcp", "/tcp");
                let (kind, more) = own.split_at(own.find('/').unwrap_or(own.len()));
                let kind = if kind == "1" { "A" } else { "AAAA" };
                format!("{}{kind}{more}", at + 1)
            };
            questions.extend(peer.asked().into_iter().map(text));
        }
        questions.sort();
        assert_eq!((&*own, &*questions.join(" ")), (comes, asked), "{says}");
        // Each turn in which something is lost takes its second, and no other takes time.
        let turns: Vec<Vec<_>> = says
            .split(' ')
            .map(|own| own.split('.').collect())
            .collect();
        let lost = |server: usize, kind: usize| {
            let mark = ["A", "AAAA"][kind];
            let count = questions
                .iter()
                .filter(|own| **own == format!("{}{mark}", server + 1));
            let turns = &turns[server];
            (0..count.count())
                .filter(|at| &turns[(*at).min(turns.len() - 1)][kind * 2..][..2] == "--")
                .count()
        };
        let seconds: usize = (0..2)
            .map(|server| lost(server, 0).max(lost(server, 1)))
            .sum();
        let seconds = seconds as f32;
        assert!(
            (seconds..seconds + 0.9).contains(&took),
            "{says}: {took} for {seconds}"
        );
    };
    thread::scope(|scope| {
        CASES
            .map(|case| scope.spawn(move || run(case)))
            .map(|own| own.join().unwrap())
    });
}
#[test]
fn the_search_list_ends_where_no_server_answers() {
    let peer = Peer::new(|name, _, _| {
        Some(match name.rsplit('.').next().unwrap() {
            "quiet" => return None,
            "broken" => (2, vec![]),
            "bare" => (0, vec![]),
            _ => (3, vec![]),
        })
    });
    let asked = |name: &str, list: &str| {
        let conf = format!("search {list}\noptions no-aaaa timeout:1 attempts:1\n");
        let why = reason(name, &rules(&[peer.address], &conf));
        (peer.asked().join(",").replace(" 1", ""), why)
    };
    let says = |asked: &str, why: &str| (String::from(asked), String::from(why));
    let (again, unknown) = (
        "Temporary failure in name resolution",
        "Name or service not known",
    );
    assert_eq!(
        asked("n", "broken quiet x"),
        says("n.broken,n.quiet,n", again)
    );
    // The name as it is counts first when it comes first.
    assert_eq!(
        asked("n.quiet", "x bare"),
        says("n.quiet,n.quiet.x,n.quiet.bare", again)
    );
    assert_eq!(
        asked("n.x", "bare broken"),
        says("n.x,n.x.bare,n.x.broken", unknown)
    );
    assert_eq!(
        asked("n", "x bare broken"),
        says("n.x,n.bare,n.broken,n", NO_ADDRESS)
    );
}
/// A reply over TCP, for the one that is cut short, comes in the time of the other one.
#[test]
fn tcp_and_the_other_reply_take_their_time_together() {
    let peer = Peer::new(|_, kind, stream| {
        if kind == A && !stream {
            return Some((0x200, vec![]));
        }
        thread::sleep(Duration::from_millis(600));
        Some((0, vec![("n.test", A, FOUR.to_vec())]))
    });
    let start = Instant::now();
    let (_, found) = find(b"n.test", &rules(&[peer.address], "")).unwrap();
    assert_eq!(found, [IpAddr::from(FOUR)]);
    assert!(start.elapsed() < Duration::from_millis(1100));
}
/// The time limit is for a whole reply over TCP, not for each part of it.
#[test]
fn a_reply_in_drops_has_one_limit() {
    let peer = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = peer.local_addr().unwrap();
    thread::spawn(move || {
        let mut held = Vec::new();
        for stream in peer.incoming() {
            let mut stream = stream.unwrap();
            held.push(thread::spawn(move || {
                while stream.write_all(&[1]).is_ok() {
                    thread::sleep(Duration::from_millis(300));
                }
            }));
        }
    });
    let start = Instant::now();
    let conf = "options timeout:1 attempts:1 use-vc\n";
    let why = reason("n.test", &rules(&[address], conf));
    assert_eq!(why, "Temporary failure in name resolution");
    assert!(start.elapsed() < Duration::from_millis(1900));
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
    let file = std::cell::Cell::new("");
    let order = |found: &[&str], from: &[(&str, &str)]| {
        let source = |to: IpAddr| from.iter().find(|own| ip(own.0) == to).map(|own| ip(own.1));
        let found = found.iter().map(|text| ip(text)).collect();
        let found = sorted(found, source, &Policy::read(file.get().as_bytes()));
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
    // The line of gai.conf(5) for sites that prefer IPv4, and one that puts a network of IPv6 first.
    file.set("precedence ::ffff:0:0/96  100 # all\n");
    assert_eq!(order(&[six, four], &own), format!("{four} {six}"));
    file.set("precedence 2001:db8::/32 101\nprecedence ::ffff:0:0/96 100\nlabel x 1\n");
    assert_eq!(order(&[four, six], &own), format!("{six} {four}"));
}
fn sources(line: &str) -> Sources {
    Sources(switch::services(format!("hosts: {line}").as_bytes(), b"hosts", &[]))
}
/// Who answers, with a getent of the system and without one.
#[test]
fn sources_of_hosts() {
    use Who::{Nobody, Servers, System};
    for (line, with, without) in [
        ("files dns", Servers, Servers),
        ("files", Nobody, Nobody),
        ("files mdns4_minimal [NOTFOUND=return] dns", System, Servers),
        ("files dns myhostname", System, Servers),
        ("files myhostname", System, Nobody),
        ("resolve [!UNAVAIL=return] files dns", System, Servers),
        ("resolve [UNAVAIL=return] dns", System, Nobody),
        // The search ends before another source has its turn.
        ("files [NOTFOUND=return] dns", Nobody, Nobody),
        ("files [NOTFOUND=return] resolve", Nobody, Nobody),
        ("files [!UNAVAIL=return] dns", Nobody, Nobody),
        ("files [UNAVAIL=return] dns [NOTFOUND=return]", Servers, Servers),
        ("files myhostname dns", System, Servers),
    ] {
        assert_eq!((sources(line).who(true, false), sources(line).who(false, false)), (with, without), "{line}");
    }
    // The machine's own name, without a getent of the system.
    for (line, own) in [
        ("files myhostname dns", Who::Machine),
        ("files dns myhostname", Who::ServersFirst),
        ("files dns", Servers),
        ("files [NOTFOUND=return] myhostname", Nobody),
        ("files myhostname [SUCCESS=continue] dns", Servers),
    ] {
        assert_eq!(sources(line).who(false, true), own, "{line}");
    }
}
/// What the getent of the system says is the last word, and no name goes to a name server after it.
#[cfg(target_os = "linux")]
#[test]
fn the_system_has_the_last_word() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let folder = std::env::temp_dir().join(format!("bu-hosts-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let program = folder.join("getent");
    let peer = Peer::new(usual);
    let down = Peer::new(|_, _, _| Some((2, vec![])));
    let ask = |line: &str, name: &str, peer: &Peer| {
        let getent = |options: &[&[u8]], question: &[&[u8]]| bu_sys::helper::getent_at(&program, options, question, 1 << 20);
        let told = sources(line).ask(name.as_bytes(), Family::Any, || rules(&[peer.address], "options timeout:1\n"), getent);
        let text = match told {
            Ok((_, found)) => found[0].ip().to_string(),
            Err(why) => why.to_string().rsplit(": ").next().unwrap().into(),
        };
        let asked = peer.asked().into_iter().map(|text| text.split(' ').next().unwrap().to_owned());
        let named: Vec<_> = asked.filter(|asked| !asked.is_empty()).collect();
        (text, named.join(" "))
    };
    const NONE: &str = "Name or service not known";
    const STOPS: &str = "files mdns4_minimal [NOTFOUND=return] dns";
    fs::write(&program, "#!/bin/sh\ncase $* in *here.local) echo '192.0.2.7 STREAM here.local';; *odd.local) exit 1;; *) exit 2;; esac\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    for (line, name, wanted) in [
        (STOPS, "here.local", "192.0.2.7"),
        // This name server would have an address for it.
        (STOPS, "four.local", NONE),
        ("files dns myhostname", "four.test", NONE),
        // It fails, which says nothing about the name.
        (STOPS, "odd.local", AGAIN),
    ] {
        assert_eq!(ask(line, name, &peer), (wanted.into(), String::new()), "{line}: {name}");
    }
    assert_eq!(ask("files mdns4_minimal dns", "none.test", &down), (AGAIN.into(), String::new()));
    // Sources that are all ours, and no getent.
    assert_eq!(ask("files dns", "four.test", &peer).0, "192.0.2.1");
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(ask(STOPS, "four.test", &peer).0, "192.0.2.1");
    assert_eq!(ask("files myhostname dns", "x.localhost", &down).0, "::1");
    assert_eq!(ask("files dns myhostname", "x.localhost", &down).0, "::1");
    assert_eq!(ask("files dns [UNAVAIL=return] myhostname", "x.localhost", &down).0, AGAIN);
}
/// Lines of Debian 13's getent ahosts and ahostsv6.
#[test]
fn answers_of_the_system() {
    let text = b"192.0.2.1       STREAM a.local\n192.0.2.1       DGRAM  \n192.0.2.1       RAW    \n2001:db8::1     STREAM \n";
    let (name, found) = named(text, b"b", Family::Any).unwrap();
    assert_eq!((&name[..], found.len()), (&b"a.local"[..], 2));
    assert_eq!(named(b"::ffff:192.0.2.1 STREAM a.local\n", b"b", Family::V6), None);
    assert_eq!(named(b"", b"b", Family::Any), None);
}
