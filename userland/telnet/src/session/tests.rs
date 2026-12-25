use super::*;

fn session() -> Session {
    let variables = Environ::new(std::iter::empty(), b"");
    let mut session = Session::new(None, variables, b"VT100".to_vec());
    session.size = Some((255, 24));
    session
}
/// What the terminal and the server get, for each way to cut the bytes in two.
fn exchange(bytes: &[u8], prepare: impl Fn(&mut Session)) -> (Vec<u8>, Vec<u8>) {
    let results: Vec<_> = (0..=bytes.len())
        .map(|cut| {
            let mut session = session();
            prepare(&mut session);
            session.out.clear();
            let mut text = session.receive(&bytes[..cut]).unwrap();
            text.extend(session.receive(&bytes[cut..]).unwrap());
            (text, session.out)
        })
        .collect();
    for (cut, result) in results.iter().enumerate() {
        assert_eq!(result.1, results[0].1, "cut at {cut}");
        // A line can end between two reads, when its first half already shows.
        let shown = |text: &[u8]| -> Vec<u8> {
            text.iter().copied().filter(|&byte| byte != b'\r').collect()
        };
        assert_eq!(shown(&result.0), shown(&results[0].0), "cut at {cut}");
    }
    results.into_iter().next().unwrap_or_default()
}

#[test]
fn commands_leave_the_text_and_get_answers() {
    let bytes = [
        &b"a"[..],
        &[
            IAC, IAC, IAC, GA, IAC, DO, SIZE, IAC, DO, 99, IAC, WILL, ECHO,
        ],
        &[
            IAC, SB, TYPE, 1, IAC, SE, IAC, DO, TYPE, IAC, SB, TYPE, 1, IAC, SE,
        ],
        b"b",
    ]
    .concat();
    let (text, out) = exchange(&bytes, |_| ());
    assert_eq!(text, b"a\xffb");
    let expected = [
        &[IAC, WILL, SIZE, IAC, SB, SIZE, 0, IAC, IAC, 0, 24, IAC, SE][..],
        &[IAC, WONT, 99, IAC, DO, ECHO, IAC, WILL, TYPE],
        // Before the server asked for the option, it got nothing.
        &[IAC, SB, TYPE, 0],
        b"VT100",
        &[IAC, SE],
    ];
    assert_eq!(out, expected.concat());
}

#[test]
fn a_command_ends_a_list_that_has_no_end() {
    let bytes = [IAC, DO, TYPE, IAC, SB, TYPE, 1, IAC, DO, ECHO, b'c'];
    let (text, out) = exchange(&bytes, |_| ());
    assert_eq!(text, b"c");
    let answers = [
        &[IAC, WILL, TYPE, IAC, SB, TYPE, 0][..],
        b"VT100",
        &[IAC, SE, IAC, WONT, ECHO],
    ];
    assert_eq!(out, answers.concat());
}

#[test]
fn ends_of_lines() {
    let bytes = b"x\r\0y\rz\r\nw\nq";
    // The terminal makes both ends of a line from one.
    assert_eq!(exchange(bytes, |_| ()).0, b"x\ry\rz\nw\nq");
    let ask = |session: &mut Session, option| {
        session.ask(DO, option).unwrap();
        session.refresh();
    };
    let other = |session: &mut Session| ask(session, ECHO);
    assert_eq!(exchange(bytes, other).0, b"x\ry\rz\r\nw\nq");
    let binary = |session: &mut Session| ask(session, BINARY);
    assert_eq!(exchange(bytes, binary).0, bytes);
    let map = |session: &mut Session| session.toggles.map = true;
    let mut mapped = session();
    map(&mut mapped);
    assert_eq!(mapped.receive(bytes).unwrap(), b"x\ry\r\nz\nw\nq");
}

/// A script waits for the answer to its line before it writes more.
#[test]
fn a_carriage_return_waits_only_if_its_end_is_not_certain() {
    let mut session = session();
    session.typed(b"a\r").unwrap();
    assert_eq!(session.out, b"a");
    session.typed(b"\nb\r").unwrap();
    session.typed(b"c").unwrap();
    assert_eq!(session.out, b"a\r\nb\r\0c");
    session.out.clear();
    session.toggles.newline = true;
    session.typed(b"d\r").unwrap();
    assert_eq!(session.out, b"d\r\n");
    session.typed(b"\n\ne\r").unwrap();
    session.typed(b"f").unwrap();
    session.finish_keys();
    assert_eq!(session.out, b"d\r\n\r\ne\r\nf");
}

#[test]
fn an_interruption_hides_text_until_the_server_has_seen_it() {
    let mut session = session();
    session.interrupt(IP).unwrap();
    assert_eq!(session.out, [IAC, IP, IAC, DO, MARK]);
    let bytes = [&b"old\r\n\xff\xff"[..], &[IAC, WONT, MARK], b"new"].concat();
    assert_eq!(session.receive(&bytes).unwrap(), b"new");
}

#[test]
fn keys_that_are_for_telnet() {
    let mut session = session();
    assert_eq!(
        session.typed(b"ab\x1d\x1dc\nd\x1dquit").unwrap(),
        (8, Some(Wish::Prompt))
    );
    assert_eq!(session.out, b"ab\x1dc\r\nd");
    session.out.clear();
    session.keys.rlogin = b'~';
    // The key of rlogin counts at the start of a line only.
    assert_eq!(session.typed(b"~\n~~x\n~a\x1d\n~").unwrap(), (11, None));
    assert_eq!(session.out, b"~\r\n~x\r\n~a\x1d\r\n");
    assert_eq!(session.typed(b".").unwrap(), (1, Some(Wish::Leave)));
}

#[test]
fn the_echo_key_works_in_a_mode_with_lines() {
    let mut session = session();
    session.typed(b"\x05").unwrap();
    assert!(!session.mode().echo && session.out.is_empty());
    session.typed(b"secret\n\x05").unwrap();
    assert!(session.mode().echo);
    // A request alone leaves the terminal with lines, until the server says something.
    session.ask(DO, AHEAD).unwrap();
    assert!(session.mode().edit);
    session.receive(&[IAC, WILL, AHEAD]).unwrap();
    assert!(session.mode().edit);
    session
        .receive(&[IAC, DONT, SIZE, IAC, DO, BINARY])
        .unwrap();
    assert!(!session.mode().edit);
    session.out.clear();
    session.receive(&[IAC, DONT, BINARY]).unwrap();
    session.out.clear();
    session.typed(b"\x05\r\n").unwrap();
    assert_eq!(session.out, b"\x05\r\0\n");
}

#[test]
fn a_server_sets_the_mode_and_the_keys() {
    let mut session = session();
    session.receive(&[IAC, DO, LINEMODE]).unwrap();
    session.out.clear();
    assert!(!session.mode().edit);
    session
        .receive(&[IAC, SB, LINEMODE, 1, EDIT | TRAP, IAC, SE])
        .unwrap();
    assert!(session.mode().edit && session.mode().trap);
    assert_eq!(
        session.out,
        [IAC, SB, LINEMODE, 1, EDIT | TRAP | ACK, IAC, SE]
    );
    session.out.clear();
    // Its own answer changes nothing.
    session
        .receive(&[IAC, SB, LINEMODE, 1, ACK, IAC, SE])
        .unwrap();
    assert!(session.mode().edit && session.out.is_empty());
    // A new key, one that we do not know, and one that we have.
    let list = [3, 98, 24, 40, 2, 1, 1, 0, 0];
    session
        .receive(&[&[IAC, SB, LINEMODE, 3][..], &list, &[IAC, SE]].concat())
        .unwrap();
    assert_eq!(
        session.out,
        [IAC, SB, LINEMODE, 3, 3, 98 | 128, 24, 40, 0, 0, IAC, SE]
    );
    session.out.clear();
    session.toggles.flush = false;
    session.typed(&[24]).unwrap();
    session.end_key().unwrap();
    assert_eq!(session.out, [IAC, IP, IAC, EOF]);
}

#[test]
fn a_mark_that_hurries_is_the_last_two_bytes() {
    let mut session = session();
    session.toggles.synch = true;
    session.out.extend(b"text");
    session.interrupt(IP).unwrap();
    assert_eq!(session.urgent, [session.out.len() - 2]);
    assert!(session.out.ends_with(&[IAC, DO, MARK, IAC, DM]));
}
