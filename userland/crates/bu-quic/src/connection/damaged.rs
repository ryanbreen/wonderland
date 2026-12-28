//! What a server sends, damaged, to each parser of it.
use super::*;
use crate::packet::{Draft, Head};
use crate::wire::{put, Parameters};
use bu_damage::run;

const FIRST: [u8; 8] = [7; 8];

/// A client whose first packet is on its way.
fn new(now: Instant) -> Connection {
    let mut own = Connection::start(now).unwrap();
    own.theirs.list[0].1 = FIRST.into();
    own.first = FIRST.into();
    own.initial();
    own.apply(now, Event::Send(Level::Initial, vec![1; 300]));
    own.send(now, &mut Vec::new());
    own
}
/// One that has met the server, and that asked for two things.
fn asked(now: Instant) -> Connection {
    let mut own = new(now);
    own.chosen = Some(b"server".to_vec());
    let remote = Parameters {
        data: 1 << 20,
        own_stream: 1 << 16,
        their_stream: 1 << 16,
        one_way: 1 << 16,
        both_ways: 8,
        ways: 3,
        source: own.chosen.clone(),
        first: Some(FIRST.into()),
        token: Some([9; 16]),
        ..Parameters::default()
    };
    own.agree(&remote.write()).unwrap();
    let keys = Box::new(Keys::initial(b"any"));
    own.apply(now, Event::Keys(Level::Application, keys));
    own.apply(now, Event::Done);
    for _ in 0..2 {
        let id = own.open_stream(true).unwrap();
        own.write(id, &[b'a'; 2000]);
    }
    own.finish(0);
    while own.send(now, &mut Vec::new()) {}
    own
}
fn numbers(numbers: &[u64]) -> Vec<u8> {
    let mut out = Vec::new();
    numbers.iter().for_each(|number| put(&mut out, *number));
    out
}

#[test]
fn damaged_frames() {
    let good = [
        [
            &numbers(&[2, 3, 100, 1, 0, 1, 0])[..],
            &numbers(&[8 | 7, 0, 0, 5]),
            b"hello",
            &numbers(&[8 | 6, 4, 70, 5]),
            b"there",
            &numbers(&[8 | 2, 3, 2]),
            b"\0\x04",
            &numbers(&[16, 2 << 20, 17, 0, 1 << 17, 18, 20, 19, 4]),
        ]
        .concat(),
        [
            &numbers(&[4, 0, 9, 40, 5, 4, 7, 20, 1, 21, 3, 9, 22, 3, 30])[..],
            &numbers(&[24, 1, 0, 4]),
            b"next0123456789abcdef",
            b"\x1a12345678\x07\x02xy\x06\0\x03abc",
            &numbers(&[1, 28, 10, 6, 3]),
            b"bad\0\0",
        ]
        .concat(),
        numbers(&[3, 3, 0, 0, 3, 1, 2, 3, 29, 256, 0]),
    ];
    let now = Instant::now();
    for bytes in &good {
        asked(now)
            .frames(now, (Level::Application, false), 0, bytes)
            .unwrap();
    }
    run("QUIC frames", 2000, 1 << 20, &good, |bytes| {
        let mut own = asked(now);
        let mut out = Vec::new();
        for number in [0, 2] {
            let taken = own.frames(now, (Level::Application, false), number, bytes);
            if taken.is_err() {
                return;
            }
            while let Some(id) = own.accept() {
                own.read(id, &mut out);
            }
            for id in [0, 4] {
                own.read(id, &mut out);
                own.room(id);
            }
        }
        for later in [1, 40, 2000] {
            let now = now + Duration::from_millis(later);
            own.tick(now);
            own.wake();
            for _ in 0..20 {
                own.send(now, &mut out);
            }
        }
    });
    run("QUIC handshakes", 2000, 1 << 20, &good, |bytes| {
        let mut own = new(now);
        for level in [Level::Initial, Level::Handshake] {
            let _ = own.frames(now, (level, false), 0, bytes);
            own.crypto();
        }
        own.send(now, &mut Vec::new());
    });
}

#[test]
fn damaged_packets() {
    let from = b"server";
    // A first answer, which also has the start of another packet.
    let mut first = Vec::new();
    let draft = Draft::begin(
        &mut first,
        Level::Initial,
        (&[], from),
        &[],
        (0, None),
        false,
    );
    first.extend(numbers(&[2, 0, 0, 0, 0, 6, 0, 4]));
    first.extend(b"some");
    draft.pad(&mut first, 100);
    draft.seal(&mut first, &Keys::initial(&FIRST).1);
    first.extend(b"\xe0\0\0\0\x01\0\x06server\x40\x20");
    first.extend([5; 40]);
    let mut retry = b"\xf0\0\0\0\x01\0\x06servera token".to_vec();
    retry.extend(retry_tag(&FIRST, &retry));
    let versions = [
        &b"\x80\0\0\0\0\0\x08"[..],
        &FIRST,
        &[0x1a, 0x2a, 0x3a, 0x4a, 0, 0, 0, 1],
    ];
    let reset = [&[0x41; 30][..], &[9; 16]].concat();
    let good = [first, retry, versions.concat(), reset];
    let now = Instant::now();
    run("QUIC packets", 3000, 1 << 18, &good, |bytes| {
        for count in [0, 8] {
            if let Some(head) = Head::read(bytes, count) {
                assert!(head.number <= head.end && head.end <= bytes.len());
            }
        }
        let mut own = new(now);
        for _ in 0..2 {
            own.receive(now, &mut bytes.to_vec());
            own.crypto();
            own.send(now, &mut Vec::new());
        }
    });
    let own = Parameters {
        idle: Duration::from_secs(30),
        data: 1 << 20,
        both_ways: 100,
        ways: 3,
        source: Some(from.to_vec()),
        first: Some(FIRST.into()),
        token: Some([7; 16]),
        ..Parameters::default()
    };
    let good = [own.write()];
    run("transport parameters", 40_000, 1 << 13, &good, |bytes| {
        let _ = Parameters::read(bytes, true);
        let _ = Parameters::read(bytes, false);
    });
}
