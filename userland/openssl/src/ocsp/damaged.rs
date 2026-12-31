//! Requests and responses of a stranger that are damaged, or made to do harm: none ends the
//! program, runs on, or takes much memory.
use super::{
    data::{Request, Response},
    web::{call, Call},
};
use bu_damage::run;
use bu_tls::x509::View;
use std::io::Read;

const MEMORY: usize = 1 << 21;

/// It gives a few bytes at a time, as a network does.
struct Slow<'a>(&'a [u8], usize);
impl Read for Slow<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let size = self.0.len().min(self.1).min(buffer.len());
        buffer[..size].copy_from_slice(&self.0[..size]);
        self.0 = &self.0[size..];
        Ok(size)
    }
}
fn heard(raw: &[u8], step: usize) -> Option<Call> {
    call(&mut Slow(raw, step), "/status").ok().map(|own| own.1)
}

#[test]
fn damaged_statuses() {
    let files = |names: &[&str]| {
        crate::damaged::of(include_str!("../../suite/fixtures/status.json"), names)
    };
    let requests = files(&[
        "one.der",
        "more.der",
        "signed.der",
        "long.der",
        "requestor.der",
    ]);
    let responses = files(&[
        "more-resp.der",
        "all-resp.der",
        "names.der",
        "signed-resp.der",
    ]);
    for raw in &requests {
        assert!(!Request::read(raw).unwrap().ids.is_empty());
    }
    for raw in &responses {
        assert!(Response::read(raw).unwrap().basic.is_some());
    }
    run("requests", 2500, MEMORY, &requests, |raw| {
        if let Some(own) = Request::read(raw) {
            own.show();
            own.nonce();
        }
    });
    let signer = responses.iter().find_map(|raw| {
        let own = Response::read(raw)?.basic?;
        own.certificates.first().map(|own| own.to_vec())
    });
    let signer = signer.unwrap();
    let signer = View::read(&signer).unwrap();
    run("responses", 2500, MEMORY, &responses, |raw| {
        let Some(own) = Response::read(raw) else {
            return;
        };
        own.show();
        if let Some(own) = own.basic {
            own.who.is(&signer);
            own.signed.made_by(signer.info);
            own.answers.iter().for_each(|own| {
                own.id.is_by(&signer);
            });
        }
    });
    let mut calls = vec![b"GET /status/MEI%3D HTTP/1.1\r\nHost: a\r\n\r\n".to_vec()];
    for raw in &requests {
        let size = raw.len();
        let head = format!("POST /status HTTP/1.0\r\nContent-Length: {size}\r\n\r\n");
        calls.push([head.as_bytes(), raw].concat());
        assert_eq!(
            heard(&calls[calls.len() - 1], 7),
            Some(Call::Asks(raw.clone()))
        );
    }
    run("calls", 2500, MEMORY, &calls, |raw| {
        heard(raw, 100);
    });
}
#[test]
fn calls_that_are_made_to_harm() {
    let start = std::time::Instant::now();
    let long = b"A".repeat(1 << 22);
    assert_eq!(heard(&long, 1000), Some(Call::Foreign));
    let head = b"POST / HTTP/1.0\r\nContent-Length: ";
    for size in [
        "18446744073709551616",
        "99999999",
        "-1",
        "1\r\nContent-Length: 2",
    ] {
        let raw = [head, size.as_bytes(), b"\r\n\r\n", &long].concat();
        assert_eq!(heard(&raw, 1000), Some(Call::Foreign), "{size}");
    }
    // Without a length only the request itself tells where it ends.
    let raw = [
        b"POST / HTTP/1.0\r\n\r\n\x30\x84\x7f\xff\xff\xff",
        &long[..],
    ]
    .concat();
    assert!(matches!(heard(&raw, 4096), Some(Call::Asks(own)) if own.len() <= 1 << 20));
    let raw = b"POST / HTTP/1.1\r\n\r\n\x30\x01\x05more";
    assert!(matches!(heard(raw, 1), Some(Call::Asks(own)) if own.starts_with(b"\x30\x01\x05")));
    assert_eq!(heard(b"", 1), None);
    assert_eq!(heard(b"PUT / HTTP/1.1\r\n\r\n", 3), Some(Call::Method));
    // Requests in requests, and answers without an end.
    for piece in [
        &b"\x30\x80"[..],
        b"\x30\x84\x00\x7f\xff\xff",
        b"\xa0\x82\xff\xff",
    ] {
        let raw = piece.repeat(1 << 18);
        assert!(Request::read(&raw).is_none() && Response::read(&raw).is_none());
    }
    assert!(start.elapsed().as_secs() < 20);
}
