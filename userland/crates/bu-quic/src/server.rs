//! The server's side of a connection, for tests.
use crate::packet::{Head, Kind, VERSION};
use crate::Connection;
use bu_tls::quic::{random, retry_tag, Level};
use std::io;
use std::time::Instant;

/// How a server treats a client that it does not know yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Greeting {
    #[default]
    Accept,
    /// Send it away once, to see that its address is its own.
    Retry,
    /// Claim to speak none of its versions.
    Versions,
    /// Keep a connection for only a second without a packet.
    Brief,
}
/// What the first datagram of a client leads to.
pub enum First {
    Reply(Vec<u8>),
    Accept(Box<Connection>),
    Nothing,
}

/// What the token of a Retry starts with. The rest is where the client sent
/// its first packet.
const TOKEN: &[u8] = b"retry";
/// The token of a stateless reset.
pub const RESET: [u8; 16] = *b"a stateless rset";
/// How many bytes the connection IDs of this server have.
pub const ID: usize = 8;

/// The connection ID that a datagram goes to.
pub fn target(datagram: &[u8]) -> Option<&[u8]> {
    Some(Head::read(datagram, ID)?.to)
}
pub fn first(now: Instant, datagram: &[u8], greeting: Greeting) -> io::Result<First> {
    let Some(head) = Head::read(datagram, ID) else {
        return Ok(First::Nothing);
    };
    let long = |kind: u8, version: u32| {
        let mut out = vec![kind];
        out.extend(version.to_be_bytes());
        out.push(head.from.len() as u8);
        out.extend(head.from);
        out
    };
    let token = match head.kind {
        Kind::Data(Level::Initial, token) => token,
        Kind::Unknown => return Ok(First::Reply(versions(&head, long(0x80, 0), VERSION))),
        _ => return Ok(First::Nothing),
    };
    let known = token.strip_prefix(TOKEN);
    match greeting {
        Greeting::Versions => {
            return Ok(First::Reply(versions(&head, long(0x80, 0), 0x6b33_43cf)));
        }
        Greeting::Retry if known.is_none() => {
            let mut out = long(0xf0, VERSION);
            out.push(ID as u8);
            out.extend(random::<ID>()?);
            out.extend([TOKEN, head.to].concat());
            out.extend(retry_tag(head.to, &out));
            return Ok(First::Reply(out));
        }
        _ => {}
    }
    let (to, from) = (head.to.to_vec(), head.from.to_vec());
    let mut connection = match known {
        // The ID of the Retry stays the one of the server.
        Some(first) => Connection::serve(now, to.clone(), from, first.to_vec(), Some(to)),
        None => Connection::serve(now, random::<ID>()?.to_vec(), from, to, None),
    };
    if greeting == Greeting::Brief {
        connection.hurry();
    }
    Ok(First::Accept(Box::new(connection)))
}
fn versions(head: &Head, mut out: Vec<u8>, version: u32) -> Vec<u8> {
    out.push(head.to.len() as u8);
    out.extend(head.to);
    // The first one is for clients that have to ignore what they do not know
    // (RFC 9000 section 6.3).
    for version in [0x1a2a_3a4a, version] {
        out.extend(version.to_be_bytes());
    }
    out
}
/// A stateless reset (RFC 9000 section 10.3).
pub fn reset() -> io::Result<Vec<u8>> {
    let mut out = random::<24>()?.to_vec();
    out[0] = 0x40 | out[0] & 0x3f;
    out.extend(RESET);
    Ok(out)
}
