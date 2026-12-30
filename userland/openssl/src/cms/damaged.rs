//! Messages of a stranger that are damaged, or made to do harm: none ends the program, runs on, or
//! takes much memory.
use super::{super::damaged, *};
use bu_damage::run;

const MEMORY: usize = 1 << 21;

fn files(names: &[&str]) -> Vec<Vec<u8>> {
    damaged::of(include_str!("../../suite/fixtures/mail.json"), names)
}
/// All that a command does with a message, without the settings of who asks.
fn read(raw: &[u8], form: Format, dialect: Dialect, keys: &[Private], certificates: &[Vec<u8>]) {
    let Some(own) = Message::read(raw.to_vec(), form, dialect) else {
        return;
    };
    show::message(&own.raw, crate::names::USUAL);
    show::older(&own.raw);
    if let Some(own) = own.signed() {
        for one in &own.signers {
            asked(one.signed);
            for raw in own
                .certificates
                .iter()
                .copied()
                .chain([&certificates[0][..]])
            {
                one.who.is(raw);
                one.names(raw);
                one.is_made_by(raw, &[7; 32]);
            }
            one.is_of(own.kind, &[7; 32]);
            signed::answers(raw, one, &own);
        }
    }
    let Some((kind, Some(inside))) = signed::kind(&own.raw) else {
        return;
    };
    if let Some((_, _, Some(content), _)) = holding(inside) {
        unpacked(content, 1 << 16);
    }
    if let Some(own) = Sealed::encrypted(inside).filter(|_| kind == sealed::ENCRYPTED) {
        own.open(&[7; 32]);
    }
    let Some(own) = Envelope::read(kind, inside) else {
        return;
    };
    let mut found = None;
    for one in &own.recipients {
        let own = match one {
            Recipient::Transport(_, how, own) => match &keys[0] {
                Private::Rsa(key) => sealed::transported(key, *how, own),
                _ => None,
            },
            Recipient::Agree(own) => sealed::agreed(own, &keys[1], None, certificates),
            Recipient::Shared(_, how, own) => sealed::shared(*how, &[7; 16], own),
            // It takes as long as the message says, up to a bound of its own.
            Recipient::Password(..) | Recipient::Other => None,
        };
        found = found.or(own);
    }
    own.sealed
        .open(&found.map_or(vec![7; 32], |own| own.0.clone()));
}

#[test]
fn damaged_messages() {
    let pems = files(&["ann.pem", "eve.pem"]);
    let certificates: Vec<_> = pems
        .iter()
        .map(|raw| pem::blocks(raw)[0].1.clone().unwrap())
        .collect();
    let keys = files(&["ann.key", "eve.key"]);
    let keys: Vec<_> = keys
        .iter()
        .map(|raw| crate::keys::from(raw, None, None, None, "key").unwrap())
        .collect();
    let mail = files(&[
        "signed.msg",
        "opaque.msg",
        "sealed.msg",
        "small.msg",
        "older.msg",
        "older-sealed.msg",
    ]);
    let mut ders = files(&[
        "stream.der",
        "alone.der",
        "receipt.der",
        "counted.der",
        "curve.der",
        "oaep.der",
        "shared.der",
        "key.der",
    ]);
    for form in [&mail, &files(&["lone.p7s", "older.pem", "digest.pem"])] {
        for raw in form {
            let own = pem::blocks(raw).into_iter().next().and_then(|own| own.1);
            ders.extend(own.or_else(|| Some(mime::read(raw)?.structure)));
        }
    }
    assert_eq!(ders.len(), 17);
    for (name, form, good) in [
        ("mail", Format::Other, &mail),
        ("messages", Format::Der, &ders),
    ] {
        for raw in good {
            let own = Message::read(raw.clone(), form, Dialect::Cms);
            assert!(own.is_some());
        }
        run(name, 2500, MEMORY, good, |raw| {
            for dialect in [Dialect::Cms, Dialect::Smime] {
                read(raw, form, dialect, &keys, &certificates);
            }
            mime::plain(raw);
        });
    }
}
#[test]
fn damaged_stores() {
    let files = |names| damaged::of(include_str!("../../suite/fixtures/box.json"), names);
    let ders = files(&["both-kinds.der", "encrypted.der", "digest.der", "one.der"]);
    let pems = files(&["both.p7", "signed.p7", "seq.pem", "trusted.pem"]);
    for (name, good, form) in [("ders", &ders, Format::Der), ("pems", &pems, Format::Pem)] {
        run(name, 2500, MEMORY, good, |raw| {
            if let Some(own) = Message::read(raw.to_vec(), form, Dialect::Smime) {
                show::older(&own.raw);
                show::message(&own.raw, crate::names::USUAL);
            }
            for own in store::certificates(raw).iter().flatten() {
                store::sequenced(own);
            }
            for (_, own) in pem::blocks(raw) {
                store::sequenced(&own.unwrap_or_default());
            }
        });
    }
}
/// Elements in elements, lengths that lie, and parts in parts.
#[test]
fn messages_that_are_made_to_harm() {
    let start = std::time::Instant::now();
    let pieces = [
        &[0x24, 0x80][..],
        &[0x30, 0x80],
        &[0xa0, 0x84, 0x7f, 255, 255, 255],
    ];
    let mut bad: Vec<_> = pieces.iter().map(|own| own.repeat(1 << 18)).collect();
    bad.push(b"Content-Type: multipart/signed; boundary=a\n\n--a\n".repeat(1 << 14));
    bad.push(b"--\n".repeat(1 << 18));
    bad.push([&b"Content-Type: x;"[..], &b" a=\"b\";".repeat(1 << 16)].concat());
    bad.push(b"A:\n b\n".repeat(1 << 17));
    for raw in &bad {
        for form in [Format::Der, Format::Pem, Format::Other] {
            Message::read(raw.clone(), form, Dialect::Cms);
        }
        mime::plain(raw);
        show::message(raw, crate::names::USUAL);
        show::older(raw);
    }
    // What is signed is another message, as deep as they go.
    let mut raw = info(signed::DATA, &value(4, b"text"));
    for _ in 0..80 {
        let empty = value(49, &[]);
        raw = info(
            signed::SIGNED,
            &sequence(&[&value(2, &[1]), &empty, &raw, &empty]),
        );
        if let Some(own) = Message::read(raw.clone(), Format::Der, Dialect::Smime) {
            assert!(show::older(&own.raw).1);
        }
    }
    assert!(start.elapsed().as_secs() < 20);
}
