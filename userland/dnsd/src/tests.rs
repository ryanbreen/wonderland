use super::*;

const FILE: &[u8] = b"# hosts\nHost.Example 127.0.0.7\nshort\nwrong 127.0.0\n\
    one.example 127.0.0.8 # first\none.example 127.0.0.9\n";

fn ask(name: &str, kind: u16) -> Vec<u8> {
    let mut packet = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    packet.extend(labels(name.as_bytes()).unwrap());
    packet.extend(kind.to_be_bytes());
    packet.extend(INTERNET.to_be_bytes());
    packet
}

fn answer(hosts: &[Host], packet: &[u8]) -> Option<Vec<u8>> {
    reply(packet, hosts, 120, false, |_| ())
}

#[test]
fn addresses_and_names() {
    let mut problems = Vec::new();
    let hosts = hosts(FILE, |text| problems.push(text));
    assert_eq!(
        problems,
        [
            "bad line 3: 1 tokens found, 2 needed",
            "error at line 4, skipping"
        ]
    );
    let data = |name: &str, kind| {
        let query = ask(name, kind);
        let out = answer(&hosts, &query).unwrap();
        // The ID, an authoritative answer with RD kept, and the question.
        assert_eq!(out[..4], [0x12, 0x34, 0x85, 0]);
        assert_eq!(out[4..12], [0, 1, 0, 1, 0, 0, 0, 0]);
        assert_eq!(out[12..query.len()], query[12..]);
        out[query.len() + 12..].to_vec()
    };
    assert_eq!(data("host.EXAMPLE", A), [127, 0, 0, 7]);
    assert_eq!(data("one.example", A), [127, 0, 0, 8]);
    assert_eq!(
        data("7.0.0.127.in-addr.arpa", PTR),
        b"\x04Host\x07Example\0"
    );
}

#[test]
fn errors_and_silence() {
    let hosts = hosts(FILE, |_| ());
    let code = |packet: &[u8]| answer(&hosts, packet).map(|out| (out[2], out[3], out[7]));
    assert_eq!(code(&ask("none.example", A)), Some((0x85, 3, 0)));
    assert_eq!(
        code(&ask("9.9.0.127.in-addr.arpa", PTR)),
        Some((0x85, 3, 0))
    );
    assert_eq!(code(&ask("host.example", 28)), Some((0x81, 4, 0)));
    let quiet = reply(&ask("none.example", A), &hosts, 120, true, |_| ());
    assert_eq!(quiet, None);
    // A reply, and a packet without a whole header.
    let mut packet = ask("host.example", A);
    packet[2] |= 0x80;
    assert_eq!(code(&packet), None);
    assert_eq!(code(&packet[..11]), None);
    // A question that ends early, and a name that points to itself.
    let whole = ask("host.example", A);
    for end in HEADER..whole.len() {
        assert_eq!(code(&whole[..end]).map(|c| c.1), Some(1), "{end}");
    }
    let mut looping = whole[..HEADER].to_vec();
    looping.extend([0xc0, 12, 0, 1, 0, 1]);
    assert_eq!(code(&looping).map(|c| c.1), Some(1));
}

#[test]
fn an_asterisk_answers_for_every_name() {
    let hosts = hosts(b"a.example 127.0.0.2\n*.example 127.0.0.3\n", |_| ());
    let ip = |name| answer(&hosts, &ask(name, A)).map(|out| out[out.len() - 1]);
    assert_eq!((ip("a.example"), ip("b.example")), (Some(2), Some(3)));
}
